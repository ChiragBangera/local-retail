//! Price lists (PRD §11.4, §12 "named price lists such as retail, wholesale, and VIP"; built
//! 2026-11-21 with a safe default: the shop has none until the owner makes one). A list is a
//! name customers are given ("Wholesale", "Regular customers") and a share off the selling
//! price. The owner puts a customer on a list from their page; at the counter, that
//! customer's goods lines get the list's share off, as their own price:
//!
//! - never below the item's safe price, and never without a known cost (the line keeps its
//!   price, with the reason beside it), the same rule as a scheduled sale;
//! - a line in a live sale keeps the sale and not the list, so the two never add up;
//! - a counter discount the cashier gives is added on top, and is checked against the safe
//!   price as always;
//! - each line keeps which list it used and how much, and a bill with no discount reason is
//!   given the list's name as its reason, so Discount Watch shows the lists apart.
//!
//! Stopping a list keeps its customers on it but gives no price off until it is started again.

use retail_domain::Paise;
use retail_domain::money::div_round;
use rusqlite::{Connection, OptionalExtension, params};

use crate::clock::now_string;
use crate::cuts::detail_key;
use crate::posting::audit;
use crate::sales::{Cart, CartDiscount};
use crate::setup::{User, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

/// The most a price list takes off: half the selling price.
pub const MOST_OFF_BPS: i64 = 5_000;

/// A price list as the owner made it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceList {
    pub id: i64,
    pub name: String,
    /// The share off the selling price, in basis points.
    pub off_bps: i64,
    pub active: bool,
    /// How many customers are on it.
    pub customers: i64,
}

/// What a price list gave one line of a bill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedList {
    pub list_id: i64,
    pub name: String,
    pub amount: Paise,
}

fn tidy(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn check(name: &str, off_bps: i64) -> StoreResult<String> {
    let name = tidy(name);
    if name.chars().count() < 2 || name.chars().count() > 30 {
        return invalid("Name the price list in 2 to 30 letters, for example Wholesale");
    }
    if off_bps <= 0 || off_bps > MOST_OFF_BPS {
        return invalid("A price list takes between 0.01% and 50% off the selling price");
    }
    Ok(name)
}

/// The list a customer is on, when it is started.
pub(crate) fn customer_list(conn: &Connection, customer_id: i64) -> StoreResult<Option<(i64, String, i64)>> {
    Ok(conn
        .query_row(
            "SELECT l.id, l.name, l.off_bps FROM customers c JOIN price_lists l ON l.id = c.price_list_id WHERE c.id = ?1 AND l.active = 1",
            [customer_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?)
}

/// Gives the customer's list price on each goods line not in a sale (see the module notes),
/// adding to `out`'s discounts; `applied` and `notes` are per line.
pub(crate) fn apply(conn: &Connection, cart: &Cart, out: &mut Cart, applied: &mut [Option<AppliedList>], notes: &mut [String], in_sale: &[bool]) -> StoreResult<()> {
    let Some(customer) = cart.customer.as_ref().and_then(|c| c.id) else { return Ok(()) };
    let Some((list_id, name, off_bps)) = customer_list(conn, customer)? else { return Ok(()) };
    let (margin, allowance) = crate::campaigns::pricing_settings(conn)?;
    for (i, l) in cart.lines.iter().enumerate() {
        let (Some(vid), false) = (l.variant_id, l.is_service) else { continue };
        if in_sale[i] {
            continue;
        }
        let price = Paise(l.unit_price);
        let each = price - price.mul_bps(off_bps);
        let cost = crate::posting::load_position(conn, vid)?.unit_cost();
        if cost.0 <= 0 {
            notes[i] = format!("No {name} price: no cost known to check it");
            continue;
        }
        let safe = retail_domain::pricing::floor_incl(cost, allowance, margin, crate::campaigns::gst_rate_at(conn, vid, each)?);
        if each < safe {
            notes[i] = format!("No {name} price: {} is below the safe price {} today", each.format_inr(), safe.format_inr());
            continue;
        }
        let gross = Paise(div_round(l.unit_price as i128 * l.qty as i128, 1000));
        let off = gross.mul_bps(off_bps);
        let manual = match l.discount {
            CartDiscount::None => Paise::ZERO,
            CartDiscount::Percent(b) => (gross - off).mul_bps(b),
            CartDiscount::Amount(p) => Paise(p),
        };
        out.lines[i].discount = CartDiscount::Amount((off + manual).0);
        notes[i] = format!("{name} price: {} each", each.format_inr());
        applied[i] = Some(AppliedList { list_id, name: name.clone(), amount: off });
    }
    if out.discount_reason.trim().is_empty() && applied.iter().any(Option::is_some) {
        out.discount_reason = format!("{name} price list");
    }
    Ok(())
}

impl Store {
    /// The shop's price lists, started ones first, then by name.
    pub fn price_lists(&self) -> StoreResult<Vec<PriceList>> {
        let mut st = self.conn().prepare(
            "SELECT l.id, l.name, l.off_bps, l.active, (SELECT COUNT(*) FROM customers c WHERE c.price_list_id = l.id)
             FROM price_lists l ORDER BY l.active DESC, l.name COLLATE NOCASE",
        )?;
        let rows = st.query_map([], |r| Ok(PriceList { id: r.get(0)?, name: r.get(1)?, off_bps: r.get(2)?, active: r.get(3)?, customers: r.get(4)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Makes a price list (owner only).
    pub fn add_price_list(&mut self, owner: &User, name: &str, off_bps: i64) -> StoreResult<i64> {
        require_owner(owner)?;
        let name = check(name, off_bps)?;
        self.tx(|tx| {
            let taken: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM price_lists WHERE key = ?1)", [detail_key(&name)], |r| r.get(0))?;
            if taken {
                return invalid(format!("There is already a price list called {name}"));
            }
            tx.execute("INSERT INTO price_lists(name, key, off_bps, active, created_at) VALUES (?1, ?2, ?3, 1, ?4)", params![name, detail_key(&name), off_bps, now_string()])?;
            let id = tx.last_insert_rowid();
            audit(tx, Some(owner.id), "price_list.add", "price_list", Some(id), &format!("{name} {off_bps} bps"))?;
            Ok(id)
        })
    }

    /// Changes a price list's name, share off, or whether it is started (owner only). Bills
    /// already made keep what they gave.
    pub fn edit_price_list(&mut self, owner: &User, id: i64, name: &str, off_bps: i64, active: bool) -> StoreResult<()> {
        require_owner(owner)?;
        let name = check(name, off_bps)?;
        self.tx(|tx| {
            let taken: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM price_lists WHERE key = ?1 AND id <> ?2)", params![detail_key(&name), id], |r| r.get(0))?;
            if taken {
                return invalid(format!("There is already a price list called {name}"));
            }
            let n = tx.execute("UPDATE price_lists SET name = ?1, key = ?2, off_bps = ?3, active = ?4 WHERE id = ?5", params![name, detail_key(&name), off_bps, active, id])?;
            if n == 0 {
                return Err(StoreError::NotFound("Price list".into()));
            }
            audit(tx, Some(owner.id), "price_list.edit", "price_list", Some(id), &format!("{name} {off_bps} bps{}", if active { "" } else { " stopped" }))
        })
    }

    /// Puts a customer on a price list, or takes them off it with `None` (owner only).
    pub fn set_customer_price_list(&mut self, owner: &User, customer_id: i64, list: Option<i64>) -> StoreResult<()> {
        require_owner(owner)?;
        self.tx(|tx| {
            if let Some(l) = list {
                let found: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM price_lists WHERE id = ?1)", [l], |r| r.get(0))?;
                if !found {
                    return Err(StoreError::NotFound("Price list".into()));
                }
            }
            let n = tx.execute("UPDATE customers SET price_list_id = ?1 WHERE id = ?2", params![list, customer_id])?;
            if n == 0 {
                return Err(StoreError::NotFound("Customer".into()));
            }
            audit(tx, Some(owner.id), "customer.price_list", "customer", Some(customer_id), &list.map(|l| l.to_string()).unwrap_or_else(|| "none".into()))
        })
    }

    /// The price list a customer is on (started or not), if any: its id and name.
    pub fn customer_price_list(&self, customer_id: i64) -> StoreResult<Option<(i64, String, bool)>> {
        Ok(self
            .conn()
            .query_row("SELECT l.id, l.name, l.active FROM customers c JOIN price_lists l ON l.id = c.price_list_id WHERE c.id = ?1", [customer_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?)
    }
}
