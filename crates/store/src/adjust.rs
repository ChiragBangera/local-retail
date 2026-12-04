//! Stock corrections (PRD §9.4, §10.1): a shelf count that does not match, goods lost or
//! stolen, or damaged goods thrown away. Stock is never edited directly. Each correction is
//! one document with a reason, stock movements at average cost, a balanced journal against
//! "Stock loss and adjustments", and an audit event.

use retail_domain::accounting::{Journal, acct};
use retail_domain::{Paise, Qty};
use rusqlite::{Connection, OptionalExtension, params};
use time::Date;

use crate::catalog::load_variant;
use crate::clock::{fmt_date, now_string, today};
use crate::posting::{MovementRef, audit, load_position, next_number, post_journal, stock_in, stock_out};
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdjustReason {
    /// Counted on the shelf; items can go down (missing) or up (found).
    Count,
    Lost,
    Damaged,
}

impl AdjustReason {
    pub fn as_str(self) -> &'static str {
        match self {
            AdjustReason::Count => "count",
            AdjustReason::Lost => "lost",
            AdjustReason::Damaged => "damaged",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AdjustReason::Count => "Shelf count",
            AdjustReason::Lost => "Lost or stolen",
            AdjustReason::Damaged => "Damaged, thrown away",
        }
    }
}

/// One counted item: what the app showed when it was counted, and what is really there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CountLine {
    pub variant_id: i64,
    pub expected: Qty,
    pub counted: Qty,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdjustResult {
    pub id: i64,
    pub number: String,
    /// Items whose count changed.
    pub changed: usize,
    pub qty_down: Qty,
    pub qty_up: Qty,
    /// Cost of the stock that went missing or was thrown away.
    pub value_down: Paise,
    /// Cost value of the stock that was found.
    pub value_up: Paise,
    /// Purchase GST attached to the missing or damaged items, for the accountant.
    pub itc_to_reverse: Paise,
}

impl Store {
    /// Records a stock correction. `expected` must still be the app's stock for every item,
    /// so a bill made while someone was counting is never silently overwritten.
    pub fn post_stock_adjustment(&mut self, owner: &User, lines: &[CountLine], reason: AdjustReason, note: &str) -> StoreResult<AdjustResult> {
        require_owner(owner)?;
        let names = check_lines(self.conn(), lines, reason)?;
        let day = today();
        self.tx(|tx| apply_adjustment(tx, owner, lines, &names, reason, note, day))
    }
}

/// Checks the counts before anything is written, and gives each item's name for messages.
pub(crate) fn check_lines(conn: &Connection, lines: &[CountLine], reason: AdjustReason) -> StoreResult<Vec<String>> {
    if lines.is_empty() {
        return invalid("Add the items you counted");
    }
    let mut names = Vec::with_capacity(lines.len());
    for (i, l) in lines.iter().enumerate() {
        let v = load_variant(conn, l.variant_id)?;
        let name = v.display_name();
        if lines[..i].iter().any(|o| o.variant_id == l.variant_id) {
            return invalid(format!("{name} is in the list twice. Remove one of them."));
        }
        if l.counted.0 < 0 {
            return invalid(format!("The count for {name} cannot be below zero"));
        }
        if v.unit != "MTR" && !l.counted.is_whole() {
            return invalid(format!("Count {name} in whole pieces"));
        }
        if reason != AdjustReason::Count && l.counted > l.expected {
            return invalid(format!("{name} went up. Lost or damaged items can only go down; choose Shelf count for items that were found."));
        }
        names.push(name);
    }
    if lines.iter().all(|l| l.counted == l.expected) {
        return invalid("Every count matches the app, so nothing needs changing");
    }
    Ok(names)
}

/// Writes the adjustment document, its stock movements, journal, and audit event, inside the
/// caller's transaction. `lines` must have passed [`check_lines`].
pub(crate) fn apply_adjustment(tx: &Connection, owner: &User, lines: &[CountLine], names: &[String], reason: AdjustReason, note: &str, day: Date) -> StoreResult<AdjustResult> {
    // Check every item first, so nothing is written if any count is out of date.
    for (l, name) in lines.iter().zip(names) {
        let p = load_position(tx, l.variant_id)?;
        if p.qty != l.expected {
            return invalid(format!(
                "The app's stock of {name} changed from {} to {} while you were counting (a bill, return, or vendor bill was made). Count it again.",
                l.expected, p.qty
            ));
        }
        if l.counted > l.expected && p.unit_cost().is_zero() {
            return invalid(format!("{name} has no cost price yet, so the extra pieces cannot be valued. Add them through Opening stock or a vendor bill instead."));
        }
    }
    let (number, _) = next_number(tx, "stock_adjustment", "ADJ", day)?;
    tx.execute(
        "INSERT INTO stock_adjustments(number, date, reason, note, created_at, created_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![number, fmt_date(day), reason.as_str(), note.trim(), now_string(), owner.id],
    )?;
    let doc_id = tx.last_insert_rowid();
    let mref = MovementRef { kind: "adjustment", doc_type: "stock_adjustment", doc_id, user_id: Some(owner.id), reason: reason.label() };
    let mut res = AdjustResult {
        id: doc_id,
        number: number.clone(),
        changed: 0,
        qty_down: Qty::ZERO,
        qty_up: Qty::ZERO,
        value_down: Paise::ZERO,
        value_up: Paise::ZERO,
        itc_to_reverse: Paise::ZERO,
    };
    for l in lines {
        let value = if l.counted < l.expected {
            let gone = l.expected - l.counted;
            let cost = stock_out(tx, l.variant_id, gone, &mref)?;
            // Latest purchase GST rate for this item: input credit the accountant may
            // need to reverse for goods lost, stolen, or destroyed.
            let rate: Option<i64> = tx
                .query_row(
                    "SELECT l.gst_rate_bps FROM purchase_lines l JOIN purchase_bills b ON b.id = l.bill_id
                     WHERE l.variant_id = ?1 AND b.status = 'posted' ORDER BY b.bill_date DESC, l.id DESC LIMIT 1",
                    [l.variant_id],
                    |r| r.get(0),
                )
                .optional()?;
            res.itc_to_reverse += cost.mul_bps(rate.unwrap_or(0));
            res.qty_down += gone;
            res.value_down += cost;
            res.changed += 1;
            -cost
        } else if l.counted > l.expected {
            let found = l.counted - l.expected;
            let value = found.times(load_position(tx, l.variant_id)?.unit_cost());
            // A residual appears only when found pieces clear an oversold deficit; the
            // stock value then ends at zero, and so must the books.
            let kept = value - stock_in(tx, l.variant_id, found, value, &mref)?;
            res.qty_up += found;
            res.value_up += kept;
            res.changed += 1;
            kept
        } else {
            Paise::ZERO
        };
        tx.execute(
            "INSERT INTO stock_adjustment_lines(adjustment_id, variant_id, expected, counted, value) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![doc_id, l.variant_id, l.expected.0, l.counted.0, value.0],
        )?;
    }
    tx.execute(
        "UPDATE stock_adjustments SET value_down = ?1, value_up = ?2, itc_to_reverse = ?3 WHERE id = ?4",
        params![res.value_down.0, res.value_up.0, res.itc_to_reverse.0, doc_id],
    )?;
    let memo = format!("{} {number}", reason.label());
    let mut j = Journal::new();
    j.debit(acct::STOCK_ADJUSTMENT, res.value_down, &memo).credit(acct::INVENTORY, res.value_down, &memo);
    j.debit(acct::INVENTORY, res.value_up, &memo).credit(acct::STOCK_ADJUSTMENT, res.value_up, &memo);
    if !j.lines.is_empty() {
        post_journal(tx, day, "stock_adjustment", doc_id, &memo, Some(owner.id), &j)?;
    }
    audit(
        tx,
        Some(owner.id),
        "stock.adjust",
        "stock_adjustment",
        Some(doc_id),
        &format!(
            "{number} {}: {} fewer ({}), {} more ({}), purchase GST to check {}",
            reason.label(),
            res.qty_down,
            res.value_down.format_inr(),
            res.qty_up,
            res.value_up.format_inr(),
            res.itc_to_reverse.format_inr()
        ),
    )?;
    Ok(res)
}
