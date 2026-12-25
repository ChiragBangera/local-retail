//! Oversight, 4b (Users and Access PRD §11, built 2026-11-22): the activity log by period,
//! person, and kind; lines removed from a bill before it was finished; and the By person report
//! the owner (and the accountant, to read) uses to see who gives what discounts, asks for what
//! approvals, and removes what.

use retail_domain::{Paise, Qty};
use rusqlite::params;
use time::Date;

use crate::clock::{fmt_date, now_string, today};
use crate::posting::audit;
use crate::sales::CartLine;
use crate::setup::User;
use crate::{Store, StoreResult};

/// What kind of thing happened, for the activity log's What menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivityKind {
    SignIns,
    Bills,
    Approvals,
    Returns,
    Cancellations,
    Money,
    Stock,
    People,
    Other,
}

impl ActivityKind {
    pub const ALL: [ActivityKind; 9] = [
        ActivityKind::SignIns,
        ActivityKind::Bills,
        ActivityKind::Approvals,
        ActivityKind::Returns,
        ActivityKind::Cancellations,
        ActivityKind::Money,
        ActivityKind::Stock,
        ActivityKind::People,
        ActivityKind::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ActivityKind::SignIns => "Sign-ins and wrong PINs",
            ActivityKind::Bills => "Bills and stitching",
            ActivityKind::Approvals => "Owner approvals",
            ActivityKind::Returns => "Returns and claims",
            ActivityKind::Cancellations => "Cancellations",
            ActivityKind::Money => "Money",
            ActivityKind::Stock => "Stock and products",
            ActivityKind::People => "People and PINs",
            ActivityKind::Other => "Settings and the rest",
        }
    }

    /// The kind of a logged action.
    pub fn of(action: &str) -> ActivityKind {
        let a = action;
        if matches!(a, "user.sign_in" | "user.sign_in_outside_hours" | "user.wrong_pin" | "user.wrong_owner_pin" | "user.owner_pin_right") {
            ActivityKind::SignIns
        } else if a.starts_with("user.") || a == "settings.auto_lock" {
            ActivityKind::People
        } else if a.ends_with("_override") || a == "sale.return_outside_window" {
            ActivityKind::Approvals
        } else if matches!(a, "sale.cancel" | "tailoring.cancel") {
            ActivityKind::Cancellations
        } else if matches!(a, "sale.finalize" | "sale.customer") || a.starts_with("bill.") || a.starts_with("tailoring.") {
            ActivityKind::Bills
        } else if a.starts_with("sale.return") || a == "sale.exchange_refund" || a.starts_with("vendor_claim.") || a.starts_with("stock.held") {
            ActivityKind::Returns
        } else if a.starts_with("payment.")
            || a.starts_with("expense.")
            || a.starts_with("drawer.")
            || matches!(a, "upi.settle" | "upi.settlement" | "upi.move_old" | "books.opening_balances" | "opening_balance.add" | "claim_sale_funding" | "day.close" | "drawer.count")
        {
            ActivityKind::Money
        } else if a.starts_with("stock.")
            || a.starts_with("purchase.")
            || a.starts_with("product.")
            || a.starts_with("variant.")
            || matches!(a, "barcode.attach" | "tags.printed" | "reorder.draft" | "import.lists" | "old_records.import")
        {
            ActivityKind::Stock
        } else {
            ActivityKind::Other
        }
    }
}

/// One line of the activity log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityRow {
    /// "2026-11-22T14:20:00…"
    pub at: String,
    /// Who did it ("" when nobody was signed in, as for a wrong PIN).
    pub who: String,
    pub action: String,
    pub detail: String,
}

/// One person's figures for a period (By person).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PersonSummary {
    pub user_id: i64,
    pub name: String,
    pub role: String,
    pub bills: i64,
    pub total: Paise,
    /// Discounts typed on their bills (sales and price lists not counted), and the price
    /// before them.
    pub discount: Paise,
    pub gross: Paise,
    /// Owner approvals on their bills, and approvals they gave (the owner).
    pub approvals_asked: i64,
    pub approvals_given: i64,
    pub returns: i64,
    pub cancellations: i64,
    /// Lines or pieces taken off a bill before it was finished.
    pub removed: i64,
    pub removed_value: Paise,
    /// Blind drawer counts and their difference from what the app expected (negative: short).
    pub drawer_counts: i64,
    pub drawer_difference: Paise,
    /// Small expenses they paid from the drawer.
    pub small_expenses: Paise,
    /// Sign-ins outside the shop's hours (Users and Access PRD §15 Q8).
    pub outside_hours: i64,
    /// Why this person stands out from the others, in plain words; empty when they do not.
    pub note: String,
}

impl PersonSummary {
    /// The discount as a share of the price before it, in basis points.
    pub fn discount_bps(&self) -> i64 {
        if self.gross.0 <= 0 { 0 } else { (self.discount.0 as i128 * 10_000 / self.gross.0 as i128) as i64 }
    }
}

impl Store {
    /// Records pieces taken off a bill before it was finished (a line deleted or its quantity
    /// lowered; a bill cleared or held is not counted). Allowed in any session: it records who.
    pub fn note_line_removed(&self, user: &User, line: &CartLine, qty: Qty) -> StoreResult<()> {
        if !qty.is_positive() {
            return Ok(());
        }
        let value = Paise((line.unit_price as i128 * qty.milli() as i128 / 1_000) as i64);
        self.conn().execute(
            "INSERT INTO bill_lines_removed(at, date, user_id, variant_id, description, qty, value) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![now_string(), fmt_date(today()), user.id, line.variant_id, line.description, qty.milli(), value.0],
        )?;
        audit(self.conn(), Some(user.id), "bill.line_removed", "bill", None, &format!("{} × {} ({})", line.description, qty, value.format_inr()))
    }

    /// The activity log between two days, newest first, for one person or everyone and one
    /// kind or all, up to `limit` lines (owner and accountant only).
    pub fn activity_between(&self, from: Date, to: Date, who: Option<i64>, kind: Option<ActivityKind>, limit: usize) -> StoreResult<Vec<ActivityRow>> {
        self.books_open()?;
        let mut st = self.conn().prepare(
            "SELECT a.at, COALESCE(u.name, ''), a.action, a.detail FROM audit_events a LEFT JOIN users u ON u.id = a.user_id
             WHERE substr(a.at, 1, 10) BETWEEN ?1 AND ?2 AND (?3 IS NULL OR a.user_id = ?3) ORDER BY a.id DESC",
        )?;
        let rows = st.query_map(params![fmt_date(from), fmt_date(to), who], |r| Ok(ActivityRow { at: r.get(0)?, who: r.get(1)?, action: r.get(2)?, detail: r.get(3)? }))?;
        let mut out = Vec::new();
        for r in rows {
            let r = r?;
            if kind.is_none_or(|k| ActivityKind::of(&r.action) == k) {
                out.push(r);
                if out.len() >= limit {
                    break;
                }
            }
        }
        Ok(out)
    }

    /// Each person's bills, discounts, approvals, returns, cancellations, and removed lines
    /// between two days (owner and accountant only). Everyone switched on is listed, and anyone
    /// switched off who did something in the period.
    pub fn by_person(&self, from: Date, to: Date) -> StoreResult<Vec<PersonSummary>> {
        self.books_open()?;
        let (f, t) = (fmt_date(from), fmt_date(to));
        let mut st = self.conn().prepare(&format!(
            "SELECT u.id, u.name, u.role, u.active,
               (SELECT COUNT(*) FROM sales_invoices i WHERE i.cashier_id = u.id AND i.status = 'final' AND i.tailoring_order_id IS NULL AND i.date BETWEEN ?1 AND ?2)
                 - (SELECT COUNT(*) FROM sales_returns r JOIN sales_invoices i ON i.id = r.invoice_id
                      WHERE i.cashier_id = u.id AND i.tailoring_order_id IS NULL AND r.date BETWEEN ?1 AND ?2 AND {full}),
               (SELECT COALESCE(SUM(i.total), 0) FROM sales_invoices i WHERE i.cashier_id = u.id AND i.status = 'final' AND i.tailoring_order_id IS NULL AND i.date BETWEEN ?1 AND ?2)
                 - (SELECT COALESCE(SUM(r.total), 0) FROM sales_returns r JOIN sales_invoices i ON i.id = r.invoice_id
                      WHERE i.cashier_id = u.id AND i.tailoring_order_id IS NULL AND r.date BETWEEN ?1 AND ?2),
               (SELECT COALESCE(SUM(MAX(l.line_discount + l.bill_share - l.campaign_discount - l.price_list_discount, 0)), 0) FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
                  WHERE i.cashier_id = u.id AND i.status = 'final' AND i.tailoring_order_id IS NULL AND i.date BETWEEN ?1 AND ?2),
               (SELECT COALESCE(SUM(l.gross), 0) FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
                  WHERE i.cashier_id = u.id AND i.status = 'final' AND i.tailoring_order_id IS NULL AND i.date BETWEEN ?1 AND ?2),
               (SELECT COUNT(DISTINCT a.entity_id) FROM audit_events a JOIN sales_invoices i ON i.id = a.entity_id
                  WHERE a.entity = 'sale' AND a.action LIKE 'sale.%_override' AND i.cashier_id = u.id AND substr(a.at, 1, 10) BETWEEN ?1 AND ?2),
               (SELECT COUNT(*) FROM audit_events a WHERE a.user_id = u.id AND (a.action LIKE 'sale.%_override' OR a.action = 'sale.return_outside_window')
                  AND substr(a.at, 1, 10) BETWEEN ?1 AND ?2),
               (SELECT COUNT(*) FROM sales_returns r WHERE r.created_by = u.id AND r.date BETWEEN ?1 AND ?2),
               (SELECT COUNT(*) FROM audit_events a WHERE a.user_id = u.id AND a.action = 'sale.cancel' AND substr(a.at, 1, 10) BETWEEN ?1 AND ?2),
               (SELECT COUNT(*) FROM bill_lines_removed b WHERE b.user_id = u.id AND b.date BETWEEN ?1 AND ?2),
               (SELECT COALESCE(SUM(b.value), 0) FROM bill_lines_removed b WHERE b.user_id = u.id AND b.date BETWEEN ?1 AND ?2),
               (SELECT COUNT(*) FROM drawer_counts d WHERE d.user_id = u.id AND d.date BETWEEN ?1 AND ?2),
               (SELECT COALESCE(SUM(d.counted - d.expected), 0) FROM drawer_counts d WHERE d.user_id = u.id AND d.date BETWEEN ?1 AND ?2),
               (SELECT COALESCE(SUM(p.amount), 0) FROM payments p WHERE p.doc_type = 'expense' AND p.created_by = u.id AND u.role != 'owner' AND p.date BETWEEN ?1 AND ?2),
               (SELECT COUNT(*) FROM audit_events a WHERE a.user_id = u.id AND a.action = 'user.sign_in_outside_hours' AND substr(a.at, 1, 10) BETWEEN ?1 AND ?2)
             FROM users u WHERE u.role != 'accountant' ORDER BY u.role DESC, u.name",
            full = crate::sales::full_return_event("r", "i")
        ))?;
        let rows = st.query_map(params![f, t], |r| {
            let active: bool = r.get(3)?;
            Ok((
                active,
                PersonSummary {
                    user_id: r.get(0)?,
                    name: r.get(1)?,
                    role: r.get(2)?,
                    bills: r.get(4)?,
                    total: Paise(r.get(5)?),
                    discount: Paise(r.get(6)?),
                    gross: Paise(r.get(7)?),
                    approvals_asked: r.get(8)?,
                    approvals_given: r.get(9)?,
                    returns: r.get(10)?,
                    cancellations: r.get(11)?,
                    removed: r.get(12)?,
                    removed_value: Paise(r.get(13)?),
                    drawer_counts: r.get(14)?,
                    drawer_difference: Paise(r.get(15)?),
                    small_expenses: Paise(r.get(16)?),
                    outside_hours: r.get(17)?,
                    note: String::new(),
                },
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            let (active, p) = r?;
            let did = p.bills + p.approvals_given + p.returns + p.cancellations + p.removed + p.drawer_counts > 0 || p.small_expenses.0 > 0;
            if active || did {
                out.push(p);
            }
        }
        mark_outliers(&mut out);
        Ok(out)
    }
}

/// Marks a person whose discounts or removed lines are well above the others' (PRD §11): at
/// least twice the rest together, and big enough to matter (2 points of discount; 3 removals).
fn mark_outliers(people: &mut [PersonSummary]) {
    let n = people.len();
    for i in 0..n {
        let (mut disc, mut gross, mut removed, mut bills) = (0i128, 0i128, 0i64, 0i64);
        for (j, o) in people.iter().enumerate() {
            if j != i {
                disc += o.discount.0 as i128;
                gross += o.gross.0 as i128;
                removed += o.removed;
                bills += o.bills;
            }
        }
        let p = &people[i];
        let others_bps = if gross > 0 { (disc * 10_000 / gross) as i64 } else { 0 };
        let mut notes = Vec::new();
        if p.bills >= 3 && gross > 0 && p.discount_bps() >= 200 && p.discount_bps() >= 2 * others_bps.max(1) {
            notes.push(format!(
                "Gives {}% off against {}% by the others",
                crate::people::share_words(p.discount_bps() / 10 * 10),
                crate::people::share_words(others_bps / 10 * 10)
            ));
        }
        // Removals per bill against the others', when there are enough to compare.
        if p.removed >= 3 && p.bills > 0 {
            let mine = p.removed as f64 / p.bills as f64;
            let theirs = if bills > 0 { removed as f64 / bills as f64 } else { 0.0 };
            if mine >= 2.0 * theirs.max(0.05) {
                notes.push(format!("Takes {} off bills before finishing, more than the others", if p.removed == 1 { "1 line".to_string() } else { format!("{} lines", p.removed) }));
            }
        }
        if p.outside_hours > 0 {
            notes.push(format!("Signed in {} outside shop hours", if p.outside_hours == 1 { "once".to_string() } else { format!("{} times", p.outside_hours) }));
        }
        people[i].note = notes.join("; ");
    }
}
