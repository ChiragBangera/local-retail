//! Vendor bills: draft → owner posts → stock IN, payable, input GST, journal (PRD §9).

use retail_domain::accounting::{Journal, PaymentMode, acct};
use retail_domain::gst::{SupplyKind, purchase_rate_bps};
use retail_domain::purchase::{BillDiscount, PurchaseLineInput, compute_purchase, piece_cost};
use retail_domain::tags::{MAX_CODE, tidy_scan};
use retail_domain::{Paise, Qty};
use rusqlite::{OptionalExtension, params};
use time::Date;

use crate::bill_files::NewBillFile;
use crate::clock::{fmt_date, now_string, parse_date, today};
use crate::posting::{MovementRef, audit, post_journal, stock_in};
use crate::setup::{User, load_company, load_rules, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

#[derive(Debug, Clone, Default)]
pub struct PurchaseLineDraft {
    pub variant_id: i64,
    pub qty: Qty,
    pub rate: Paise,
    pub discount_bps: i64,
    pub gst_rate_bps: i64,
    /// The selling price (GST included) the item takes when the bill is added to stock;
    /// zero keeps the price it has (PRD §9.3a).
    pub sell_price: Paise,
    /// The vendor's own code or name for the item, as printed on their bill; remembered for
    /// the vendor when the bill is added to stock, so their next bill finds it by it.
    pub vendor_code: String,
    /// The pieces already carry the brand's barcode, so no shop tag is lined up for them
    /// when the bill goes into stock (B4). Off at first: every piece gets a tag.
    pub no_tags: bool,
    /// Neither our tag nor theirs chosen yet: the draft keeps it, and it cannot go into stock
    /// until it is chosen (the owner, 2026-11-29: chosen on purpose, never by default).
    pub undecided: bool,
    /// The brand's barcode on each piece, by slot (PRD §7.3a): one slot per piece, "" for a
    /// slot not scanned. A code may repeat (two pieces of one colour); each is kept on the
    /// size when the bill goes into stock.
    pub barcodes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PurchaseDraft {
    pub vendor_id: i64,
    pub supplier_bill_no: String,
    pub bill_date: Date,
    pub received_date: Date,
    /// The discount on the whole bill, if their bill has one (before GST).
    pub bill_discount: BillDiscount,
    pub round_off: Paise,
    pub notes: String,
    pub lines: Vec<PurchaseLineDraft>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseBillSummary {
    pub id: i64,
    pub vendor_name: String,
    pub supplier_bill_no: String,
    pub bill_date: String,
    pub status: String,
    pub total: Paise,
    pub line_count: i64,
    /// Photos and PDFs of the vendor's bill kept with it.
    pub files: i64,
}

/// One item on a vendor bill as entered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseViewLine {
    /// The size and colour bought, for printing its tags again.
    pub variant_id: i64,
    pub product_name: String,
    pub size: String,
    pub color: String,
    pub sku: String,
    pub qty: Qty,
    pub rate: Paise,
    pub discount_bps: i64,
    pub gst_rate_bps: i64,
    pub total: Paise,
    /// What one piece cost the shop: after its discounts, the bill's too, and with the GST
    /// when the shop cannot claim it back.
    pub our_cost: Paise,
}

/// A vendor bill as it was entered, to look at again (PRD §9.3): with its photos and PDFs,
/// for the owner and the accountant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseBillView {
    pub id: i64,
    pub vendor_id: i64,
    pub vendor_name: String,
    pub supplier_bill_no: String,
    pub bill_date: String,
    pub received_date: String,
    pub status: String,
    /// The discount on the whole bill as their bill has it ("2%" or "₹500"), empty for none,
    /// and what it came to (already off `taxable`).
    pub bill_discount_typed: String,
    pub bill_discount: Paise,
    pub taxable: Paise,
    pub gst: Paise,
    pub round_off: Paise,
    pub total: Paise,
    pub notes: String,
    /// When it was added to stock, and by whom; empty for a draft.
    pub posted_at: String,
    pub posted_by: String,
    pub lines: Vec<PurchaseViewLine>,
}

/// A vendor's code as kept: its words with single spaces.
fn tidy_code(code: &str) -> String {
    code.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A vendor's code as matched: lower case, with no spaces or dashes, so "MA-8820",
/// "ma 8820", and "MA8820" are one code.
fn code_key(code: &str) -> String {
    code.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// A new selling price on a vendor bill line must be above zero and not above the item's
/// MRP.
/// The scanned barcodes of a line, as kept: spaces trimmed, by slot, empty slots left out.
fn piece_codes(l: &PurchaseLineDraft) -> Vec<(usize, String)> {
    l.barcodes.iter().enumerate().map(|(i, c)| (i, tidy_scan(c))).filter(|(_, c)| !c.is_empty()).collect()
}

/// A bill's scanned barcodes must each belong to the line's size: not to another item, and
/// not to two lines of the bill with different items; and a line has no more than one slot
/// per piece (PRD §7.3a).
fn check_piece_codes(conn: &rusqlite::Connection, lines: &[PurchaseLineDraft]) -> StoreResult<()> {
    let mut seen: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for (i, l) in lines.iter().enumerate() {
        let codes = piece_codes(l);
        if codes.is_empty() {
            continue;
        }
        let n = i + 1;
        // One slot a piece; goods by the metre have no pieces to count, so they take one.
        let pieces = if l.qty.is_whole() { (l.qty.0 / 1000).max(1) } else { 1 };
        if codes.last().is_some_and(|(slot, _)| *slot as i64 >= pieces) {
            return invalid(format!("Line {n}: there are more barcodes than pieces"));
        }
        for (_, code) in &codes {
            if code.len() > MAX_CODE {
                return invalid(format!("Line {n}: that code is too long to keep"));
            }
            if let Some(other) = crate::catalog::barcode_owner(conn, code)?
                && other != l.variant_id
            {
                let name = crate::catalog::load_variant(conn, other)?.display_name();
                return invalid(format!("Line {n}: barcode {code} is already on {name}"));
            }
            if let Some(&other) = seen.get(code)
                && other != l.variant_id
            {
                return invalid(format!("Line {n}: barcode {code} is also scanned on another item of this bill"));
            }
            seen.insert(code.clone(), l.variant_id);
        }
    }
    Ok(())
}

fn check_sell_price(conn: &rusqlite::Connection, line: usize, l: &PurchaseLineDraft) -> StoreResult<()> {
    if l.sell_price.is_zero() {
        return Ok(());
    }
    if l.sell_price.is_negative() {
        return invalid(format!("Line {line}: the selling price must be above zero"));
    }
    // The MRP moves with a new price (`mrp_after`), so a price above it is not refused.
    let found: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM variants WHERE id = ?1)", [l.variant_id], |r| r.get(0))?;
    if found { Ok(()) } else { Err(StoreError::NotFound("Item".into())) }
}

/// A new selling price on a vendor bill while older pieces of the size are still in the shop
/// (the user, 2026-12-06: "old ones sell at the old price, new ones at the new price"): the
/// line's pieces go on a row of their own, with the new price, the MRP that goes with it,
/// and a new code of the shop's, so the older pieces keep their price, tags, and code and
/// sell until they are gone. A row of the size already at that price and MRP takes them
/// instead. Without older pieces the price simply changes on the same row (when the bill's
/// lines are applied). Before the stock goes in, in the posting's transaction.
fn split_new_prices(tx: &rusqlite::Transaction, owner: &User, bill_id: i64, bill_no: &str) -> StoreResult<()> {
    let lines: Vec<(i64, i64, i64)> = {
        let mut st = tx.prepare("SELECT line_no, variant_id, sell_price FROM purchase_lines WHERE bill_id = ?1 AND sell_price > 0 ORDER BY line_no")?;
        st.query_map([bill_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?
    };
    for (line_no, vid, sell) in lines {
        let (price, mrp, have, newer, product_id, size, color, rate, sku): (i64, i64, i64, Option<i64>, i64, String, String, Option<i64>, String) = tx.query_row(
            "SELECT v.price, v.mrp, COALESCE(s.qty, 0), v.newer_id, v.product_id, v.size, v.color, v.rate_override_bps, v.sku
             FROM variants v LEFT JOIN stock_balances s ON s.variant_id = v.id WHERE v.id = ?1",
            [vid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
        )?;
        if sell == price || have <= 0 {
            continue;
        }
        let new_mrp = retail_domain::pricing::mrp_after(Paise(price), Paise(mrp), Paise(sell)).0;
        let current = newer.unwrap_or(vid);
        let same: Option<i64> = tx
            .query_row(
                "SELECT id FROM variants WHERE (id = ?1 OR newer_id = ?1) AND id != ?2 AND price = ?3 AND mrp = ?4 AND active = 1 ORDER BY newer_id IS NOT NULL, id DESC LIMIT 1",
                params![current, vid, sell, new_mrp],
                |r| r.get(0),
            )
            .optional()?;
        let target = match same {
            Some(t) => t,
            None => {
                // The item code with -P2, -P3… for each new price ("KUR-MUS-L-P2").
                let base = match sku.rsplit_once("-P") {
                    Some((b, n)) if !b.is_empty() && !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => b.to_string(),
                    _ => sku.clone(),
                };
                let mut n = 2;
                let mut new_sku = format!("{base}-P{n}");
                while tx.query_row("SELECT EXISTS(SELECT 1 FROM variants WHERE sku = ?1)", [&new_sku], |r| r.get::<_, bool>(0))? {
                    n += 1;
                    new_sku = format!("{base}-P{n}");
                }
                tx.execute(
                    "INSERT INTO variants(product_id, size, color, sku, mrp, price, rate_override_bps, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![product_id, size, color, new_sku, new_mrp, sell, rate, now_string()],
                )?;
                let id = tx.last_insert_rowid();
                let code = crate::catalog::new_shop_code(tx)?;
                tx.execute("INSERT INTO barcodes(code, variant_id, created_at) VALUES (?1, ?2, ?3)", (&code, id, now_string()))?;
                tx.execute("INSERT INTO stock_balances(variant_id) VALUES (?1)", [id])?;
                // The new row is the size's current one; every older row points at it.
                tx.execute("UPDATE variants SET newer_id = ?1 WHERE id = ?2 OR newer_id = ?2", [id, current])?;
                audit(
                    tx,
                    Some(owner.id),
                    "variant.new_price",
                    "variant",
                    Some(id),
                    &format!("{} → {} from vendor bill {bill_no}; the {} older pieces stay at {}", Paise(price).to_plain(), Paise(sell).to_plain(), Qty(have), Paise(price).to_plain()),
                )?;
                id
            }
        };
        tx.execute("UPDATE purchase_lines SET variant_id = ?1 WHERE bill_id = ?2 AND line_no = ?3", params![target, bill_id, line_no])?;
    }
    Ok(())
}

/// When a vendor bill goes into stock: each new selling price is set on its item, each
/// vendor code is remembered for that vendor and item, and one tag for each piece received is
/// lined up to print (B4), except for pieces that carry the brand's barcode; all in the same
/// transaction. Tags come after the new price, so they show it.
fn apply_line_extras(tx: &rusqlite::Transaction, owner: &User, bill_id: i64, vendor_id: i64, bill_no: &str) -> StoreResult<()> {
    let lines: Vec<(i64, i64, String, i64, bool)> = {
        let mut st = tx.prepare("SELECT variant_id, sell_price, vendor_code, qty, no_tags FROM purchase_lines WHERE bill_id = ?1 ORDER BY line_no")?;
        st.query_map([bill_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<Result<_, _>>()?
    };
    let vendor: String = tx.query_row("SELECT name FROM vendors WHERE id = ?1", [vendor_id], |r| r.get(0))?;
    // Each piece's brand barcode is kept on its size (PRD §7.3a); one already on another
    // item (kept there since the draft was saved) stops the bill.
    let codes: Vec<(i64, String)> = {
        let mut st = tx.prepare(
            "SELECT DISTINCT l.variant_id, c.code FROM purchase_line_barcodes c JOIN purchase_lines l ON l.bill_id = c.bill_id AND l.line_no = c.line_no
             WHERE c.bill_id = ?1 ORDER BY c.line_no, c.slot",
        )?;
        st.query_map([bill_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    for (variant_id, code) in codes {
        match crate::catalog::barcode_owner(tx, &code)? {
            Some(v) if v == variant_id => {}
            Some(other) => {
                let theirs = crate::catalog::load_variant(tx, other)?;
                let ours = crate::catalog::load_variant(tx, variant_id)?;
                if (theirs.product_id, &theirs.size, &theirs.color) == (ours.product_id, &ours.size, &ours.color) {
                    return invalid(format!(
                        "Barcode {code} is the same on the older pieces at {}, so the counter could not tell them apart from the new ones at {}. Choose Our tag for these pieces",
                        theirs.price.format_inr_short(),
                        ours.price.format_inr_short()
                    ));
                }
                return invalid(format!("Barcode {code} is already on {}. Take it off this bill first", theirs.display_name()));
            }
            None => {
                tx.execute("INSERT INTO barcodes(code, variant_id, created_at) VALUES (?1, ?2, ?3)", (&code, variant_id, now_string()))?;
                audit(tx, Some(owner.id), "barcode.attach", "variant", Some(variant_id), &format!("{code} from vendor bill {bill_no}"))?;
            }
        }
    }
    for (variant_id, price, code, qty, no_tags) in lines {
        if !no_tags && qty > 0 {
            let bill = if bill_no.trim().is_empty() { String::new() } else { format!(" {}", bill_no.trim()) };
            crate::shelf::queue_tags(tx, owner, variant_id, Qty(qty), &format!("New from {vendor}'s bill{bill}"))?;
        }
        if price > 0 {
            // No older pieces in the shop (they went on a row of their own otherwise): the
            // size's price changes, and its MRP with it (`mrp_after`).
            let (old, mrp): (i64, i64) = tx.query_row("SELECT price, mrp FROM variants WHERE id = ?1", [variant_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            if old != price {
                let new_mrp = retail_domain::pricing::mrp_after(Paise(old), Paise(mrp), Paise(price));
                tx.execute("UPDATE variants SET price = ?1, mrp = ?2, price_since = ?4 WHERE id = ?3", (price, new_mrp.0, variant_id, now_string()))?;
                audit(
                    tx,
                    Some(owner.id),
                    "variant.price",
                    "variant",
                    Some(variant_id),
                    &format!("price {} → {}, MRP {} → {} from vendor bill {bill_no}", Paise(old).to_plain(), Paise(price).to_plain(), Paise(mrp).to_plain(), new_mrp.to_plain()),
                )?;
            }
        }
        let key = code_key(&code);
        if !key.is_empty() {
            tx.execute(
                "INSERT INTO vendor_item_codes(vendor_id, variant_id, code, key, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(vendor_id, variant_id) DO UPDATE SET code = excluded.code, key = excluded.key, updated_at = excluded.updated_at",
                params![vendor_id, variant_id, code, key, now_string()],
            )?;
        }
    }
    Ok(())
}

/// How a vendor bill line's selling price stands against what it costs (PRD §9.3a).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineMargin {
    /// What one piece costs the shop: the price less the line discount, plus the GST the shop
    /// cannot claim back.
    pub cost: Paise,
    /// The selling price, GST included: the new one typed, or the item's own.
    pub price: Paise,
    /// Gross margin on the price before GST, in basis points; `None` without a price.
    pub margin_bps: Option<i64>,
    /// The lowest price that keeps the shop's minimum margin (the safe price, GST included).
    pub safe_price: Paise,
    /// Whether the price is below the safe price.
    pub below_safe: bool,
}

impl Store {
    /// What one piece bought at `price` before GST costs the shop, for the item's HSN code.
    pub fn our_cost(&self, hsn: &str, price: Paise) -> StoreResult<Paise> {
        our_cost_in(self.conn(), hsn, price)
    }

    /// The margin of a vendor bill line: one piece at `rate` less `discount_bps`, sold at
    /// `sell_price` (or the item's price when zero), against the shop's safe price.
    pub fn bill_line_margin(&self, variant_id: i64, rate: Paise, discount_bps: i64, gst_bps: i64, sell_price: Paise) -> StoreResult<LineMargin> {
        let item = crate::catalog::load_variant(self.conn(), variant_id)?;
        // Without input credit the vendor's GST is part of what one piece costs.
        let cost = piece_cost(rate, discount_bps, gst_bps, load_company(self.conn())?.scheme.charges_gst());
        let price = if sell_price.0 > 0 { sell_price } else { item.price };
        let (min_margin, allowance) = crate::campaigns::pricing_settings(self.conn())?;
        let gst = crate::campaigns::gst_rate_at(self.conn(), variant_id, price)?;
        let safe_price = retail_domain::pricing::floor_incl(cost, allowance, min_margin, gst);
        let before_gst = Paise(retail_domain::money::div_round(price.0 as i128 * 10_000, (10_000 + gst) as i128));
        let margin_bps = (before_gst.0 > 0).then(|| retail_domain::money::div_round((before_gst - cost).0 as i128 * 10_000, before_gst.0 as i128));
        Ok(LineMargin { cost, price, margin_bps, safe_price, below_safe: price.0 > 0 && price < safe_price })
    }

    /// The sizes and colours a vendor's own code finds: those it was remembered for on their
    /// earlier bills, whatever its capitals, spaces, or dashes.
    pub fn find_by_vendor_code(&self, vendor_id: i64, code: &str) -> StoreResult<Vec<crate::catalog::VariantInfo>> {
        let key = code_key(code);
        if key.is_empty() {
            return Ok(vec![]);
        }
        let ids: Vec<i64> = {
            let mut st = self.conn().prepare(&format!(
                "SELECT c.variant_id FROM vendor_item_codes c JOIN variants v ON v.id = c.variant_id WHERE c.vendor_id = ?1 AND c.key = ?2 AND v.active = 1 AND {} ORDER BY v.newer_id IS NOT NULL, v.id",
                crate::catalog::SHOWN
            ))?;
            st.query_map(params![vendor_id, key], |r| r.get(0))?.collect::<Result<_, _>>()?
        };
        ids.into_iter().map(|id| crate::catalog::load_variant(self.conn(), id)).collect()
    }

    /// The code a vendor used for an item on their last bill that carried one; empty if none.
    pub fn vendor_code(&self, vendor_id: i64, variant_id: i64) -> StoreResult<String> {
        Ok(self.conn().query_row("SELECT code FROM vendor_item_codes WHERE vendor_id = ?1 AND variant_id = ?2", [vendor_id, variant_id], |r| r.get(0)).optional()?.unwrap_or_default())
    }
}

impl Store {
    /// Saves a new draft (or replaces an existing draft). Drafts never touch stock or money.
    pub fn save_purchase_draft(&mut self, user: &User, id: Option<i64>, d: &PurchaseDraft) -> StoreResult<i64> {
        self.save_purchase_draft_with_files(user, id, d, &[], &[])
    }

    /// Saves a draft with the photos and PDFs added to it and removed from it on the screen,
    /// all in one transaction: if a file cannot be kept, nothing is saved.
    pub fn save_purchase_draft_with_files(&mut self, user: &User, id: Option<i64>, d: &PurchaseDraft, add: &[NewBillFile], remove: &[i64]) -> StoreResult<i64> {
        let vendor_state: String = self
            .conn()
            .query_row("SELECT state_code FROM vendors WHERE id = ?1", [d.vendor_id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| StoreError::NotFound("Vendor".into()))?;
        let company = load_company(self.conn())?;
        let supply = SupplyKind::between(&company.state_code, Some(&vendor_state));
        if d.lines.is_empty() {
            return invalid("Add at least one item to the vendor bill");
        }
        let inputs: Vec<PurchaseLineInput> = d
            .lines
            .iter()
            .map(|l| PurchaseLineInput { qty: l.qty, rate: l.rate, discount_bps: l.discount_bps, gst_rate_bps: l.gst_rate_bps })
            .collect();
        let (results, totals) = compute_purchase(&inputs, supply, d.bill_discount, d.round_off)?;
        let (off_bps, off_amount) = match d.bill_discount {
            BillDiscount::None => (0, 0),
            BillDiscount::Percent(bps) => (bps, 0),
            BillDiscount::Amount(a) => (0, a.0),
        };
        if d.round_off.abs() > Paise::from_rupees(5) {
            return invalid("Round-off on a vendor bill is normally under ₹1. Check the bill total");
        }
        for (i, l) in d.lines.iter().enumerate() {
            check_sell_price(self.conn(), i + 1, l)?;
        }
        check_piece_codes(self.conn(), &d.lines)?;
        self.tx(|tx| {
            let bill_id = match id {
                Some(bid) => {
                    let status: String = tx
                        .query_row("SELECT status FROM purchase_bills WHERE id = ?1", [bid], |r| r.get(0))
                        .optional()?
                        .ok_or_else(|| StoreError::NotFound("Vendor bill".into()))?;
                    if status != "draft" {
                        return invalid("This vendor bill is already posted and cannot be edited. Use a purchase return instead");
                    }
                    tx.execute(
                        "UPDATE purchase_bills SET vendor_id=?1, supplier_bill_no=?2, bill_date=?3, received_date=?4, supply=?5,
                         taxable=?6, cgst=?7, sgst=?8, igst=?9, round_off=?10, total=?11, notes=?12,
                         bill_discount_bps=?14, bill_discount_amount=?15, bill_discount=?16 WHERE id=?13",
                        params![d.vendor_id, d.supplier_bill_no.trim(), fmt_date(d.bill_date), fmt_date(d.received_date), supply_str(supply),
                                totals.taxable.0, totals.cgst.0, totals.sgst.0, totals.igst.0, totals.round_off.0, totals.total.0, d.notes.trim(), bid,
                                off_bps, off_amount, totals.bill_discount.0],
                    )?;
                    tx.execute("DELETE FROM purchase_lines WHERE bill_id = ?1", [bid])?;
                    tx.execute("DELETE FROM purchase_line_barcodes WHERE bill_id = ?1", [bid])?;
                    bid
                }
                None => {
                    tx.execute(
                        "INSERT INTO purchase_bills(vendor_id, supplier_bill_no, bill_date, received_date, status, supply, taxable, cgst, sgst, igst, round_off, total, notes, created_at,
                                                    bill_discount_bps, bill_discount_amount, bill_discount)
                         VALUES (?1, ?2, ?3, ?4, 'draft', ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                        params![d.vendor_id, d.supplier_bill_no.trim(), fmt_date(d.bill_date), fmt_date(d.received_date), supply_str(supply),
                                totals.taxable.0, totals.cgst.0, totals.sgst.0, totals.igst.0, totals.round_off.0, totals.total.0, d.notes.trim(), now_string(),
                                off_bps, off_amount, totals.bill_discount.0],
                    )?;
                    tx.last_insert_rowid()
                }
            };
            for (i, (l, r)) in d.lines.iter().zip(results.iter()).enumerate() {
                tx.execute(
                    "INSERT INTO purchase_lines(bill_id, line_no, variant_id, qty, rate, discount_bps, gst_rate_bps, taxable, tax, total, sell_price, vendor_code, no_tags, undecided)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
                    params![bill_id, i as i64 + 1, l.variant_id, l.qty.0, l.rate.0, l.discount_bps, l.gst_rate_bps, r.taxable.0, r.tax.total().0, r.total.0, l.sell_price.0.max(0), tidy_code(&l.vendor_code), l.no_tags, l.undecided],
                )?;
                for (slot, code) in piece_codes(l) {
                    tx.execute("INSERT INTO purchase_line_barcodes(bill_id, line_no, slot, code) VALUES (?1, ?2, ?3, ?4)", params![bill_id, i as i64 + 1, slot as i64, code])?;
                }
            }
            audit(tx, Some(user.id), "purchase.draft", "purchase_bill", Some(bill_id), &d.supplier_bill_no)?;
            for file_id in remove {
                crate::bill_files::remove_in(tx, user, bill_id, *file_id)?;
            }
            for file in add {
                crate::bill_files::attach_in(tx, user, bill_id, file)?;
            }
            Ok(bill_id)
        })
    }

    pub fn purchase_draft(&self, id: i64) -> StoreResult<PurchaseDraft> {
        let (vendor_id, no, bill_date, received, round_off, notes, off_bps, off_amount): (i64, String, String, String, i64, String, i64, i64) = self
            .conn()
            .query_row(
                "SELECT vendor_id, supplier_bill_no, bill_date, received_date, round_off, notes, bill_discount_bps, bill_discount_amount FROM purchase_bills WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound("Vendor bill".into()))?;
        let mut st = self.conn().prepare("SELECT variant_id, qty, rate, discount_bps, gst_rate_bps, sell_price, vendor_code, no_tags, undecided FROM purchase_lines WHERE bill_id = ?1 ORDER BY line_no")?;
        let lines = st
            .query_map([id], |r| {
                Ok(PurchaseLineDraft {
                    variant_id: r.get(0)?,
                    qty: Qty(r.get(1)?),
                    rate: Paise(r.get(2)?),
                    discount_bps: r.get(3)?,
                    gst_rate_bps: r.get(4)?,
                    sell_price: Paise(r.get(5)?),
                    vendor_code: r.get(6)?,
                    no_tags: r.get(7)?,
                    undecided: r.get(8)?,
                    barcodes: Vec::new(),
                })
            })?
            .collect::<Result<Vec<PurchaseLineDraft>, _>>()?;
        let mut lines = lines;
        let mut st = self.conn().prepare("SELECT line_no, slot, code FROM purchase_line_barcodes WHERE bill_id = ?1 ORDER BY line_no, slot")?;
        let codes: Vec<(i64, i64, String)> = st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
        for (line_no, slot, code) in codes {
            if let Some(l) = lines.get_mut((line_no - 1) as usize) {
                let slot = slot as usize;
                if l.barcodes.len() <= slot {
                    l.barcodes.resize(slot + 1, String::new());
                }
                l.barcodes[slot] = code;
            }
        }
        Ok(PurchaseDraft {
            vendor_id,
            supplier_bill_no: no,
            bill_date: parse_date(&bill_date)?,
            received_date: parse_date(&received)?,
            bill_discount: if off_bps > 0 {
                BillDiscount::Percent(off_bps)
            } else if off_amount > 0 {
                BillDiscount::Amount(Paise(off_amount))
            } else {
                BillDiscount::None
            },
            round_off: Paise(round_off),
            notes,
            lines,
        })
    }

    pub fn delete_purchase_draft(&mut self, user: &User, id: i64) -> StoreResult<()> {
        self.tx(|tx| {
            // Its photos and PDFs go with it.
            let files: i64 = tx.query_row("SELECT COUNT(*) FROM purchase_bill_files WHERE bill_id = ?1", [id], |r| r.get(0))?;
            let n = tx.execute("DELETE FROM purchase_bills WHERE id = ?1 AND status = 'draft'", [id])?;
            if n == 0 {
                return invalid("Only a draft vendor bill can be deleted");
            }
            audit(tx, Some(user.id), "purchase.delete_draft", "purchase_bill", Some(id), &if files > 0 { format!("with {files} photos or PDFs") } else { String::new() })
        })
    }

    /// Owner posts a draft: stock IN at cost, input GST, payable (and optional payment now),
    /// balanced journal, audit — all in one transaction (PRD §9.2 step 8).
    pub fn post_purchase(&mut self, owner: &User, bill_id: i64, paid_now: &[(PaymentMode, Paise)]) -> StoreResult<()> {
        require_owner(owner)?;
        self.tx(|tx| {
            let (vendor_id, status, supply, taxable, cgst, sgst, igst, round_off, total, bill_no, bill_date): (i64, String, String, i64, i64, i64, i64, i64, i64, String, String) = tx
                .query_row(
                    "SELECT vendor_id, status, supply, taxable, cgst, sgst, igst, round_off, total, supplier_bill_no, bill_date FROM purchase_bills WHERE id = ?1",
                    [bill_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?)),
                )
                .optional()?
                .ok_or_else(|| StoreError::NotFound("Vendor bill".into()))?;
            if status != "draft" {
                return invalid("This vendor bill is already posted");
            }
            let unchosen: Option<i64> = tx.query_row("SELECT MIN(line_no) FROM purchase_lines WHERE bill_id = ?1 AND undecided = 1", [bill_id], |r| r.get(0))?;
            if let Some(n) = unchosen {
                return invalid(format!("Line {n}: choose how its pieces are tagged, our tag or their code, before adding to stock"));
            }
            // The vendor's bill number is needed to match their bill, their dues and GST (the
            // user, 2026-11-26: it was forgotten on a bill).
            if bill_no.trim().is_empty() {
                return invalid("Enter the vendor's bill number, as printed on their bill, before adding it to stock");
            }
            if parse_date(&bill_date)? > today() {
                return invalid("The bill's date is after today. Check the date on the vendor's bill");
            }
            let paid: Paise = paid_now.iter().map(|(_, a)| *a).sum();
            if paid_now.iter().any(|(_, a)| a.is_negative()) || paid > Paise(total) {
                return invalid("Payment cannot be more than the bill total");
            }
            let day = parse_date(&bill_date)?;
            // Under Composition or not registered, GST paid to the vendor cannot be claimed back:
            // it is part of what the goods cost (GST Composition module).
            let credit = load_company(tx)?.scheme.charges_gst();
            split_new_prices(tx, owner, bill_id, &bill_no)?;
            let lines: Vec<(i64, i64, i64, i64)> = {
                let mut st = tx.prepare("SELECT variant_id, qty, taxable, tax FROM purchase_lines WHERE bill_id = ?1 ORDER BY line_no")?;
                st.query_map([bill_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?
            };
            let mref = MovementRef { kind: "purchase", doc_type: "purchase_bill", doc_id: bill_id, user_id: Some(owner.id), reason: "" };
            let mut residual = Paise::ZERO;
            for (variant_id, qty, line_taxable, line_tax) in &lines {
                let cost = if credit { *line_taxable } else { line_taxable + line_tax };
                residual += stock_in(tx, *variant_id, Qty(*qty), Paise(cost), &mref)?;
            }
            let memo = format!("Vendor bill {bill_no}");
            let mut j = Journal::new();
            if credit {
                j.debit(acct::INVENTORY, Paise(taxable), &memo);
                j.debit(acct::INPUT_CGST, Paise(cgst), &memo);
                j.debit(acct::INPUT_SGST, Paise(sgst), &memo);
                j.debit(acct::INPUT_IGST, Paise(igst), &memo);
            } else {
                // The lines' GST, as costed above (the bill's own GST figures add up to it).
                let line_tax: i64 = lines.iter().map(|l| l.3).sum();
                j.debit(acct::INVENTORY, Paise(taxable + line_tax), &memo);
                j.debit(acct::STOCK_ADJUSTMENT, Paise(cgst + sgst + igst - line_tax), &memo);
            }
            // Supplier round-off: treat as part of the payable, booked to round-off.
            j.debit(acct::ROUND_OFF, Paise(round_off), &memo);
            j.credit(acct::PAYABLES, Paise(total), &memo);
            if !residual.is_zero() {
                // Deficit cleared at a different cost: the leftover value leaves inventory.
                j.debit(acct::STOCK_ADJUSTMENT, residual, "Cost settlement for oversold stock");
                j.credit(acct::INVENTORY, residual, "Cost settlement for oversold stock");
            }
            for (mode, amount) in paid_now.iter().filter(|(_, a)| a.0 > 0) {
                let (account, upi) = crate::bank::money_account(tx, *mode, None, false)?;
                j.debit(acct::PAYABLES, *amount, &memo);
                j.credit(&account, *amount, &memo);
                crate::bank::record_payment(
                    tx,
                    &crate::bank::Pay {
                        incoming: false,
                        party_type: "vendor",
                        party_id: Some(vendor_id),
                        mode: *mode,
                        account: &account,
                        upi_id: upi,
                        amount: *amount,
                        date: day,
                        doc_type: "purchase_bill",
                        doc_id: bill_id,
                        note: &memo,
                        user_id: owner.id,
                        utr: "",
                    },
                )?;
            }
            let _ = supply;
            post_journal(tx, day, "purchase_bill", bill_id, &memo, Some(owner.id), &j)?;
            apply_line_extras(tx, owner, bill_id, vendor_id, &bill_no)?;
            tx.execute(
                "UPDATE purchase_bills SET status = 'posted', posted_at = ?1, posted_by = ?2 WHERE id = ?3",
                params![now_string(), owner.id, bill_id],
            )?;
            audit(tx, Some(owner.id), "purchase.post", "purchase_bill", Some(bill_id), &format!("total={}", Paise(total).to_plain()))
        })
    }

    /// The vendor bills, drafts first, then newest first. All of them (2026-11-28: the list
    /// stopped at the latest 300 and older bills could not be found on Stock; it now makes
    /// only the rows on screen).
    pub fn purchase_bills(&self, status: Option<&str>) -> StoreResult<Vec<PurchaseBillSummary>> {
        let mut st = self.conn().prepare(
            "SELECT b.id, v.name, b.supplier_bill_no, b.bill_date, b.status, b.total, (SELECT COUNT(*) FROM purchase_lines l WHERE l.bill_id = b.id),
                    (SELECT COUNT(*) FROM purchase_bill_files f WHERE f.bill_id = b.id)
             FROM purchase_bills b JOIN vendors v ON v.id = b.vendor_id
             WHERE (?1 IS NULL OR b.status = ?1) ORDER BY b.status = 'posted', b.bill_date DESC, b.id DESC",
        )?;
        let rows = st.query_map([status], |r| {
            Ok(PurchaseBillSummary {
                id: r.get(0)?,
                vendor_name: r.get(1)?,
                supplier_bill_no: r.get(2)?,
                bill_date: r.get(3)?,
                status: r.get(4)?,
                total: Paise(r.get(5)?),
                line_count: r.get(6)?,
                files: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// A vendor bill with its items as entered, draft or added to stock.
    pub fn purchase_bill_view(&self, id: i64) -> StoreResult<PurchaseBillView> {
        let mut view = self
            .conn()
            .query_row(
                "SELECT b.id, b.vendor_id, v.name, b.supplier_bill_no, b.bill_date, b.received_date, b.status, b.taxable, b.cgst + b.sgst + b.igst,
                        b.round_off, b.total, b.notes, COALESCE(b.posted_at, ''), COALESCE(u.name, ''), b.bill_discount_bps, b.bill_discount_amount, b.bill_discount
                 FROM purchase_bills b JOIN vendors v ON v.id = b.vendor_id LEFT JOIN users u ON u.id = b.posted_by WHERE b.id = ?1",
                [id],
                |r| {
                    Ok(PurchaseBillView {
                        id: r.get(0)?,
                        vendor_id: r.get(1)?,
                        vendor_name: r.get(2)?,
                        supplier_bill_no: r.get(3)?,
                        bill_date: r.get(4)?,
                        received_date: r.get(5)?,
                        status: r.get(6)?,
                        bill_discount_typed: match (r.get::<_, i64>(14)?, r.get::<_, i64>(15)?) {
                            (bps, _) if bps > 0 => format!("{}%", retail_domain::gst::pct(bps)),
                            (_, amount) if amount > 0 => Paise(amount).format_inr(),
                            _ => String::new(),
                        },
                        bill_discount: Paise(r.get(16)?),
                        taxable: Paise(r.get(7)?),
                        gst: Paise(r.get(8)?),
                        round_off: Paise(r.get(9)?),
                        total: Paise(r.get(10)?),
                        notes: r.get(11)?,
                        posted_at: r.get(12)?,
                        posted_by: r.get(13)?,
                        lines: vec![],
                    })
                },
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound("Vendor bill".into()))?;
        let claims = load_company(self.conn())?.scheme.charges_gst();
        let mut st = self.conn().prepare(
            "SELECT p.name, v.size, v.color, v.sku, l.qty, l.rate, l.discount_bps, l.gst_rate_bps, l.total, v.id, l.taxable, l.tax
             FROM purchase_lines l JOIN variants v ON v.id = l.variant_id JOIN products p ON p.id = v.product_id
             WHERE l.bill_id = ?1 ORDER BY l.line_no",
        )?;
        view.lines = st
            .query_map([id], |r| {
                Ok(PurchaseViewLine {
                    variant_id: r.get(9)?,
                    product_name: r.get(0)?,
                    size: r.get(1)?,
                    color: r.get(2)?,
                    sku: r.get(3)?,
                    qty: Qty(r.get(4)?),
                    rate: Paise(r.get(5)?),
                    discount_bps: r.get(6)?,
                    gst_rate_bps: r.get(7)?,
                    total: Paise(r.get(8)?),
                    // From the line's value before GST, which is after the bill's discount too.
                    our_cost: {
                        let (qty, taxable, tax): (i64, i64, i64) = (r.get(4)?, r.get(10)?, r.get(11)?);
                        let value = if claims { taxable } else { taxable + tax };
                        Paise(if qty > 0 { retail_domain::money::div_round(value as i128 * 1000, qty as i128) } else { 0 })
                    },
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(view)
    }

    /// Opening stock for a variant when starting with the app (PRD §10.3).
    pub fn post_opening_stock(&mut self, owner: &User, variant_id: i64, qty: Qty, unit_cost: Paise) -> StoreResult<()> {
        require_owner(owner)?;
        if !qty.is_positive() || unit_cost.is_negative() {
            return invalid("Enter a quantity above zero and a cost of zero or more");
        }
        self.tx(|tx| opening_stock_in(tx, owner, variant_id, qty, unit_cost).map(drop))
    }
}

/// What one piece bought at `price` before GST costs the shop: with the vendor's GST, at the
/// rate for the item's HSN code, when the shop cannot claim it back.
pub(crate) fn our_cost_in(conn: &rusqlite::Connection, hsn: &str, price: Paise) -> StoreResult<Paise> {
    let claims = load_company(conn)?.scheme.charges_gst();
    let gst = purchase_rate_bps(&load_rules(conn)?, hsn, today(), price);
    Ok(piece_cost(price, 0, gst, claims))
}

/// Opening stock for one variant inside a transaction: pieces already in the shop, at the cost
/// price before GST typed for one. They are booked at our cost (with the GST the shop cannot
/// claim back, as a vendor bill is) to Inventory against the Opening balance account. Returns
/// the value booked.
pub(crate) fn opening_stock_in(tx: &rusqlite::Connection, owner: &User, variant_id: i64, qty: Qty, price: Paise) -> StoreResult<Paise> {
    let hsn: String = tx.query_row("SELECT p.hsn FROM variants v JOIN products p ON p.id = v.product_id WHERE v.id = ?1", [variant_id], |r| r.get(0))?;
    let cost = our_cost_in(tx, &hsn, price)?;
    let value = qty.times(cost);
    tx.execute(
        "INSERT INTO audit_events(at, user_id, action, entity, entity_id, detail) VALUES (?1, ?2, 'stock.opening', 'variant', ?3, ?4)",
        params![now_string(), owner.id, variant_id, format!("qty={qty} price={} cost={}", price.to_plain(), cost.to_plain())],
    )?;
    let doc_id = tx.last_insert_rowid();
    let mref = MovementRef { kind: "opening", doc_type: "opening_stock", doc_id, user_id: Some(owner.id), reason: "Opening stock" };
    let residual = stock_in(tx, variant_id, qty, value, &mref)?;
    let mut j = Journal::new();
    j.debit(acct::INVENTORY, value - residual, "Opening stock");
    j.debit(acct::STOCK_ADJUSTMENT, residual, "Opening stock");
    j.credit(acct::OPENING_BALANCE, value, "Opening stock");
    post_journal(tx, today(), "opening_stock", doc_id, "Opening stock", Some(owner.id), &j)?;
    Ok(value)
}

#[derive(Debug, Clone)]
pub struct PurchaseReturnLine {
    pub variant_id: i64,
    pub qty: Qty,
    /// Rate per unit before GST that the vendor credits.
    pub rate: Paise,
    pub gst_rate_bps: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseReturnResult {
    pub id: i64,
    pub number: String,
    pub total: Paise,
}

impl Store {
    /// Last rate and GST the shop paid anyone for an item.
    pub fn last_purchase_rate(&self, variant_id: i64) -> StoreResult<Option<(Paise, i64)>> {
        self.last_purchase_rate_from(variant_id, None)
    }

    /// The cost price before GST, and the GST, on the newest vendor bill in stock with this
    /// item: `vendor`'s own newest when they have sold it to the shop, else anyone's. A new
    /// vendor bill line starts at it (PRD §9.3a), never at the stock's cost, which has the
    /// GST in it when the shop cannot claim it back.
    pub fn last_purchase_rate_from(&self, variant_id: i64, vendor_id: Option<i64>) -> StoreResult<Option<(Paise, i64)>> {
        Ok(self
            .conn()
            .query_row(
                "SELECT l.rate, l.gst_rate_bps FROM purchase_lines l JOIN purchase_bills b ON b.id = l.bill_id
                 WHERE l.variant_id = ?1 AND b.status = 'posted' AND l.qty > 0
                 ORDER BY b.vendor_id = ?2 DESC, b.bill_date DESC, b.id DESC, l.id DESC LIMIT 1",
                params![variant_id, vendor_id.unwrap_or(-1)],
                |r| Ok((Paise(r.get(0)?), r.get(1)?)),
            )
            .optional()?)
    }

    /// What a debit note for these lines comes to: each line's tax and the totals, by the
    /// vendor's state against the shop's.
    pub(crate) fn debit_note_totals(&self, vendor_id: i64, lines: &[PurchaseReturnLine]) -> StoreResult<(Vec<retail_domain::purchase::PurchaseLineResult>, retail_domain::purchase::PurchaseTotals)> {
        let vendor_state: String = self
            .conn()
            .query_row("SELECT state_code FROM vendors WHERE id = ?1", [vendor_id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| StoreError::NotFound("Vendor".into()))?;
        let company = load_company(self.conn())?;
        let supply = SupplyKind::between(&company.state_code, Some(&vendor_state));
        let inputs: Vec<PurchaseLineInput> = lines.iter().map(|l| PurchaseLineInput { qty: l.qty, rate: l.rate, discount_bps: 0, gst_rate_bps: l.gst_rate_bps }).collect();
        Ok(compute_purchase(&inputs, supply, BillDiscount::None, Paise::ZERO)?)
    }

    /// Sends goods back to a vendor (debit note, PRD §9.4): stock OUT at average cost,
    /// input GST reversed, and the vendor owes less (or refunds the shop).
    pub fn post_purchase_return(
        &mut self,
        owner: &User,
        vendor_id: i64,
        lines: &[PurchaseReturnLine],
        reason: &str,
        refund: Option<PaymentMode>,
    ) -> StoreResult<PurchaseReturnResult> {
        require_owner(owner)?;
        let reason = crate::posting::required(reason, "reason for returning")?;
        if lines.is_empty() {
            return invalid("Add the items going back to the vendor");
        }
        let (results, totals) = self.debit_note_totals(vendor_id, lines)?;
        for l in lines {
            let on_hand = crate::posting::load_position(self.conn(), l.variant_id)?.qty;
            if l.qty > on_hand {
                return invalid(format!("Only {on_hand} of one item are in stock, so {} cannot go back", l.qty));
            }
        }
        if refund.is_none() {
            let payable = self.vendor(vendor_id)?.payable;
            if totals.total > payable {
                return invalid(format!("You owe this vendor only {payable}. Choose 'Vendor refunds the money' for the rest"));
            }
        }
        self.tx(|tx| debit_note_tx(tx, owner, vendor_id, lines, &reason, refund, &results, &totals, None))
    }
}

/// Writes a debit note: the goods leave (from sellable stock at average cost, or, for a
/// vendor claim, from Stock held at `held_cost`), input GST is reversed, and the vendor owes
/// less or refunds the shop. Checks are the caller's.
#[allow(clippy::too_many_arguments)]
pub(crate) fn debit_note_tx(
    tx: &rusqlite::Connection,
    owner: &User,
    vendor_id: i64,
    lines: &[PurchaseReturnLine],
    reason: &str,
    refund: Option<PaymentMode>,
    results: &[retail_domain::purchase::PurchaseLineResult],
    totals: &retail_domain::purchase::PurchaseTotals,
    held_cost: Option<Paise>,
) -> StoreResult<PurchaseReturnResult> {
    let day = today();
    let (number, _) = crate::posting::next_number(tx, "debit_note", "DN", day)?;
    tx.execute(
        "INSERT INTO purchase_returns(number, vendor_id, date, reason, settlement, refund_mode, taxable, cgst, sgst, igst, total, cost, created_at, created_by)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 0, ?12, ?13)",
        params![number, vendor_id, fmt_date(day), reason, if refund.is_some() { "refund" } else { "reduce_payable" }, refund.map(|m| m.as_str()).unwrap_or(""),
                totals.taxable.0, totals.cgst.0, totals.sgst.0, totals.igst.0, totals.total.0, now_string(), owner.id],
    )?;
    let rid = tx.last_insert_rowid();
    let mref = MovementRef { kind: "purchase_return", doc_type: "purchase_return", doc_id: rid, user_id: Some(owner.id), reason };
    let mut cost = Paise::ZERO;
    for (l, r) in lines.iter().zip(results.iter()) {
        let c = match held_cost {
            Some(h) => h,
            None => crate::posting::stock_out(tx, l.variant_id, l.qty, &mref)?,
        };
        cost += c;
        tx.execute(
            "INSERT INTO purchase_return_lines(return_id, variant_id, qty, rate, gst_rate_bps, taxable, tax, cost) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![rid, l.variant_id, l.qty.0, l.rate.0, l.gst_rate_bps, r.taxable.0, r.tax.total().0, c.0],
        )?;
    }
    tx.execute("UPDATE purchase_returns SET cost = ?1 WHERE id = ?2", (cost.0, rid))?;
    let memo = format!("Debit note {number}");
    let mut j = Journal::new();
    match refund {
        Some(mode) => {
            let (account, upi) = crate::bank::money_account(tx, mode, None, true)?;
            j.debit(&account, totals.total, &memo);
            // A refund from the vendor is a negative payment to them.
            crate::bank::record_payment(
                tx,
                &crate::bank::Pay {
                    incoming: true,
                    party_type: "none",
                    party_id: None,
                    mode,
                    account: &account,
                    upi_id: upi,
                    amount: totals.total,
                    date: day,
                    doc_type: "purchase_return",
                    doc_id: rid,
                    note: &memo,
                    user_id: owner.id,
                    utr: "",
                },
            )?;
        }
        None => {
            j.debit(acct::PAYABLES, totals.total, &memo);
        }
    }
    // Without input credit (Composition, not registered) the GST given back was part of the
    // goods' cost, so it meets that cost instead of an input GST account.
    let credit = load_company(tx)?.scheme.charges_gst();
    let back = if credit {
        j.credit(acct::INPUT_CGST, totals.cgst, &memo);
        j.credit(acct::INPUT_SGST, totals.sgst, &memo);
        j.credit(acct::INPUT_IGST, totals.igst, &memo);
        totals.taxable
    } else {
        totals.taxable + totals.cgst + totals.sgst + totals.igst
    };
    j.credit(if held_cost.is_some() { acct::STOCK_HELD } else { acct::INVENTORY }, cost, &memo);
    // Vendor credit at their rate vs. our average cost: the difference is a stock gain/loss.
    j.credit(acct::STOCK_ADJUSTMENT, back - cost, &memo);
    post_journal(tx, day, "purchase_return", rid, &memo, Some(owner.id), &j)?;
    audit(tx, Some(owner.id), "purchase.return", "purchase_return", Some(rid), &format!("{number} total={}", totals.total.to_plain()))?;
    Ok(PurchaseReturnResult { id: rid, number, total: totals.total })
}

fn supply_str(s: SupplyKind) -> &'static str {
    match s {
        SupplyKind::IntraState => "intra",
        SupplyKind::InterState => "inter",
    }
}

pub(crate) fn supply_to_str(s: SupplyKind) -> &'static str {
    supply_str(s)
}

impl Store {
    /// Takes a vendor bill already in stock back to a draft, to correct a mistake (the user,
    /// 2026-11-26: a bill could not be edited after it was added). Everything posting it did
    /// is undone in one change: its pieces come out of stock, what the shop owes the vendor and
    /// any GST credit go back, and the bill is a draft again with the same lines, ready to
    /// correct and add to stock again. Refused when its pieces have been sold or sent back,
    /// money was paid with it, or a claim names it. Owner only.
    pub fn reopen_purchase(&mut self, owner: &User, bill_id: i64) -> StoreResult<()> {
        require_owner(owner)?;
        let (status, bill_no): (String, String) = self
            .conn()
            .query_row("SELECT status, supplier_bill_no FROM purchase_bills WHERE id = ?1", [bill_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .ok_or_else(|| StoreError::NotFound("Vendor bill".into()))?;
        if status != "posted" {
            return invalid("This bill is a draft already: open it to edit");
        }
        let c = self.conn();
        let paid: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM payments WHERE doc_type = 'purchase_bill' AND doc_id = ?1)", [bill_id], |r| r.get(0))?;
        if paid {
            return invalid("Money was paid with this bill when it was added, so it cannot be opened again. Correct it with a return to the vendor or a stock count");
        }
        let claimed: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM vendor_claims WHERE bill_id = ?1)", [bill_id], |r| r.get(0))?;
        if claimed {
            return invalid("A claim names this bill, so it cannot be opened again. Correct it with a return to the vendor or a stock count");
        }
        // Every piece the bill brought in must still be in the shop to take back out.
        let lines: Vec<(i64, i64, i64, String)> = {
            let mut st = c.prepare(
                "SELECT l.variant_id, SUM(l.qty), COALESCE(s.qty, 0), p.name || CASE WHEN v.size != '' THEN ' · ' || v.size ELSE '' END
                 FROM purchase_lines l JOIN variants v ON v.id = l.variant_id JOIN products p ON p.id = v.product_id
                 LEFT JOIN stock_balances s ON s.variant_id = l.variant_id
                 WHERE l.bill_id = ?1 GROUP BY l.variant_id",
            )?;
            st.query_map([bill_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?
        };
        if let Some((_, want, have, name)) = lines.iter().find(|(_, want, have, _)| have < want) {
            return invalid(format!(
                "{name}: this bill brought in {}, but only {} is in the shop now (some were sold or sent back). Correct it with a return to the vendor or a stock count",
                Qty(*want),
                Qty(*have)
            ));
        }
        let day = today();
        self.tx(|tx| {
            let memo = format!("Vendor bill {} opened again to correct", bill_no);
            // The exact mirror of posting it: stock value, GST credit, what is owed.
            let posted: Vec<(String, i64, i64)> = {
                let mut st = tx.prepare(
                    "SELECT l.account_code, l.debit, l.credit FROM journal_lines l JOIN journals h ON h.id = l.journal_id WHERE h.doc_type = 'purchase_bill' AND h.doc_id = ?1 ORDER BY l.id",
                )?;
                st.query_map([bill_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?
            };
            let mut j = Journal::new();
            for (account, debit, credit) in &posted {
                j.debit(account, Paise(*credit), &memo);
                j.credit(account, Paise(*debit), &memo);
            }
            // The pieces leave at today's average cost; what differs from their cost on the bill
            // is a stock correction, so the stock value and the books still match.
            let came_in: i64 = tx.query_row(
                "SELECT COALESCE(SUM(value), 0) FROM stock_movements WHERE doc_type = 'purchase_bill' AND doc_id = ?1",
                [bill_id],
                |r| r.get(0),
            )?;
            let mref = MovementRef { kind: "purchase_reopen", doc_type: "purchase_reopen", doc_id: bill_id, user_id: Some(owner.id), reason: &memo };
            let mut went_out = Paise::ZERO;
            for (variant_id, qty, _, _) in &lines {
                went_out += crate::posting::stock_out(tx, *variant_id, Qty(*qty), &mref)?;
            }
            let diff = Paise(came_in) - went_out;
            if diff.0 > 0 {
                j.debit(acct::INVENTORY, diff, "Cost settlement").credit(acct::STOCK_ADJUSTMENT, diff, "Cost settlement");
            } else if diff.is_negative() {
                j.debit(acct::STOCK_ADJUSTMENT, -diff, "Cost settlement").credit(acct::INVENTORY, -diff, "Cost settlement");
            }
            post_journal(tx, day, "purchase_reopen", bill_id, &memo, Some(owner.id), &j)?;
            tx.execute("UPDATE purchase_bills SET status = 'draft', posted_at = NULL, posted_by = NULL WHERE id = ?1", [bill_id])?;
            audit(tx, Some(owner.id), "purchase.reopen", "purchase_bill", Some(bill_id), &bill_no)
        })
    }

    /// Adds or corrects the vendor's own bill number on a bill already in stock (the user,
    /// 2026-11-26: it was forgotten when the bill was entered). Only the number changes: stock,
    /// money and GST stay as they are. Owner only; the same vendor's other bills may not have
    /// the number already.
    pub fn set_vendor_bill_number(&mut self, owner: &User, bill_id: i64, number: &str) -> StoreResult<()> {
        crate::setup::require_owner(owner)?;
        let number = number.split_whitespace().collect::<Vec<_>>().join(" ");
        let (vendor, old): (i64, String) = self
            .conn()
            .query_row("SELECT vendor_id, supplier_bill_no FROM purchase_bills WHERE id = ?1", [bill_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .ok_or_else(|| crate::StoreError::NotFound("Vendor bill".into()))?;
        if !number.is_empty() {
            let taken: bool = self.conn().query_row(
                "SELECT EXISTS(SELECT 1 FROM purchase_bills WHERE vendor_id = ?1 AND id != ?2 AND upper(supplier_bill_no) = upper(?3))",
                rusqlite::params![vendor, bill_id, number],
                |r| r.get(0),
            )?;
            if taken {
                return invalid(format!("This vendor already has a bill numbered {number} in the shop"));
            }
        }
        self.tx(|tx| {
            tx.execute("UPDATE purchase_bills SET supplier_bill_no = ?1 WHERE id = ?2", rusqlite::params![number, bill_id])?;
            audit(tx, Some(owner.id), "purchase.bill_number", "purchase_bill", Some(bill_id), &format!("{old} -> {number}"))
        })
    }
}
