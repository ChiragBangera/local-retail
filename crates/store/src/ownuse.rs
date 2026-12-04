//! Own use, gifts, and samples (PRD §10.4): stock leaves at cost with no sales invoice.

use retail_domain::accounting::{Journal, acct};
use retail_domain::{Paise, Qty};
use rusqlite::{OptionalExtension, params};

use crate::clock::{fmt_date, now_string, today};
use crate::posting::{MovementRef, audit, next_number, post_journal, stock_out};
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnUseReason {
    OwnUse,
    Gift,
    Sample,
}

impl OwnUseReason {
    pub fn as_str(self) -> &'static str {
        match self {
            OwnUseReason::OwnUse => "own_use",
            OwnUseReason::Gift => "gift",
            OwnUseReason::Sample => "sample",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            OwnUseReason::OwnUse => "Own use (family)",
            OwnUseReason::Gift => "Gift",
            OwnUseReason::Sample => "Sample",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnUseResult {
    pub id: i64,
    pub number: String,
    pub total_cost: Paise,
    /// Purchase GST attached to these items' cost, for the accountant to reverse.
    pub itc_to_reverse: Paise,
}

impl Store {
    pub fn post_own_use(&mut self, owner: &User, items: &[(i64, Qty)], reason: OwnUseReason, note: &str) -> StoreResult<OwnUseResult> {
        require_owner(owner)?;
        if items.is_empty() || items.iter().any(|(_, q)| !q.is_positive()) {
            return invalid("Add items with a quantity above zero");
        }
        let day = today();
        self.tx(|tx| {
            let (number, _) = next_number(tx, "own_use", "OU", day)?;
            tx.execute(
                "INSERT INTO own_use_docs(number, date, reason, note, total_cost, created_at, created_by) VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6)",
                params![number, fmt_date(day), reason.as_str(), note.trim(), now_string(), owner.id],
            )?;
            let doc_id = tx.last_insert_rowid();
            let mref = MovementRef { kind: reason.as_str(), doc_type: "own_use", doc_id, user_id: Some(owner.id), reason: reason.label() };
            let mut total = Paise::ZERO;
            let mut itc = Paise::ZERO;
            for (variant_id, qty) in items {
                let cost = stock_out(tx, *variant_id, *qty, &mref)?;
                total += cost;
                // Latest purchase GST rate for this item (input credit to reverse).
                let rate: Option<i64> = tx
                    .query_row(
                        "SELECT l.gst_rate_bps FROM purchase_lines l JOIN purchase_bills b ON b.id = l.bill_id
                         WHERE l.variant_id = ?1 AND b.status = 'posted' ORDER BY b.bill_date DESC, l.id DESC LIMIT 1",
                        [variant_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                itc += cost.mul_bps(rate.unwrap_or(0));
                tx.execute("INSERT INTO own_use_lines(doc_id, variant_id, qty, cost) VALUES (?1, ?2, ?3, ?4)", params![doc_id, variant_id, qty.0, cost.0])?;
            }
            tx.execute("UPDATE own_use_docs SET total_cost = ?1, itc_to_reverse = ?2 WHERE id = ?3", params![total.0, itc.0, doc_id])?;
            let memo = format!("{} {number}", reason.label());
            let mut j = Journal::new();
            j.debit(if reason == OwnUseReason::OwnUse { acct::OWNER_DRAWINGS } else { acct::GIFTS_SAMPLES }, total, &memo);
            j.credit(acct::INVENTORY, total, &memo);
            if !total.is_zero() {
                post_journal(tx, day, "own_use", doc_id, &memo, Some(owner.id), &j)?;
            }
            audit(tx, Some(owner.id), "stock.own_use", "own_use", Some(doc_id), &format!("{} cost={} itc={}", reason.as_str(), total.to_plain(), itc.to_plain()))?;
            Ok(OwnUseResult { id: doc_id, number, total_cost: total, itc_to_reverse: itc })
        })
    }
}
