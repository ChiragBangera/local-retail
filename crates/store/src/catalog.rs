//! Products, variants, barcodes, and lookup for the counter (PRD §7).

use retail_domain::tags::{MAX_CODE, prints_on_a_tag, tidy_scan};
use retail_domain::{Paise, Qty};
use rusqlite::{Connection, OptionalExtension, params};

use crate::clock::now_string;
use crate::cuts::detail_key;
use crate::details::{Detail, checked_details, list_value, product_name};
use crate::posting::audit;
use crate::setup::User;
use crate::{Store, StoreError, StoreResult, invalid};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProductKind {
    #[default]
    Garment,
    Saree,
    Fabric,
    Other,
}

impl ProductKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ProductKind::Garment => "garment",
            ProductKind::Saree => "saree",
            ProductKind::Fabric => "fabric",
            ProductKind::Other => "other",
        }
    }

    pub fn parse(s: &str) -> ProductKind {
        match s {
            "saree" => ProductKind::Saree,
            "fabric" => ProductKind::Fabric,
            "other" => ProductKind::Other,
            _ => ProductKind::Garment,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ProductKind::Garment => "Readymade garment",
            ProductKind::Saree => "Saree",
            ProductKind::Fabric => "Fabric / dress material",
            ProductKind::Other => "Other item",
        }
    }

    /// Suggested HSN for new products of this kind (editable).
    pub fn default_hsn(self) -> &'static str {
        match self {
            ProductKind::Garment => "6109",
            ProductKind::Saree => "5007",
            ProductKind::Fabric => "5208",
            ProductKind::Other => "",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct VariantInput {
    pub size: String,
    pub color: String,
    /// Left blank to generate one.
    pub sku: String,
    /// Left blank to generate an in-store barcode.
    pub barcode: String,
    pub mrp: Paise,
    pub price: Paise,
}

/// A new product. Every detail is a value from the shop's lists (PRD §7.1); its name is made
/// from the brand, item, and model.
#[derive(Debug, Clone, Default)]
pub struct ProductInput {
    /// What it is: Vest, Pant, Saree. Required.
    pub item: String,
    /// A kind of the item, from the item's own list: Formal (Shirt). Optional.
    pub sub_item: String,
    /// The brand's model number or the design: 8820, Kasavu. Optional.
    pub model: String,
    pub brand: String,
    pub department: String,
    pub category: String,
    pub kind: ProductKind,
    pub hsn: String,
    pub unit: String,
    pub reorder_level: i64,
    /// The product's other details, by the detail's item: ("Fabric", model: String::new(), "Pure silk"),
    /// ("Blouse piece", "Included"). Each is a detail the shop keeps, with a value on its list.
    pub attributes: Vec<(String, String)>,
    pub variants: Vec<VariantInput>,
}

/// One sellable variant with everything the counter needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantInfo {
    pub variant_id: i64,
    pub product_id: i64,
    pub product_name: String,
    pub brand: String,
    pub kind: ProductKind,
    pub size: String,
    pub color: String,
    pub sku: String,
    pub barcode: String,
    pub hsn: String,
    pub unit: String,
    pub mrp: Paise,
    pub price: Paise,
    pub rate_override_bps: Option<i64>,
    pub on_hand: Qty,
    pub unit_cost: Paise,
    pub active: bool,
    /// For pieces at an older price (PRD §28, 2026-12-06): the size's current row, whose
    /// newer pieces sell at the new price. `None` for the current row.
    pub newer_id: Option<i64>,
    /// Whether the size has pieces at another price too, so its name says its price.
    pub other_prices: bool,
}

impl VariantInfo {
    /// `Everyday Cotton T-Shirt · M · Black`
    pub fn display_name(&self) -> String {
        variant_name(&self.product_name, &self.size, &self.color)
    }

    /// Pieces at an older price: they sell at it until they are gone.
    pub fn older(&self) -> bool {
        self.newer_id.is_some()
    }

    /// The name with the price where the size has pieces at another price too
    /// (`Jockey Brief · M · ₹359`), so the two can be told apart in a list.
    pub fn priced_name(&self) -> String {
        if self.other_prices { format!("{} · {}", self.display_name(), self.price.format_inr_short()) } else { self.display_name() }
    }
}

/// A size and colour's name as on screens: the product, then the size and colour it has.
pub(crate) fn variant_name(product: &str, size: &str, color: &str) -> String {
    let mut s = product.to_string();
    for part in [size, color] {
        if !part.is_empty() {
            s.push_str(" · ");
            s.push_str(part);
        }
    }
    s
}

/// One size and colour on Edit product: its price and MRP, and a barcode to add ("" for none).
#[derive(Debug, Clone, Default)]
pub struct SizeEdit {
    pub variant_id: i64,
    pub mrp: Paise,
    pub price: Paise,
    pub barcode: String,
}

/// The details Edit details changes on a product.
#[derive(Debug, Clone, Default)]
pub struct ProductEdit {
    pub item: String,
    pub sub_item: String,
    pub model: String,
    pub brand: String,
    pub section: String,
    pub category: String,
    pub hsn: String,
    pub reorder_level: i64,
    /// The product's other details (fabric, weave…), each from its list. Leaving one out
    /// takes it off the product.
    pub attributes: Vec<(String, String)>,
}

/// What Add product fills in from an earlier product (PRD §19.5): its details, never its
/// name's pieces, colours, prices, or barcodes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductTemplate {
    pub id: i64,
    pub name: String,
    pub item: String,
    pub model: String,
    pub kind: ProductKind,
    pub brand: String,
    pub section: String,
    pub category: String,
    pub hsn: String,
    pub reorder_level: i64,
    /// Its sizes in the order they were added, each once.
    pub sizes: Vec<String>,
    /// Its other details: fabric, weave, blouse piece…
    pub attributes: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductSummary {
    pub id: i64,
    pub name: String,
    /// Empty for a product saved before names were made from lists.
    pub item: String,
    pub sub_item: String,
    pub model: String,
    pub brand: String,
    pub section: String,
    pub category: String,
    pub kind: ProductKind,
    pub hsn: String,
    pub variant_count: i64,
    pub on_hand: Qty,
    pub stock_value: Paise,
    pub min_price: Paise,
    pub max_price: Paise,
    pub reorder_level: i64,
}

/// What item search looks in (`p` the product, `v` its size and colour), lower case.
const SEARCH_HAY: &str = "lower(
    p.name || ' ' || p.brand || ' ' || p.item || ' ' || p.sub_item || ' ' || p.model || ' ' ||
    p.department || ' ' || p.category || ' ' || v.sku || ' ' || v.size || ' ' || v.color || ' ' ||
    COALESCE((SELECT group_concat(j.value, ' ') FROM json_each(CASE WHEN json_valid(p.attributes) THEN p.attributes ELSE '{}' END) j), ''))";

/// `SEARCH_HAY` once as written and once with - / . , ( ) as spaces, so "t-shirt" is found
/// as typed and "40" at the start of a word in "K-40/2".
const SEARCH_SPACED: &str = "' ' || h || ' ' || replace(replace(replace(replace(replace(replace(h, '-', ' '), '/', ' '), '.', ' '), ',', ' '), '(', ' '), ')', ' ') || ' '";

/// The words of an item search, lower case, at most eight.
fn search_words(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_lowercase).take(8).collect()
}

/// Which rows a list shows (PRD §28): every current row, and a row at an older price only
/// while it has pieces; an emptied one is history (a scan of its tag still finds it).
pub(crate) const SHOWN: &str = "(v.newer_id IS NULL OR COALESCE((SELECT sb.qty FROM stock_balances sb WHERE sb.variant_id = v.id), 0) > 0)";

const VARIANT_SELECT: &str = "
    SELECT v.id, p.id, p.name, p.brand, p.kind, v.size, v.color, v.sku,
           COALESCE((SELECT code FROM barcodes b WHERE b.variant_id = v.id ORDER BY b.rowid LIMIT 1), ''),
           p.hsn, p.unit, v.mrp, v.price, v.rate_override_bps,
           COALESCE(s.qty, 0), COALESCE(s.value, 0), COALESCE(s.last_unit_cost, 0), v.active,
           v.newer_id, v.newer_id IS NOT NULL OR EXISTS(SELECT 1 FROM variants w WHERE w.newer_id = v.id)
    FROM variants v
    JOIN products p ON p.id = v.product_id
    LEFT JOIN stock_balances s ON s.variant_id = v.id";

/// One size or colour with its stock, on any connection (also inside a transaction).
pub(crate) fn load_variant(conn: &Connection, variant_id: i64) -> StoreResult<VariantInfo> {
    conn.query_row(&format!("{VARIANT_SELECT} WHERE v.id = ?1"), [variant_id], map_variant).optional()?.ok_or_else(|| StoreError::NotFound("Item".into()))
}

fn map_variant(r: &rusqlite::Row) -> rusqlite::Result<VariantInfo> {
    let qty = Qty(r.get(14)?);
    let value = Paise(r.get(15)?);
    let last = Paise(r.get(16)?);
    let pos = retail_domain::costing::StockPosition { qty, value, last_unit_cost: last };
    Ok(VariantInfo {
        variant_id: r.get(0)?,
        product_id: r.get(1)?,
        product_name: r.get(2)?,
        brand: r.get(3)?,
        kind: ProductKind::parse(&r.get::<_, String>(4)?),
        size: r.get(5)?,
        color: r.get(6)?,
        sku: r.get(7)?,
        barcode: r.get(8)?,
        hsn: r.get(9)?,
        unit: r.get(10)?,
        mrp: Paise(r.get(11)?),
        price: Paise(r.get(12)?),
        rate_override_bps: r.get(13)?,
        on_hand: qty,
        unit_cost: pos.unit_cost(),
        active: r.get(17)?,
        newer_id: r.get(18)?,
        other_prices: r.get(19)?,
    })
}

fn sku_fragment(s: &str, n: usize) -> String {
    s.chars().filter(|c| c.is_ascii_alphanumeric()).take(n).collect::<String>().to_ascii_uppercase()
}

/// EAN-13 check digit for a 12-digit body.
pub fn ean13_check_digit(body: &str) -> u32 {
    let sum: u32 = body
        .chars()
        .filter_map(|c| c.to_digit(10))
        .enumerate()
        .map(|(i, d)| if i % 2 == 0 { d } else { d * 3 })
        .sum();
    (10 - sum % 10) % 10
}

/// A new code of the shop's own for a size's tags (EAN-13 starting with 2).
pub(crate) fn new_shop_code(conn: &Connection) -> StoreResult<String> {
    generate_barcode(conn)
}

/// In-store barcode in the GS1 "restricted circulation" range (prefix 2), so it never
/// collides with manufacturer barcodes.
fn generate_barcode(conn: &Connection) -> StoreResult<String> {
    let next: i64 = conn.query_row(
        "SELECT COALESCE(MAX(CAST(substr(code, 2, 11) AS INTEGER)), 0) + 1 FROM barcodes WHERE length(code) = 13 AND code LIKE '2%'",
        [],
        |r| r.get(0),
    )?;
    let body = format!("2{next:011}");
    Ok(format!("{body}{}", ean13_check_digit(&body)))
}

pub(crate) fn barcode_owner(conn: &Connection, code: &str) -> StoreResult<Option<i64>> {
    Ok(conn.query_row("SELECT variant_id FROM barcodes WHERE code = ?1", [code], |r| r.get(0)).optional()?)
}

impl Store {
    /// Creates a product and its variants (a size × colour matrix, a single saree piece, …).
    pub fn create_product(&mut self, user: &User, p: &ProductInput) -> StoreResult<i64> {
        crate::people::require_allowed(self.conn(), user, crate::people::Allow::AddProducts)?;
        check_product(p)?;
        self.tx(|tx| Ok(insert_product(tx, user, p)?.0))
    }

    pub fn add_variant(&mut self, user: &User, product_id: i64, v: &VariantInput) -> StoreResult<i64> {
        let name: String = self
            .conn()
            .query_row("SELECT name FROM products WHERE id = ?1", [product_id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| StoreError::NotFound("Product".into()))?;
        self.tx(|tx| {
            let id = insert_variant(tx, product_id, &name, v)?;
            audit(tx, Some(user.id), "variant.create", "variant", Some(id), "")?;
            Ok(id)
        })
    }

    /// Links a scanned barcode to an existing variant (unknown-barcode flow).
    pub fn attach_barcode(&mut self, user: &User, variant_id: i64, code: &str) -> StoreResult<()> {
        let code = tidy_scan(code);
        if code.is_empty() {
            return invalid("Scan or type the barcode or QR code");
        }
        if code.len() > MAX_CODE {
            return invalid("That code is too long to keep");
        }
        if let Some(owner) = barcode_owner(self.conn(), &code)? {
            if owner == variant_id {
                return Ok(());
            }
            return invalid("This barcode already belongs to another item");
        }
        self.tx(|tx| {
            tx.execute("INSERT INTO barcodes(code, variant_id, created_at) VALUES (?1, ?2, ?3)", (&code, variant_id, now_string()))?;
            audit(tx, Some(user.id), "barcode.attach", "variant", Some(variant_id), &code)
        })
    }

    /// Every barcode kept on a size, its own first (the one its tags print), then the others
    /// in the order they were added: brand barcodes scanned on vendor bills, old tags
    /// (PRD §7.3a).
    pub fn variant_barcodes(&self, variant_id: i64) -> StoreResult<Vec<String>> {
        let mut st = self.conn().prepare("SELECT code FROM barcodes WHERE variant_id = ?1 ORDER BY rowid")?;
        Ok(st.query_map([variant_id], |r| r.get(0))?.collect::<Result<_, _>>()?)
    }

    /// Takes a barcode scanned by mistake off a size (PRD §7.3a). Sales and bills keep the
    /// size, not the code, so no past bill changes. The size's own code (the first, printed on
    /// its tags) stays.
    pub fn remove_barcode(&mut self, user: &User, variant_id: i64, code: &str) -> StoreResult<()> {
        let codes = self.variant_barcodes(variant_id)?;
        let Some(pos) = codes.iter().position(|c| c == code) else {
            return invalid("That barcode is not on this item");
        };
        if pos == 0 {
            return invalid("This is the item's own code, printed on its tags; it stays");
        }
        self.tx(|tx| {
            tx.execute("DELETE FROM barcodes WHERE code = ?1 AND variant_id = ?2", (code, variant_id))?;
            audit(tx, Some(user.id), "barcode.remove", "variant", Some(variant_id), code)
        })
    }

    pub fn update_variant_price(&mut self, user: &User, variant_id: i64, mrp: Paise, price: Paise) -> StoreResult<()> {
        if price.0 <= 0 {
            return invalid("The selling price must be above zero");
        }
        if mrp.0 > 0 && price > mrp {
            return invalid("The selling price cannot be more than the MRP");
        }
        self.tx(|tx| {
            // Pieces at an older price keep it until they are gone (PRD §28).
            let older: Option<(i64, i64)> = tx.query_row("SELECT price, mrp FROM variants WHERE id = ?1 AND newer_id IS NOT NULL", [variant_id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            if let Some((was, was_mrp)) = older
                && (was, was_mrp) != (price.0, mrp.0)
            {
                let name = load_variant(tx, variant_id)?.display_name();
                return invalid(format!("{name} at {} is an older price: those pieces sell at it until they are gone", Paise(was).format_inr_short()));
            }
            // A new selling price starts its date; the MRP alone does not.
            let n = tx.execute("UPDATE variants SET mrp = ?1, price = ?2, price_since = CASE WHEN price <> ?2 THEN ?4 ELSE price_since END WHERE id = ?3", (mrp.0, price.0, variant_id, now_string()))?;
            if n == 0 {
                return Err(StoreError::NotFound("Item".into()));
            }
            audit(tx, Some(user.id), "variant.price", "variant", Some(variant_id), &format!("mrp={} price={}", mrp.to_plain(), price.to_plain()))
        })
    }

    /// Fixes product details (brand, item, model, section, category, other details, HSN,
    /// reorder level); the name is made again from the brand, item, and model. Bills already
    /// made keep the name and HSN they were printed with. Every detail comes from the shop's
    /// lists, spelled as the list spells it (a value the product already has may stay);
    /// renaming a value everywhere is [`Store::rename_detail`].
    pub fn update_product(&mut self, user: &User, product_id: i64, e: &ProductEdit) -> StoreResult<()> {
        check_hsn(&e.hsn)?;
        self.tx(|tx| edit_product_in(tx, user, product_id, e))
    }

    /// Saves Edit product (the user, 2026-11-24: editing works the way adding does) as one
    /// change: the product's details, each size's price and MRP where they changed, a barcode
    /// added to a size (its old codes still scan), and new sizes and colours. Returns how
    /// many sizes and colours were added.
    pub fn save_product_edit(&mut self, user: &User, product_id: i64, e: &ProductEdit, sizes: &[SizeEdit], new: &[VariantInput], removed: &[i64]) -> StoreResult<usize> {
        check_hsn(&e.hsn)?;
        for v in sizes {
            check_price(v.mrp, v.price)?;
        }
        for v in new {
            check_price(v.mrp, v.price)?;
        }
        self.tx(|tx| {
            edit_product_in(tx, user, product_id, e)?;
            // Sizes added by mistake and never used go first, so a new one can take their place.
            for v in removed {
                crate::remove::remove_size_in(tx, user, product_id, *v)?;
            }
            let name: String = tx.query_row("SELECT name FROM products WHERE id = ?1", [product_id], |r| r.get(0))?;
            for v in sizes {
                let (mrp, price, of, newer): (i64, i64, i64, Option<i64>) =
                    tx.query_row("SELECT mrp, price, product_id, newer_id FROM variants WHERE id = ?1", [v.variant_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
                if of != product_id {
                    return invalid("That size is not on this product");
                }
                // Pieces at an older price keep it until they are gone (the user, 2026-12-06:
                // "we don't change prices of old items").
                if newer.is_some() && (mrp, price) != (v.mrp.0, v.price.0) {
                    let name = load_variant(tx, v.variant_id)?.display_name();
                    return invalid(format!("{name} at {} is an older price: those pieces sell at it until they are gone", Paise(price).format_inr_short()));
                }
                if (mrp, price) != (v.mrp.0, v.price.0) {
                    tx.execute("UPDATE variants SET mrp = ?1, price = ?2, price_since = CASE WHEN price <> ?2 THEN ?4 ELSE price_since END WHERE id = ?3", params![v.mrp.0, v.price.0, v.variant_id, now_string()])?;
                    audit(tx, Some(user.id), "variant.price", "variant", Some(v.variant_id), &format!("mrp={} price={}", v.mrp.to_plain(), v.price.to_plain()))?;
                }
                let code = &*tidy_scan(&v.barcode);
                if !code.is_empty() {
                    match barcode_owner(tx, code)? {
                        Some(owner) if owner == v.variant_id => {}
                        Some(_) => return invalid(format!("Barcode {code} already belongs to another item")),
                        None => {
                            tx.execute("INSERT INTO barcodes(code, variant_id, created_at) VALUES (?1, ?2, ?3)", (code, v.variant_id, now_string()))?;
                            audit(tx, Some(user.id), "barcode.attach", "variant", Some(v.variant_id), code)?;
                        }
                    }
                }
            }
            for v in new {
                let id = insert_variant(tx, product_id, &name, v)?;
                audit(tx, Some(user.id), "variant.create", "variant", Some(id), "")?;
            }
            Ok(new.len())
        })
    }

    /// Stops (or resumes) selling one size/colour. History is kept.
    pub fn set_variant_active(&mut self, user: &User, variant_id: i64, active: bool) -> StoreResult<()> {
        self.tx(|tx| {
            // A size stopped stops its pieces at older prices too.
            tx.execute("UPDATE variants SET active = ?1 WHERE id = ?2 OR newer_id = ?2", params![active, variant_id])?;
            audit(tx, Some(user.id), if active { "variant.resume" } else { "variant.stop" }, "variant", Some(variant_id), "")
        })
    }

    pub fn variant(&self, variant_id: i64) -> StoreResult<VariantInfo> {
        load_variant(self.conn(), variant_id)
    }

    /// Exact barcode or SKU match for the scanner (PRD §11.2).
    pub fn find_by_code(&self, code: &str) -> StoreResult<Option<VariantInfo>> {
        let code = &*tidy_scan(code);
        if code.is_empty() {
            return Ok(None);
        }
        let by_barcode = self
            .conn()
            .query_row(&format!("{VARIANT_SELECT} WHERE v.id = (SELECT variant_id FROM barcodes WHERE code = ?1) AND v.active = 1"), [code], map_variant)
            .optional()?;
        if by_barcode.is_some() {
            return Ok(by_barcode);
        }
        Ok(self
            .conn()
            .query_row(&format!("{VARIANT_SELECT} WHERE upper(v.sku) = upper(?1) AND v.active = 1"), [code], map_variant)
            .optional()?)
    }

    /// Items for the words typed, in any order: every word must be found in the item's
    /// brand, item, sub-item, model, section, category, size, colour, SKU, or one of the
    /// owner's own details (2026-12-06: "search by anything or any combination, till
    /// size"). A word of one or two letters or digits (M, XL, 40) is looked for at the start
    /// of a word, so "jeans m" does not bring every name with an m in it; a longer word
    /// anywhere, so part of a model number finds it.
    pub fn search_variants(&self, text: &str, limit: i64) -> StoreResult<Vec<VariantInfo>> {
        let words = search_words(text);
        let mut sql = format!(
            "WITH said AS MATERIALIZED (
                 SELECT v.id AS vid, {SEARCH_HAY} AS h
                 FROM variants v JOIN products p ON p.id = v.product_id
                 WHERE v.active = 1 AND p.active = 1 AND {SHOWN}),
             hay AS MATERIALIZED (SELECT vid, {SEARCH_SPACED} AS t FROM said)
             {VARIANT_SELECT} WHERE v.id IN (SELECT vid FROM hay WHERE 1"
        );
        let mut likes = Vec::new();
        for w in &words {
            let w = w.replace('\\', "\\\\").replace('%', "\\%");
            likes.push(if w.chars().count() <= 2 { format!("% {w}%") } else { format!("%{w}%") });
            sql.push_str(&format!(" AND t LIKE ?{} ESCAPE '\\'", likes.len()));
        }
        sql.push_str(&format!(") ORDER BY p.name, v.size, v.color LIMIT {}", limit.clamp(1, 1000)));
        let mut st = self.conn().prepare(&sql)?;
        let rows = st.query_map(rusqlite::params_from_iter(likes.iter()), map_variant)?;
        let mut found: Vec<VariantInfo> = rows.collect::<Result<_, _>>()?;
        // Sizes in the order they are worn (M, L, XL), as everywhere else.
        let key = |v: &VariantInfo| crate::details::size_order(&v.size.trim().to_lowercase());
        found.sort_by(|a, b| a.product_name.cmp(&b.product_name).then_with(|| key(a).cmp(&key(b))).then_with(|| a.color.cmp(&b.color)).then_with(|| a.older().cmp(&b.older())));
        Ok(found)
    }

    /// A size's prices with the pieces at each (PRD §28): its rows at older prices that still
    /// have pieces, oldest first, then its current row. One row when the size has one price.
    pub fn size_prices(&self, variant_id: i64) -> StoreResult<Vec<VariantInfo>> {
        let mut st = self.conn().prepare(&format!(
            "{VARIANT_SELECT}
             WHERE (v.id = (SELECT COALESCE(x.newer_id, x.id) FROM variants x WHERE x.id = ?1)
                    OR v.newer_id = (SELECT COALESCE(x.newer_id, x.id) FROM variants x WHERE x.id = ?1))
               AND {SHOWN}
             ORDER BY v.newer_id IS NULL, v.id"
        ))?;
        let rows = st.query_map([variant_id], map_variant)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// When each of a product's size rows got its selling price (`YYYY-MM-DD`): the last time
    /// its price changed, or when the row was made (Edit product's "Price now, since …" and
    /// "Older price, since …", the user, 2026-12-06).
    pub fn prices_since(&self, product_id: i64) -> StoreResult<std::collections::HashMap<i64, String>> {
        let mut st = self.conn().prepare("SELECT id, substr(COALESCE(price_since, created_at), 1, 10) FROM variants WHERE product_id = ?1")?;
        let rows = st.query_map([product_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn product_variants(&self, product_id: i64) -> StoreResult<Vec<VariantInfo>> {
        // A size's new-price row takes its older row's place, with the older right after it
        // (PRD §28), so the sizes keep the order they were made in.
        let mut st = self.conn().prepare(&format!(
            "{VARIANT_SELECT} WHERE v.product_id = ?1
             ORDER BY (SELECT MIN(w.id) FROM variants w WHERE w.id = COALESCE(v.newer_id, v.id) OR w.newer_id = COALESCE(v.newer_id, v.id)),
                      v.newer_id IS NOT NULL, v.id"
        ))?;
        let rows = st.query_map([product_id], map_variant)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn products(&self, search: &str) -> StoreResult<Vec<ProductSummary>> {
        let like = format!("%{}%", search.trim().to_lowercase());
        self.product_summaries("lower(p.name || ' ' || p.brand || ' ' || p.department || ' ' || p.category) LIKE ?1", [like])
    }

    /// One product's line as Products lists it (active products only), without reading the
    /// others (2026-11-28: opening a product read all 3,333 of a big shop to find it).
    pub fn product_summary(&self, product_id: i64) -> StoreResult<Option<ProductSummary>> {
        Ok(self.product_summaries("p.id = ?1", [product_id])?.into_iter().next())
    }

    fn product_summaries(&self, filter: &str, params: impl rusqlite::Params) -> StoreResult<Vec<ProductSummary>> {
        let mut st = self.conn().prepare(&format!(
            "SELECT p.id, p.name, p.brand, p.department, p.category, p.kind, p.hsn, COUNT(v.id),
                    COALESCE(SUM(s.qty), 0), COALESCE(SUM(s.value), 0), COALESCE(MIN(v.price), 0), COALESCE(MAX(v.price), 0), p.reorder_level, p.item, p.model, p.sub_item
             FROM products p
             LEFT JOIN variants v ON v.product_id = p.id AND v.active = 1
             LEFT JOIN stock_balances s ON s.variant_id = v.id
             WHERE p.active = 1 AND {filter}
             GROUP BY p.id ORDER BY p.name"
        ))?;
        let rows = st.query_map(params, |r| {
            Ok(ProductSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                brand: r.get(2)?,
                section: r.get(3)?,
                category: r.get(4)?,
                kind: ProductKind::parse(&r.get::<_, String>(5)?),
                hsn: r.get(6)?,
                variant_count: r.get(7)?,
                on_hand: Qty(r.get(8)?),
                stock_value: Paise(r.get(9)?),
                min_price: Paise(r.get(10)?),
                max_price: Paise(r.get(11)?),
                reorder_level: r.get(12)?,
                item: r.get(13)?,
                model: r.get(14)?,
                sub_item: r.get(15)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The product added last, or the last one of `brand` (whatever the capitals and
    /// spaces), for Add product to fill in from. Stopped products count too.
    pub fn last_product(&self, brand: Option<&str>) -> StoreResult<Option<ProductTemplate>> {
        match brand {
            Some(b) => self.last_product_with(Detail::Brand, b),
            None => self.last_product_with_any(),
        }
    }

    fn last_product_with_any(&self) -> StoreResult<Option<ProductTemplate>> {
        self.last_product_where(|_, _| true)
    }

    /// The last product with this brand or item (whatever the capitals and spaces), for Add
    /// product to fill in from when one is picked.
    pub fn last_product_with(&self, detail: Detail, value: &str) -> StoreResult<Option<ProductTemplate>> {
        let want = detail_key(value);
        self.last_product_where(|brand, item| match detail {
            Detail::Item => detail_key(item) == want,
            _ => detail_key(brand) == want,
        })
    }

    fn last_product_where(&self, keep: impl Fn(&str, &str) -> bool) -> StoreResult<Option<ProductTemplate>> {
        let mut st = self.conn().prepare("SELECT id, name, kind, brand, department, category, hsn, reorder_level, item, model FROM products ORDER BY id DESC")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let brand: String = r.get(3)?;
            let item: String = r.get(8)?;
            if !keep(&brand, &item) {
                continue;
            }
            let id: i64 = r.get(0)?;
            let mut sizes: Vec<String> = Vec::new();
            for v in self.product_variants(id)? {
                if !v.size.is_empty() && !sizes.iter().any(|s| s.eq_ignore_ascii_case(&v.size)) {
                    sizes.push(v.size);
                }
            }
            return Ok(Some(ProductTemplate {
                id,
                name: r.get(1)?,
                item,
                model: r.get(9)?,
                kind: ProductKind::parse(&r.get::<_, String>(2)?),
                brand,
                section: r.get(4)?,
                category: r.get(5)?,
                hsn: r.get(6)?,
                reorder_level: r.get(7)?,
                sizes,
                attributes: self.product_attributes(id)?,
            }));
        }
        Ok(None)
    }

    pub fn product_attributes(&self, product_id: i64) -> StoreResult<Vec<(String, String)>> {
        let raw: String = self.conn().query_row("SELECT attributes FROM products WHERE id = ?1", [product_id], |r| r.get(0))?;
        let map: std::collections::BTreeMap<String, String> = serde_json::from_str(&raw)?;
        Ok(map.into_iter().collect())
    }
}


/// Edit details inside a change: the product's brand, item, sub-item, model, other details,
/// HSN, and reorder level, each checked against its list.
fn edit_product_in(tx: &Connection, user: &User, product_id: i64, e: &ProductEdit) -> StoreResult<()> {
    let hsn = e.hsn.trim().to_string();
    let now: Option<(String, String, String, String, String, String)> = tx
        .query_row("SELECT brand, department, category, item, model, sub_item FROM products WHERE id = ?1", [product_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
        .optional()?;
    let Some((was_brand, was_section, was_category, was_item, was_model, was_sub_item)) = now else {
        return Err(StoreError::NotFound("Product".into()));
    };
    let was_details = product_attributes_in(tx, product_id)?;
    let brand = list_value(tx, &Detail::Brand, &e.brand, Some(&was_brand))?;
    let item = list_value(tx, &Detail::Item, &e.item, Some(&was_item))?;
    // The model must be on the brand's own list; the one it had is kept only while the
    // brand stays the same.
    let same_brand = crate::cuts::detail_key(&brand) == crate::cuts::detail_key(&was_brand);
    let model = list_value(tx, &Detail::Model(brand.clone()), &e.model, same_brand.then_some(was_model.as_str()))?;
    // Likewise the sub-item must be on the item's own list.
    let same_item = crate::cuts::detail_key(&item) == crate::cuts::detail_key(&was_item);
    let sub_item = list_value(tx, &Detail::SubItem(item.clone()), &e.sub_item, same_item.then_some(was_sub_item.as_str()))?;
    let section = list_value(tx, &Detail::Section, &e.section, Some(&was_section))?;
    let category = list_value(tx, &Detail::Category, &e.category, Some(&was_category))?;
    if item.is_empty() {
        return invalid("Pick what it is from your items: Vest, Pant, Saree…");
    }
    let details = checked_details(tx, &e.attributes, &was_details)?;
    if let Some(other) = same_product(tx, &brand, &sub_item, &item, &model, Some(product_id))? {
        return invalid(format!("{other} is already a product. Change the model or design, or add these sizes and colours to {other}"));
    }
    let name = product_name(&brand, &sub_item, &item, &model);
    let n = tx.execute(
        "UPDATE products SET name = ?1, brand = ?2, item = ?3, sub_item = ?4, model = ?5, department = ?6, category = ?7, hsn = ?8, reorder_level = ?9, attributes = ?10 WHERE id = ?11",
        params![name, brand, item, sub_item, model, section, category, hsn, e.reorder_level.max(0), details_json(&details)?, product_id],
    )?;
    if n == 0 {
        return Err(StoreError::NotFound("Product".into()));
    }
    audit(tx, Some(user.id), "product.update", "product", Some(product_id), &name)
}

fn product_attributes_in(conn: &Connection, product_id: i64) -> StoreResult<Vec<(String, String)>> {
    let raw: String = conn.query_row("SELECT attributes FROM products WHERE id = ?1", [product_id], |r| r.get(0))?;
    let map: std::collections::BTreeMap<String, String> = serde_json::from_str(&raw)?;
    Ok(map.into_iter().collect())
}

fn check_price(mrp: Paise, price: Paise) -> StoreResult<()> {
    if price.0 <= 0 {
        return invalid("Every size needs a selling price above zero");
    }
    if mrp.0 > 0 && price > mrp {
        return invalid(format!("Selling price {price} is more than the MRP {mrp}"));
    }
    Ok(())
}

fn check_hsn(hsn: &str) -> StoreResult<()> {
    let hsn = hsn.trim();
    if hsn.is_empty() || !hsn.chars().all(|c| c.is_ascii_digit()) || hsn.len() < 4 || hsn.len() > 8 {
        return invalid("Enter the HSN code (4 to 8 digits). Ask your accountant if you are unsure");
    }
    Ok(())
}

/// The product, other than `except`, with this brand, item, and model, as lists spell them.
fn same_product(conn: &Connection, brand: &str, sub_item: &str, item: &str, model: &str, except: Option<i64>) -> StoreResult<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT name FROM products WHERE item <> '' AND brand = ?1 AND item = ?2 AND model = ?3 AND sub_item = ?4 AND id <> ?5",
            params![brand, item, model, sub_item, except.unwrap_or(-1)],
            |r| r.get(0),
        )
        .optional()?)
}

fn details_json(details: &[(String, String)]) -> StoreResult<String> {
    Ok(serde_json::to_string(&details.iter().cloned().collect::<std::collections::BTreeMap<_, _>>())?)
}

/// Checks a new product's numbers and codes before anything is saved; its details are
/// checked against the lists when it is saved ([`insert_product`]).
pub(crate) fn check_product(p: &ProductInput) -> StoreResult<()> {
    if p.item.trim().is_empty() {
        return invalid("Pick what it is from your items: Vest, Pant, Saree…");
    }
    check_hsn(&p.hsn)?;
    if p.variants.is_empty() {
        return invalid("Add at least one size, colour, or piece");
    }
    let mut seen = std::collections::HashSet::new();
    for v in &p.variants {
        if !seen.insert((v.size.trim().to_lowercase(), v.color.trim().to_lowercase())) && !(v.size.trim().is_empty() && v.color.trim().is_empty() && p.kind == ProductKind::Saree) {
            return invalid(format!("Size '{}' and colour '{}' are listed twice", v.size.trim(), v.color.trim()));
        }
        if v.price.0 <= 0 {
            return invalid("Every item needs a selling price above zero");
        }
        if v.mrp.0 > 0 && v.price > v.mrp {
            return invalid(format!("Selling price {} is more than the MRP {}", v.price, v.mrp));
        }
    }
    Ok(())
}

/// Saves a checked product and its variants inside a transaction; returns the product and
/// its variants in input order. Every detail must be on the shop's lists (PRD §7.1), and no
/// other product may have the same brand, item, and model.
pub(crate) fn insert_product(tx: &Connection, user: &User, p: &ProductInput) -> StoreResult<(i64, Vec<i64>)> {
    let hsn = p.hsn.trim();
    let brand = list_value(tx, &Detail::Brand, &p.brand, None)?;
    let item = list_value(tx, &Detail::Item, &p.item, None)?;
    let sub_item = list_value(tx, &Detail::SubItem(item.clone()), &p.sub_item, None)?;
    let model = list_value(tx, &Detail::Model(brand.clone()), &p.model, None)?;
    let section = list_value(tx, &Detail::Section, &p.department, None)?;
    let category = list_value(tx, &Detail::Category, &p.category, None)?;
    let details = checked_details(tx, &p.attributes, &[])?;
    if let Some(other) = same_product(tx, &brand, &sub_item, &item, &model, None)? {
        return invalid(format!("{other} is already a product. Add these sizes and colours to it, or pick another model or design"));
    }
    // The item decides how it is sold (PRD §7.1a); an item not set yet keeps what was asked.
    let (kind, unit) = match crate::items::setting_of(tx, &crate::cuts::detail_key(&item))? {
        Some(s) => (s.sold_as.kind(), s.sold_as.unit().to_string()),
        None => {
            // The first product of an item not set yet sets it: the item is sold this way.
            let way = crate::items::SoldAs::from_kind(p.kind);
            tx.execute("INSERT OR IGNORE INTO item_settings(key, sold_as, hsn) VALUES (?1, ?2, ?3)", params![crate::cuts::detail_key(&item), way.as_str(), hsn])?;
            (p.kind, if p.unit.trim().is_empty() { way.unit().to_string() } else { p.unit.trim().to_string() })
        }
    };
    let name = product_name(&brand, &sub_item, &item, &model);
    tx.execute(
        "INSERT INTO products(name, brand, item, sub_item, model, department, category, kind, hsn, unit, reorder_level, attributes, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        params![name, brand, item, sub_item, model, section, category, kind.as_str(), hsn, unit, p.reorder_level.max(0), details_json(&details)?, now_string()],
    )?;
    let pid = tx.last_insert_rowid();
    let mut variants = Vec::with_capacity(p.variants.len());
    for v in &p.variants {
        variants.push(insert_variant(tx, pid, &name, v)?);
    }
    audit(tx, Some(user.id), "product.create", "product", Some(pid), &name)?;
    Ok((pid, variants))
}

fn insert_variant(conn: &Connection, product_id: i64, product_name: &str, v: &VariantInput) -> StoreResult<i64> {
    // Sizes and colours come from the shop's lists too.
    let size = list_value(conn, &Detail::Size, &v.size, None)?;
    let color = list_value(conn, &Detail::Colour, &v.color, None)?;
    let v = &VariantInput { size, color, ..v.clone() };
    // A size and colour once per product (pieces with neither, such as one-of-a-kind sarees,
    // may repeat).
    let both = [v.size.as_str(), v.color.as_str()].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" ");
    if !both.is_empty()
        && conn.query_row("SELECT EXISTS(SELECT 1 FROM variants WHERE product_id = ?1 AND size = ?2 AND color = ?3)", params![product_id, v.size, v.color], |r| r.get::<_, bool>(0))?
    {
        return invalid(format!("{both} is already on {product_name}"));
    }
    let mut sku = v.sku.trim().to_ascii_uppercase();
    if sku.is_empty() {
        let base = format!("{}-{}-{}", sku_fragment(product_name, 4), sku_fragment(&v.color, 3), sku_fragment(&v.size, 4));
        let base = base.trim_matches('-').replace("--", "-");
        sku = base.clone();
        let mut n = 1;
        while conn.query_row("SELECT EXISTS(SELECT 1 FROM variants WHERE sku = ?1)", [&sku], |r| r.get::<_, bool>(0))? {
            n += 1;
            sku = format!("{base}-{n}");
        }
    } else if conn.query_row("SELECT EXISTS(SELECT 1 FROM variants WHERE sku = ?1)", [&sku], |r| r.get::<_, bool>(0))? {
        return invalid(format!("Item code {sku} is already used"));
    }
    conn.execute(
        "INSERT INTO variants(product_id, size, color, sku, mrp, price, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![product_id, v.size.trim(), v.color.trim(), sku, v.mrp.0, v.price.0, now_string()],
    )?;
    let vid = conn.last_insert_rowid();
    // The size's own code comes first, for its tags. A maker's long or unusual code (a QR web
    // address) cannot print as our tag: the size gets the shop's code, and theirs beside it.
    let given = tidy_scan(&v.barcode);
    let own = if prints_on_a_tag(&given) { given.clone() } else { generate_barcode(conn)? };
    let mut codes = vec![own];
    if !given.is_empty() && !prints_on_a_tag(&given) {
        codes.push(given);
    }
    for code in codes {
        if barcode_owner(conn, &code)?.is_some() {
            return invalid(format!("Barcode {code} already belongs to another item"));
        }
        conn.execute("INSERT INTO barcodes(code, variant_id, created_at) VALUES (?1, ?2, ?3)", (&code, vid, now_string()))?;
    }
    conn.execute("INSERT INTO stock_balances(variant_id) VALUES (?1)", [vid])?;
    Ok(vid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ean13() {
        assert_eq!(ean13_check_digit("400638133393"), 1);
        assert_eq!(ean13_check_digit("890100000001"), 9);
    }
}
