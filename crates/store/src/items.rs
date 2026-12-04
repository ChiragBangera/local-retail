//! The shop's items decide how they are sold (PRD §7.1a, decided 2026-11-24): each item on the
//! item list says whether it is sold with sizes and colours (a shirt), one piece per colour (a
//! saree), or by the metre (fabric), and its usual HSN. A product takes its way of being sold
//! from its item, so the shop adds Footwear or Bedsheets as items with their own settings,
//! with no fixed "kind" to choose.
//!
//! Products keep `products.kind` and `unit`, now set from the item: everything that reads them
//! (bills, GST, stock in metres, reports) works as before.

use rusqlite::{Connection, OptionalExtension, params};

use crate::catalog::ProductKind;
use crate::cuts::detail_key;
use crate::details::Detail;
use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// How an item is sold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SoldAs {
    /// Each size and colour is its own line and tag: a shirt, a vest.
    #[default]
    Sizes,
    /// No sizes; each colour or design is one tagged piece: a saree.
    Pieces,
    /// Quantities in metres: fabric, dress material.
    Metres,
}

impl SoldAs {
    pub const ALL: [SoldAs; 3] = [SoldAs::Sizes, SoldAs::Pieces, SoldAs::Metres];

    pub fn as_str(self) -> &'static str {
        match self {
            SoldAs::Sizes => "sizes",
            SoldAs::Pieces => "pieces",
            SoldAs::Metres => "metres",
        }
    }

    pub fn parse(s: &str) -> SoldAs {
        match s {
            "pieces" => SoldAs::Pieces,
            "metres" => SoldAs::Metres,
            _ => SoldAs::Sizes,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SoldAs::Sizes => "With sizes and colours",
            SoldAs::Pieces => "One piece per colour",
            SoldAs::Metres => "By the metre",
        }
    }

    /// The product kind it gives a product, which bills, stock, and reports read.
    pub fn kind(self) -> ProductKind {
        match self {
            SoldAs::Sizes => ProductKind::Garment,
            SoldAs::Pieces => ProductKind::Saree,
            SoldAs::Metres => ProductKind::Fabric,
        }
    }

    pub fn from_kind(kind: ProductKind) -> SoldAs {
        match kind {
            ProductKind::Saree => SoldAs::Pieces,
            ProductKind::Fabric => SoldAs::Metres,
            ProductKind::Garment | ProductKind::Other => SoldAs::Sizes,
        }
    }

    /// The unit its stock is counted in.
    pub fn unit(self) -> &'static str {
        if self == SoldAs::Metres { "MTR" } else { "PCS" }
    }
}

/// How one item is sold, and its usual HSN ("" for none yet). `set` is false for an item the
/// owner has not set yet, which is sold with sizes and colours until they do.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemSetting {
    pub sold_as: SoldAs,
    pub hsn: String,
    pub set: bool,
}

/// The setting of the item with this key, if the owner (or the upgrade) set one.
pub(crate) fn setting_of(conn: &Connection, key: &str) -> StoreResult<Option<ItemSetting>> {
    Ok(conn
        .query_row("SELECT sold_as, hsn FROM item_settings WHERE key = ?1", [key], |r| Ok(ItemSetting { sold_as: SoldAs::parse(&r.get::<_, String>(0)?), hsn: r.get(1)?, set: true }))
        .optional()?)
}

/// Moves an item's setting to the item it was renamed or merged into; a merged item keeps the
/// setting it already had.
pub(crate) fn move_setting(conn: &Connection, from: &str, to: &str) -> StoreResult<()> {
    if from == to {
        return Ok(());
    }
    conn.execute("INSERT OR IGNORE INTO item_settings(key, sold_as, hsn) SELECT ?2, sold_as, hsn FROM item_settings WHERE key = ?1", params![from, to])?;
    conn.execute("DELETE FROM item_settings WHERE key = ?1", [from])?;
    Ok(())
}

/// Gives every item products already use a setting from those products (run once by the
/// upgrade): the way most of them are sold (with sizes and colours on a tie), and the HSN most
/// of them have.
pub(crate) fn seed_item_settings(conn: &Connection) -> StoreResult<()> {
    let mut st = conn.prepare("SELECT item, kind, hsn FROM products WHERE trim(item) <> ''")?;
    let rows: Vec<(String, String, String)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
    let mut by_item: std::collections::BTreeMap<String, (std::collections::HashMap<&'static str, i64>, std::collections::HashMap<String, i64>)> = Default::default();
    for (item, kind, hsn) in &rows {
        let e = by_item.entry(detail_key(item)).or_default();
        *e.0.entry(SoldAs::from_kind(ProductKind::parse(kind)).as_str()).or_default() += 1;
        if !hsn.trim().is_empty() {
            *e.1.entry(hsn.trim().to_string()).or_default() += 1;
        }
    }
    for (key, (ways, hsns)) in by_item {
        let way = SoldAs::ALL.iter().max_by_key(|w| (ways.get(w.as_str()).copied().unwrap_or(0), *w == &SoldAs::Sizes)).copied().unwrap_or_default();
        let hsn = hsns.iter().max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0))).map(|(h, _)| h.clone()).unwrap_or_default();
        conn.execute("INSERT OR IGNORE INTO item_settings(key, sold_as, hsn) VALUES (?1, ?2, ?3)", params![key, way.as_str(), hsn])?;
    }
    Ok(())
}

impl Store {
    /// How the item called `item` (any spelling) is sold, and its usual HSN.
    pub fn item_setting(&self, item: &str) -> StoreResult<ItemSetting> {
        Ok(setting_of(self.conn(), &detail_key(item))?.unwrap_or_default())
    }

    /// Sets how an item on the list is sold and its usual HSN (empty for none). Owner only, in
    /// the activity log. Products already made keep how they are sold; new ones follow this.
    pub fn set_item_setting(&mut self, owner: &User, item: &str, sold_as: SoldAs, hsn: &str) -> StoreResult<()> {
        require_owner(owner)?;
        let Some(name) = self.listed_value(Detail::Item, item)? else {
            return invalid(format!("{} is not on your list of items", item.trim()));
        };
        let hsn = hsn.trim();
        if !hsn.is_empty() && (!hsn.chars().all(|c| c.is_ascii_digit()) || hsn.len() < 4 || hsn.len() > 8) {
            return invalid("The HSN code is 4 to 8 digits. Ask your accountant if you are unsure, or leave it empty");
        }
        self.tx(|tx| {
            tx.execute(
                "INSERT INTO item_settings(key, sold_as, hsn) VALUES (?1, ?2, ?3) ON CONFLICT(key) DO UPDATE SET sold_as = excluded.sold_as, hsn = excluded.hsn",
                params![detail_key(&name), sold_as.as_str(), hsn],
            )?;
            audit(tx, Some(owner.id), "item.setting", "detail_value", None, &format!("{name}: {}, HSN {}", sold_as.label().to_lowercase(), if hsn.is_empty() { "none" } else { hsn }))
        })
    }
}
