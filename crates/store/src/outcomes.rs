//! How decisions turned out (PRD §24 "recommendation outcome data"; Discount PRD §9 and
//! §10 Stage B; Stock PRD §13). Every discounted line keeps what the app knew when it was
//! given (the safe price, whether it went below it and who approved, the stock, how long it
//! had been in the shop, and how it had been selling), and every order made from What should
//! I order? keeps what was suggested against what was ordered. These read them back with
//! what happened since: returns, and how the item sold.

use retail_domain::{Paise, Qty};
use rusqlite::params;
use time::Date;

use crate::clock::fmt_date;
use crate::{Store, StoreResult};

/// One discounted line and how it turned out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscountOutcome {
    pub invoice_id: i64,
    pub bill: String,
    pub date: String,
    pub name: String,
    pub brand: String,
    pub detail: String,
    pub qty: Qty,
    /// One piece: listed, sold for, and the safe price (zero when the cost was not known).
    pub listed: Paise,
    pub sold_each: Paise,
    pub safe_price: Paise,
    pub below_safe: bool,
    pub approved_by: String,
    /// The line's whole discount, and the bill's discount reason.
    pub discount: Paise,
    pub reason: String,
    /// What the app knew then.
    pub stock_before: Qty,
    pub age_days: Option<i64>,
    pub sold_30d: Qty,
    /// What happened since: pieces of this line returned, pieces of the item sold since (other
    /// bills), and its stock now.
    pub returned: Qty,
    pub sold_since: Qty,
    pub on_hand: Qty,
}

/// One item ordered from What should I order? and how it turned out.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReorderOutcome {
    pub made_at: String,
    pub name: String,
    pub brand: String,
    pub detail: String,
    pub reason: String,
    pub suggested: Qty,
    pub ordered: Qty,
    /// Draft, posted, or gone (the draft was deleted).
    pub bill_status: String,
    pub bill_no: String,
    /// What came in on the bill once posted (the owner may have changed the draft).
    pub received: Qty,
    pub on_hand_then: Qty,
    pub sold_before: Qty,
    pub lookback_days: i64,
    pub cover_days: i64,
    /// Sold since the order was made, and on hand now.
    pub sold_since: Qty,
    pub on_hand: Qty,
}

const NAME: &str = "p.name, p.brand, TRIM(v.size || CASE WHEN v.size != '' AND v.color != '' THEN ' · ' ELSE '' END || v.color)";

impl Store {
    /// Discounted lines on bills in the period, newest first, with how they turned out.
    /// Cancelled bills are left out.
    pub fn discount_outcomes(&self, from: Date, to: Date) -> StoreResult<Vec<DiscountOutcome>> {
        let mut st = self.conn().prepare(&format!(
            "SELECT i.id, i.number, i.date, {NAME}, l.qty, d.listed, d.sold_each, d.safe_price, d.below_safe, COALESCE(u.name, ''),
                    l.line_discount + l.bill_share, i.discount_reason, d.stock_before, d.age_days, d.sold_30d,
                    COALESCE((SELECT SUM(r.qty) FROM sales_return_lines r WHERE r.invoice_line_id = l.id), 0),
                    COALESCE((SELECT SUM((sl.qty - COALESCE((SELECT SUM(rq.qty) FROM sales_return_lines rq WHERE rq.invoice_line_id = sl.id), 0))) FROM sales_lines sl JOIN sales_invoices si ON si.id = sl.invoice_id
                              WHERE sl.variant_id = d.variant_id AND si.status = 'final' AND si.id > i.id), 0),
                    COALESCE((SELECT b.qty FROM stock_balances b WHERE b.variant_id = d.variant_id), 0)
             FROM discount_decisions d JOIN sales_lines l ON l.id = d.line_id JOIN sales_invoices i ON i.id = d.invoice_id
             JOIN variants v ON v.id = d.variant_id JOIN products p ON p.id = v.product_id LEFT JOIN users u ON u.id = d.approved_by
             WHERE i.status = 'final' AND i.date BETWEEN ?1 AND ?2 ORDER BY i.date DESC, i.id DESC, l.line_no"
        ))?;
        let rows = st.query_map(params![fmt_date(from), fmt_date(to)], |r| {
            Ok(DiscountOutcome {
                invoice_id: r.get(0)?,
                bill: r.get(1)?,
                date: r.get(2)?,
                name: r.get(3)?,
                brand: r.get(4)?,
                detail: r.get(5)?,
                qty: Qty(r.get(6)?),
                listed: Paise(r.get(7)?),
                sold_each: Paise(r.get(8)?),
                safe_price: Paise(r.get(9)?),
                below_safe: r.get(10)?,
                approved_by: r.get(11)?,
                discount: Paise(r.get(12)?),
                reason: r.get(13)?,
                stock_before: Qty(r.get(14)?),
                age_days: r.get(15)?,
                sold_30d: Qty(r.get(16)?),
                returned: Qty(r.get(17)?),
                sold_since: Qty(r.get(18)?),
                on_hand: Qty(r.get(19)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Items ordered from What should I order?, newest first, with how they turned out.
    pub fn reorder_outcomes(&self, limit: i64) -> StoreResult<Vec<ReorderOutcome>> {
        let mut st = self.conn().prepare(&format!(
            "SELECT o.made_at, {NAME}, o.reason, o.suggested, o.ordered,
                    COALESCE(b.status, 'gone'), COALESCE(b.supplier_bill_no, ''),
                    COALESCE((SELECT SUM(pl.qty) FROM purchase_lines pl WHERE pl.bill_id = o.bill_id AND pl.variant_id = o.variant_id AND b.status = 'posted'), 0),
                    o.on_hand, o.sold_before, o.lookback_days, o.cover_days,
                    COALESCE((SELECT SUM((sl.qty - COALESCE((SELECT SUM(rq.qty) FROM sales_return_lines rq WHERE rq.invoice_line_id = sl.id), 0))) FROM sales_lines sl JOIN sales_invoices si ON si.id = sl.invoice_id
                              WHERE sl.variant_id = o.variant_id AND si.status = 'final' AND si.id > o.after_invoice), 0),
                    COALESCE((SELECT sb.qty FROM stock_balances sb WHERE sb.variant_id = o.variant_id), 0)
             FROM reorder_records o JOIN variants v ON v.id = o.variant_id JOIN products p ON p.id = v.product_id
             LEFT JOIN purchase_bills b ON b.id = o.bill_id
             ORDER BY o.id DESC LIMIT ?1"
        ))?;
        let rows = st.query_map([limit], |r| {
            Ok(ReorderOutcome {
                made_at: r.get(0)?,
                name: r.get(1)?,
                brand: r.get(2)?,
                detail: r.get(3)?,
                reason: r.get(4)?,
                suggested: Qty(r.get(5)?),
                ordered: Qty(r.get(6)?),
                bill_status: r.get(7)?,
                bill_no: r.get(8)?,
                received: Qty(r.get(9)?),
                on_hand_then: Qty(r.get(10)?),
                sold_before: Qty(r.get(11)?),
                lookback_days: r.get(12)?,
                cover_days: r.get(13)?,
                sold_since: Qty(r.get(14)?),
                on_hand: Qty(r.get(15)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
