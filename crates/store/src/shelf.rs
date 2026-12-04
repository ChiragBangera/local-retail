//! Pieces already in the shop (switch-over module §2, §3): when the shop starts with the app,
//! the owner adds each product with how many of each size are on the shelf and what one piece
//! cost, as opening stock in the same step. The old program's tag on each size is scanned in
//! and kept as an extra barcode, so the pieces keep their tags. A size whose old tag already
//! belongs to another item (the old program printed the same code for different goods), or
//! that has pieces but no old tag, goes on the list of tags to print, and gets the shop's own
//! code on its new tag.
//!
//! Everything for one product (the product, its sizes, the kept tags, the opening stock and
//! its journal, and the tags to print) is one transaction.

use retail_domain::{Paise, Qty};
use rusqlite::params;

use crate::catalog::{ProductInput, barcode_owner, check_product, insert_product, load_variant, variant_name};
use crate::clock::now_string;
use crate::old_records::old_tag_price;
use crate::posting::audit;
use crate::purchase::opening_stock_in;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// What is on the shelf for one size or colour, in the same order as the product's variants.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShelfLine {
    pub qty: Qty,
    /// The cost price of one piece before GST, as on the vendor's bill; the stock is booked
    /// at our cost (with the GST the shop cannot claim back).
    pub unit_cost: Paise,
    /// The old program's tag as the scanner typed it; empty when the pieces have none.
    pub old_tag: String,
}

/// A size that needs new tags, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retag {
    pub variant_id: i64,
    /// "Shirt · 40 · White".
    pub name: String,
    pub qty: Qty,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfResult {
    pub product_id: i64,
    /// Pieces and their value at cost.
    pub pieces: Qty,
    pub value: Paise,
    /// Sizes whose old tag was kept.
    pub kept: usize,
    pub retag: Vec<Retag>,
}

/// A piece waiting for a new tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagToPrint {
    pub id: i64,
    pub variant_id: i64,
    pub name: String,
    pub qty: Qty,
    pub reason: String,
    pub added: String,
}

/// The brand's own barcode inside an old tag: the old program wrote "A" and the 13 digits.
pub fn brand_barcode(old_tag: &str) -> Option<&str> {
    let rest = old_tag.strip_prefix('A')?;
    (rest.len() == 13 && rest.chars().all(|c| c.is_ascii_digit())).then_some(rest)
}

/// Lines up tags for `qty` pieces of an item, with why.
pub(crate) fn queue_tags(tx: &rusqlite::Connection, user: &User, variant_id: i64, qty: Qty, reason: &str) -> StoreResult<()> {
    queue(tx, user, variant_id, qty, reason)
}

fn queue(tx: &rusqlite::Connection, user: &User, variant_id: i64, qty: Qty, reason: &str) -> StoreResult<()> {
    tx.execute(
        "INSERT INTO tags_to_print(variant_id, qty, reason, created_at, created_by) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![variant_id, qty.0, reason, now_string(), user.id],
    )?;
    Ok(())
}

impl Store {
    /// Adds a product whose pieces are already in the shop: its sizes, the opening stock at
    /// the owner's cost, the old tags kept, and new tags listed where needed. Owner only.
    pub fn add_from_shelf(&mut self, owner: &User, p: &ProductInput, shelf: &[ShelfLine]) -> StoreResult<ShelfResult> {
        require_owner(owner)?;
        if shelf.len() != p.variants.len() {
            return invalid("Each size needs its pieces on the shelf");
        }
        if p.variants.iter().any(|v| !v.barcode.trim().is_empty()) {
            return invalid("Scan old tags as old tags; the shop's own code is made for each size");
        }
        check_product(p)?;
        for (i, l) in shelf.iter().enumerate() {
            if l.qty.0 < 0 {
                return invalid(format!("Line {}: pieces on the shelf cannot be below zero", i + 1));
            }
            if l.qty.is_positive() && l.unit_cost.0 <= 0 {
                return invalid(format!("Line {}: type the cost price of one piece, before GST", i + 1));
            }
        }
        if !shelf.iter().any(|l| l.qty.is_positive()) {
            return invalid("Type how many pieces are on the shelf for at least one size");
        }
        self.tx(|tx| {
            let (pid, variants) = insert_product(tx, owner, p)?;
            let mut result = ShelfResult { product_id: pid, pieces: Qty::ZERO, value: Paise::ZERO, kept: 0, retag: Vec::new() };
            for (vid, line) in variants.iter().zip(shelf) {
                let v = load_variant(tx, *vid)?;
                let label = v.display_name();
                let tag = &*retail_domain::tags::tidy_scan(&line.old_tag);
                let mut needs: Option<String> = None;
                if tag.is_empty() {
                    if line.qty.is_positive() {
                        needs = Some("No old tag was scanned".into());
                    }
                } else if let Some(other) = barcode_owner(tx, tag)? {
                    let other = load_variant(tx, other)?.display_name();
                    needs = Some(format!("Its old tag {tag} is already on {other}"));
                } else {
                    tx.execute("INSERT INTO barcodes(code, variant_id, created_at) VALUES (?1, ?2, ?3)", (tag, vid, now_string()))?;
                    if let Some(brand) = brand_barcode(tag)
                        && barcode_owner(tx, brand)?.is_none()
                    {
                        tx.execute("INSERT INTO barcodes(code, variant_id, created_at) VALUES (?1, ?2, ?3)", (brand, vid, now_string()))?;
                    }
                    audit(tx, Some(owner.id), "barcode.attach", "variant", Some(*vid), tag)?;
                    result.kept += 1;
                    // A tag never shows less than the bill: a price above the old tag's
                    // (from the old records) gets a new tag; the old code still scans.
                    if let Some(old) = old_tag_price(tx, tag)?
                        && v.price > old
                    {
                        needs = Some(format!("Its old tag {tag} shows {}; the price now is {}", old.format_inr(), v.price.format_inr()));
                    }
                }
                if line.qty.is_positive() {
                    let value = opening_stock_in(tx, owner, *vid, line.qty, line.unit_cost)?;
                    result.pieces = result.pieces + line.qty;
                    result.value = result.value + value;
                    if let Some(reason) = needs {
                        queue(tx, owner, *vid, line.qty, &reason)?;
                        result.retag.push(Retag { variant_id: *vid, name: label, qty: line.qty, reason });
                    }
                }
            }
            audit(tx, Some(owner.id), "stock.shelf", "product", Some(pid), &format!("{} pieces, {} old tags kept, {} sizes to retag", result.pieces, result.kept, result.retag.len()))?;
            Ok(result)
        })
    }

    /// Pieces waiting for a new tag, oldest first. One query for all of them (2026-11-28: one
    /// look-up per tag was slow when the whole shop waits for tags at the switch-over).
    pub fn tags_to_print(&self) -> StoreResult<Vec<TagToPrint>> {
        let mut st = self.conn().prepare(
            "SELECT t.id, t.variant_id, t.qty, t.reason, t.created_at, p.name, v.size, v.color
             FROM tags_to_print t JOIN variants v ON v.id = t.variant_id JOIN products p ON p.id = v.product_id
             WHERE t.printed_at IS NULL ORDER BY t.id",
        )?;
        let rows = st.query_map([], |r| {
            let at: String = r.get(4)?;
            Ok(TagToPrint {
                id: r.get(0)?,
                variant_id: r.get(1)?,
                name: variant_name(&r.get::<_, String>(5)?, &r.get::<_, String>(6)?, &r.get::<_, String>(7)?),
                qty: Qty(r.get(2)?),
                reason: r.get(3)?,
                added: at.get(..10).unwrap_or("").to_string(),
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// How many tags wait to print: one per piece, and one for a length of fabric. For the
    /// notes on Home, Stock and Add product, without reading each waiting tag.
    pub fn tags_waiting_pieces(&self) -> StoreResult<i64> {
        Ok(self.conn().query_row("SELECT COALESCE(SUM(MAX((qty + 999) / 1000, 1)), 0) FROM tags_to_print WHERE printed_at IS NULL", [], |r| r.get(0))?)
    }

    /// Takes every waiting tag off the list without printing (the user, 2026-11-26: the
    /// message stayed with no way to clear it). Returns how many pieces came off. A tag can
    /// still be printed later from the item.
    pub fn clear_waiting_tags(&mut self, user: &User) -> StoreResult<i64> {
        self.tx(|tx| {
            let pieces: i64 = tx.query_row("SELECT COALESCE(SUM(qty), 0) / 1000 FROM tags_to_print WHERE printed_at IS NULL", [], |r| r.get(0))?;
            let n = tx.execute("UPDATE tags_to_print SET printed_at = ?1 WHERE printed_at IS NULL", [now_string()])?;
            if n > 0 {
                audit(tx, Some(user.id), "tags.cleared", "tags_to_print", None, &format!("{pieces} pieces not printed"))?;
            }
            Ok(pieces)
        })
    }

    /// Marks waiting tags as printed, so they leave the list.
    pub fn mark_tags_printed(&mut self, user: &User, ids: &[i64]) -> StoreResult<()> {
        if ids.is_empty() {
            return Ok(());
        }
        self.tx(|tx| {
            let at = now_string();
            for id in ids {
                tx.execute("UPDATE tags_to_print SET printed_at = ?1 WHERE id = ?2 AND printed_at IS NULL", params![at, id])?;
            }
            audit(tx, Some(user.id), "tags.printed", "tags_to_print", None, &format!("{} lines", ids.len()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_brand_barcode_is_found_inside_an_old_tag() {
        assert_eq!(brand_barcode("A8901326067277"), Some("8901326067277"));
        assert_eq!(brand_barcode("A7439S150MTR74"), None);
        assert_eq!(brand_barcode("8901326067277"), None);
        assert_eq!(brand_barcode("A890132606727"), None);
    }
}
