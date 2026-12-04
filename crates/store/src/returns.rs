//! Sales returns and exchanges (modules/returns-exchanges-damage.md, Phase 1).
//!
//! A return never edits the original bill. It is a linked credit note that reverses the
//! exact share of the original line's value, discount, and GST; puts the item back in
//! sellable stock or holds it (check later / damaged); and settles by refund, by reducing
//! the customer's dues, or as exchange credit for a new bill.

use retail_domain::accounting::{Journal, PaymentMode, acct};
use retail_domain::{Paise, Qty};
use rusqlite::{Connection, OptionalExtension, params};
use time::{Date, Duration};

use crate::clock::{display_date, fmt_date, now_string, parse_date, today};
use crate::posting::{MovementRef, audit, next_number, post_journal, stock_in};
use crate::sales::OwnerOverride;
use crate::setup::User;
use crate::{Store, StoreError, StoreResult, invalid};

/// Account for returned goods that are not yet fit to sell (inspection, damaged).
pub const STOCK_HELD: &str = acct::STOCK_HELD;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    /// Inspected and fine: back to sellable stock.
    Available,
    /// Condition not decided yet; not sellable.
    Inspection,
    /// Needs cleaning, pressing, or repacking first; not sellable.
    Cleaning,
    /// Needs a repair or alteration first; not sellable.
    Repair,
    /// Defective; not sellable.
    Damaged,
}

impl Destination {
    /// Where the return sent it: back on sale, or held ("inspection" for every held state
    /// but damaged; the held item keeps the exact state).
    pub fn as_str(self) -> &'static str {
        match self {
            Destination::Available => "available",
            Destination::Inspection | Destination::Cleaning | Destination::Repair => "inspection",
            Destination::Damaged => "damaged",
        }
    }

    /// The held item's state, for every destination but Available.
    pub fn held_state(self) -> &'static str {
        match self {
            Destination::Available | Destination::Inspection => "inspection",
            Destination::Cleaning => "cleaning",
            Destination::Repair => "repair",
            Destination::Damaged => "damaged",
        }
    }
}

/// The customer's reason (Returns PRD §10.1), as the screen offers it.
pub const REASONS: [&str; 10] = [
    "Size too small",
    "Size too large",
    "Fit not right",
    "Colour or design not liked",
    "Wrong item billed or given",
    "Changed mind",
    "Damaged when bought",
    "Manufacturing defect",
    "Stitching or fabric problem",
    "Other",
];

/// The item's condition when checked (§10.2), with where each normally goes.
pub const CONDITIONS: [(&str, Destination); 7] = [
    ("New, with tags", Destination::Available),
    ("Fine after a check", Destination::Available),
    ("Needs cleaning or pressing", Destination::Cleaning),
    ("Needs repair or alteration", Destination::Repair),
    ("Damaged or defective", Destination::Damaged),
    ("Used or damaged by the customer", Destination::Inspection),
    ("Not the item we sold", Destination::Inspection),
];

/// Who is likely responsible (§10.3); the first means nobody has decided yet.
pub const RESPONSIBILITY: [&str; 5] = ["Not sure, check later", "Was like this when sold", "Maker or vendor quality", "Damaged in the shop", "Damaged by the customer"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settlement {
    Refund(PaymentMode),
    /// Take it off what the customer owes.
    ReduceDues,
    /// Keep as credit to spend on a new bill now (exchange).
    ExchangeCredit,
}

#[derive(Debug, Clone)]
pub struct ReturnRequest {
    pub invoice_id: i64,
    /// (invoice line id, quantity to return)
    pub lines: Vec<(i64, Qty)>,
    pub reason: String,
    pub destination: Destination,
    pub settlement: Settlement,
    pub client_key: String,
    /// Owner approval to accept a return after the policy date.
    pub late_override: Option<OwnerOverride>,
    /// The item's condition when checked and who is likely responsible (Returns PRD §10),
    /// kept apart from the customer's reason; empty when not recorded.
    pub condition: String,
    pub responsibility: String,
    /// After the return or exchange date, the kind of defect or service claim it is taken
    /// back as (one of [`CLAIM_KINDS`]), approved by the owner with what was found
    /// (`late_override`). Empty inside the window.
    pub claim: String,
}

/// What a return after the window can be taken back as (Returns PRD §5.3): never a plain
/// late return, always a claim the owner approves with what was found.
pub const CLAIM_KINDS: [&str; 3] = ["Manufacturing defect", "Stitching or fabric problem", "Owner's goodwill (no defect)"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnableLine {
    pub line_id: i64,
    pub variant_id: Option<i64>,
    pub description: String,
    pub is_service: bool,
    pub sold: Qty,
    pub returned: Qty,
    /// What the customer paid per unit after discounts (tax included).
    pub unit_net: Paise,
}

impl ReturnableLine {
    pub fn remaining(&self) -> Qty {
        self.sold - self.returned
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnInfo {
    pub invoice_id: i64,
    pub number: String,
    pub date: Date,
    pub customer_id: Option<i64>,
    pub customer_name: String,
    pub customer_phone: String,
    /// Last day for a refund return; `None` when the bill was sold under no returns.
    pub return_by: Option<Date>,
    pub exchange_by: Date,
    pub lines: Vec<ReturnableLine>,
}

impl ReturnInfo {
    pub fn can_return(&self, day: Date) -> bool {
        self.return_by.is_some_and(|r| day <= r)
    }
    pub fn can_exchange(&self, day: Date) -> bool {
        day <= self.exchange_by
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnResult {
    pub id: i64,
    pub number: String,
    pub amount: Paise,
    /// Part of `amount` that cancelled money still owed on the bill instead of a refund.
    pub dues_reduced: Paise,
    pub was_duplicate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceMatch {
    pub invoice_id: i64,
    pub number: String,
    pub date: String,
    pub customer: String,
    pub total: Paise,
    pub hint: String,
}

/// The part of a bill not yet paid that a refund or an exchange cancels instead of paying
/// back or giving as credit: the bill's due less what its earlier returns already took off,
/// never more than the customer owes in all.
fn unpaid_part(conn: &Connection, invoice_id: i64, customer_id: Option<i64>) -> StoreResult<Paise> {
    let Some(cid) = customer_id else { return Ok(Paise::ZERO) };
    let bill_due: i64 = conn.query_row(
        &format!("SELECT i.due - {} FROM sales_invoices i WHERE i.id = ?1", crate::sales::dues_off_by_returns("i")),
        [invoice_id],
        |r| r.get(0),
    )?;
    let customer_dues: i64 = conn.query_row(&format!("SELECT {} FROM customers c WHERE c.id = ?1", crate::parties::CUSTOMER_DUES), [cid], |r| r.get(0))?;
    Ok(Paise(bill_due.min(customer_dues).max(0)))
}

/// What one credit note took off the customer's dues (no money moved), as SQL for the
/// return aliased `r`.
pub(crate) fn off_dues_sql(r: &str) -> String {
    format!(
        "(SELECT COALESCE(SUM(p.amount), 0) FROM payments p WHERE p.doc_type = 'due_receipt' AND p.doc_id = {r}.id AND {})",
        crate::reports::SET_AGAINST_DUES
    )
}

/// Records the part of a credit note set against the customer's dues like a due receipt, so
/// their dues go down; it names no money account, as no money moved.
pub(crate) fn record_off_dues(tx: &Connection, customer_id: Option<i64>, amount: Paise, day: Date, return_id: i64, note: &str, user_id: i64) -> StoreResult<()> {
    tx.execute(
        "INSERT INTO payments(direction, party_type, party_id, mode, amount, date, doc_type, doc_id, note, created_at, created_by)
         VALUES ('in', 'customer', ?1, 'cash', ?2, ?3, 'due_receipt', ?4, ?5, ?6, ?7)",
        params![customer_id, amount.0, fmt_date(day), return_id, note, now_string(), user_id],
    )?;
    Ok(())
}

pub(crate) fn policy_days(conn: &Connection) -> StoreResult<(i64, i64)> {
    let get = |k: &str, d: i64| -> StoreResult<i64> {
        Ok(conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [k], |r| r.get::<_, String>(0))
            .optional()?
            .and_then(|v| v.parse().ok())
            .unwrap_or(d))
    };
    Ok((get(RETURN_DAYS, 7)?, get(EXCHANGE_DAYS, 30)?))
}

/// Days a customer may exchange goods; 30 unless the owner chose another number.
const EXCHANGE_DAYS: &str = "policy.exchange_days";
/// The longest refund or exchange window the owner can set.
pub const MAX_POLICY_DAYS: i64 = 365;

/// Days a customer may return goods for a refund; 0 means no returns, exchange only. A shop
/// set up before this choice existed has no value and keeps 7 days.
const RETURN_DAYS: &str = "policy.return_days";

/// Return-by / exchange-by dates for a sale on `day` (day 7 allowed, day 8 not). No return
/// date when the shop takes no returns.
pub fn policy_dates(day: Date, return_days: i64, exchange_days: i64) -> (Option<Date>, Date) {
    ((return_days > 0).then(|| day + Duration::days(return_days)), day + Duration::days(exchange_days))
}

impl Store {
    /// Whether customers may return goods for a refund (within 7 days), or only exchange them
    /// (Returns PRD §2).
    pub fn refund_returns(&self) -> StoreResult<bool> {
        Ok(policy_days(self.conn())?.0 > 0)
    }

    /// Days for a refund (0: no returns, exchange only) and days for an exchange.
    pub fn return_policy(&self) -> StoreResult<(i64, i64)> {
        policy_days(self.conn())
    }

    /// The owner's own windows (the user, 2026-11-26: the shop wanted 2 or 7 days, not a fixed
    /// 30): refunds within `return_days` (0 for none) and exchanges within `exchange_days`.
    /// A refund window longer than the exchange window is refused. Bills already made keep
    /// the dates printed on them.
    pub fn set_return_policy(&mut self, owner: &User, return_days: i64, exchange_days: i64) -> StoreResult<()> {
        crate::setup::require_owner(owner)?;
        if !(1..=MAX_POLICY_DAYS).contains(&exchange_days) {
            return invalid(format!("Exchange within 1 to {MAX_POLICY_DAYS} days"));
        }
        if !(0..=MAX_POLICY_DAYS).contains(&return_days) {
            return invalid(format!("Refund within 1 to {MAX_POLICY_DAYS} days, or choose No returns"));
        }
        if return_days > exchange_days {
            return invalid("The refund days cannot be more than the exchange days: anything that may be refunded may also be exchanged");
        }
        self.tx(|tx| {
            for (k, v) in [(RETURN_DAYS, return_days), (EXCHANGE_DAYS, exchange_days)] {
                tx.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", (k, v.to_string()))?;
            }
            let words = if return_days == 0 { format!("No returns; exchange within {exchange_days} days") } else { format!("Refund within {return_days} days; exchange within {exchange_days} days") };
            audit(tx, Some(owner.id), "policy.returns", "settings", None, &words)
        })
    }

    /// The owner's choice between refunds within 7 days and no returns (exchange only). Bills
    /// already made keep the dates printed on them.
    pub fn set_refund_returns(&mut self, owner: &User, allowed: bool) -> StoreResult<()> {
        crate::setup::require_owner(owner)?;
        self.tx(|tx| {
            tx.execute(
                "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                (RETURN_DAYS, if allowed { "7" } else { "0" }),
            )?;
            audit(tx, Some(owner.id), "policy.returns", "settings", None, if allowed { "Refund within 7 days" } else { "No returns, exchange only" })
        })
    }
}

fn load_info(conn: &Connection, invoice_id: i64) -> StoreResult<ReturnInfo> {
    let (number, date, customer_id, name, phone, ret, exch): (String, String, Option<i64>, String, String, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT number, date, customer_id, customer_name, customer_phone, return_by, exchange_by FROM sales_invoices WHERE id = ?1 AND status = 'final'",
            [invoice_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound("Bill".into()))?;
    let day = parse_date(&date)?;
    let (rd, ed) = policy_days(conn)?;
    let (def_ret, def_exch) = policy_dates(day, rd, ed);
    let mut st = conn.prepare(
        "SELECT l.id, l.variant_id, l.description, l.is_service, l.qty, l.net,
                COALESCE((SELECT SUM(r.qty) FROM sales_return_lines r WHERE r.invoice_line_id = l.id), 0)
         FROM sales_lines l WHERE l.invoice_id = ?1 ORDER BY l.line_no",
    )?;
    let lines = st
        .query_map([invoice_id], |r| {
            let sold = Qty(r.get(4)?);
            let net = Paise(r.get(5)?);
            Ok(ReturnableLine {
                line_id: r.get(0)?,
                variant_id: r.get(1)?,
                description: r.get(2)?,
                is_service: r.get(3)?,
                sold,
                returned: Qty(r.get(6)?),
                unit_net: Paise(retail_domain::money::div_round(net.0 as i128 * 1000, sold.milli().max(1) as i128)),
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(ReturnInfo {
        invoice_id,
        number,
        date: day,
        customer_id,
        customer_name: name,
        customer_phone: phone,
        // A bill with an exchange date but no return date was sold under no returns; one
        // with neither predates stored dates and follows today's policy.
        return_by: if ret.is_none() && exch.is_none() { def_ret } else { ret.as_deref().map(parse_date).transpose()? },
        exchange_by: exch.as_deref().map(parse_date).transpose()?.unwrap_or(def_exch),
        lines,
    })
}

/// The share of a line amount for `qty` of `sold`. When the remaining quantity is
/// returned, it gives exactly what is left so rounding never leaks.
fn share(total: i64, already: i64, sold: Qty, returned_before: Qty, qty: Qty) -> Paise {
    if returned_before + qty == sold {
        Paise(total - already)
    } else {
        Paise(retail_domain::money::div_round(total as i128 * qty.milli() as i128, sold.milli() as i128))
    }
}

impl Store {
    pub fn return_info(&self, invoice_id: i64) -> StoreResult<ReturnInfo> {
        load_info(self.conn(), invoice_id)
    }

    /// What is still unpaid on a bill: a refund takes it off the customer's dues first and
    /// pays back only the rest (returns module §12), so the screen can say so before.
    pub fn unpaid_on_bill(&self, invoice_id: i64) -> StoreResult<Paise> {
        let customer: Option<i64> = self.conn().query_row("SELECT customer_id FROM sales_invoices WHERE id = ?1", [invoice_id], |r| r.get(0))?;
        unpaid_part(self.conn(), invoice_id, customer)
    }

    /// Finds bills by bill number, customer mobile, or a product barcode/SKU sold in the
    /// last `exchange` window. A barcode can match several bills; the user must choose
    /// (the app never guesses the source bill, S028).
    pub fn find_bills_for_return(&self, text: &str) -> StoreResult<Vec<InvoiceMatch>> {
        let t = text.trim();
        if t.is_empty() {
            return Ok(vec![]);
        }
        // A scanned bill barcode (`26270001`) is the end of its bill number. Ten digits can
        // also be a customer's mobile, so the text is still matched as typed.
        let scanned = retail_domain::numbering::bill_number_end(t);
        let number = scanned.as_deref().unwrap_or(t);
        let (_, ed) = policy_days(self.conn())?;
        let since = fmt_date(today() - Duration::days(ed));
        let digits: String = t.chars().filter(|c| c.is_ascii_digit()).collect();
        let phone = crate::parties::normalize_phone(t);
        let mut st = self.conn().prepare(
            "SELECT DISTINCT i.id, i.number, i.date, i.customer_name, i.total,
                    CASE WHEN upper(i.number) LIKE '%' || upper(?1) OR upper(i.number) LIKE '%' || upper(?4) THEN 'Bill number'
                         WHEN i.customer_phone = ?2 AND ?2 != '' THEN 'Customer mobile'
                         ELSE 'Has this item' END
             FROM sales_invoices i
             LEFT JOIN sales_lines l ON l.invoice_id = i.id
             LEFT JOIN variants v ON v.id = l.variant_id
             WHERE i.status = 'final' AND (
                   upper(i.number) LIKE '%' || upper(?1)
                OR upper(i.number) LIKE '%' || upper(?4)
                OR (i.customer_phone = ?2 AND ?2 != '' AND i.date >= ?3)
                OR (i.date >= ?3 AND (l.variant_id IN (SELECT variant_id FROM barcodes WHERE code = ?4) OR upper(v.sku) = upper(?4))))
             ORDER BY i.id DESC LIMIT 30",
        )?;
        let rows = st.query_map(params![number, if phone.len() == 10 { phone } else { String::new() }, since, t], |r| {
            Ok(InvoiceMatch { invoice_id: r.get(0)?, number: r.get(1)?, date: r.get(2)?, customer: r.get(3)?, total: Paise(r.get(4)?), hint: r.get(5)? })
        })?;
        let _ = digits;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn post_return(&mut self, user: &User, req: &ReturnRequest) -> StoreResult<ReturnResult> {
        if req.client_key.trim().is_empty() {
            return invalid("Missing return key");
        }
        if let Some(r) = self
            .conn()
            .query_row("SELECT id, number, total FROM sales_returns WHERE client_key = ?1", [&req.client_key], |r| {
                Ok(ReturnResult { id: r.get(0)?, number: r.get(1)?, amount: Paise(r.get(2)?), dues_reduced: Paise::ZERO, was_duplicate: true })
            })
            .optional()?
        {
            return Ok(r);
        }
        let info = load_info(self.conn(), req.invoice_id)?;
        let waiting: i64 = self.conn().query_row(
            "SELECT COALESCE(SUM(left_to_settle), 0) FROM upi_waits WHERE invoice_id = ?1 AND status = 'waiting'",
            [req.invoice_id],
            |r| r.get(0),
        )?;
        if waiting > 0 {
            return invalid(format!(
                "Bill {} is still waiting for {} by UPI. Mark it received, paid another way, or dues first",
                info.number,
                Paise(waiting).format_inr()
            ));
        }
        // What is coming back is asked first, so a claim is never asked for before any item is
        // chosen (the user, 2026-11-26: the claim window opened, then the return failed).
        if !req.lines.iter().any(|(_, q)| q.is_positive()) {
            return invalid("Type how many are coming back on the item's line");
        }
        let day = today();
        let exchange = req.settlement == Settlement::ExchangeCredit;
        let in_window = if exchange { info.can_exchange(day) } else { info.can_return(day) };
        if !in_window {
            match &req.late_override {
                Some(o) if o.owner.is_owner() && !o.reason.trim().is_empty() && CLAIM_KINDS.contains(&req.claim.trim()) => {}
                _ => {
                    let msg = match info.return_by {
                        _ if exchange => format!("the exchange period ended on {}", display_date(info.exchange_by)),
                        None if info.can_exchange(day) => format!("this bill was sold with no returns. An exchange is possible until {}", display_date(info.exchange_by)),
                        None => format!("this bill was sold with no returns, and the exchange period ended on {}", display_date(info.exchange_by)),
                        Some(r) if info.can_exchange(day) => {
                            format!("the return period ended on {}. An exchange is still possible until {}", display_date(r), display_date(info.exchange_by))
                        }
                        Some(r) => format!("the return period ended on {}", display_date(r)),
                    };
                    return Err(StoreError::NeedsApproval(format!("{msg}. It can be taken back only as a defect or service claim, approved by the owner")));
                }
            }
        }
        if req.reason.trim().is_empty() {
            return invalid("Choose why the item is coming back");
        }
        let wanted: Vec<(&ReturnableLine, Qty)> = req
            .lines
            .iter()
            .filter(|(_, q)| q.is_positive())
            .map(|(id, q)| info.lines.iter().find(|l| l.line_id == *id).map(|l| (l, *q)).ok_or_else(|| StoreError::NotFound("Bill line".into())))
            .collect::<StoreResult<_>>()?;
        if wanted.is_empty() {
            return invalid("Choose at least one item to return");
        }
        for (l, q) in &wanted {
            if l.is_service {
                return invalid(format!("{} is a stitching service and cannot be returned here", l.description));
            }
            if *q > l.remaining() {
                return invalid(format!("Only {} of {} can still be returned", l.remaining(), l.description));
            }
        }
        if req.settlement == Settlement::ReduceDues {
            let cid = info.customer_id.ok_or_else(|| StoreError::Invalid("This bill has no named customer, so there are no dues to reduce".into()))?;
            let dues = self.customer(cid)?.dues;
            let est: Paise = wanted.iter().map(|(l, q)| q.times(l.unit_net)).sum();
            if dues < est {
                return invalid(format!("{} owes only {}. Refund the rest instead", info.customer_name, dues.max(Paise::ZERO)));
            }
        }

        self.tx(|tx| {
            let (number, _) = next_number(tx, "credit_note", "CN", day)?;
            tx.execute(
                "INSERT INTO sales_returns(number, invoice_id, date, kind, reason, destination, settlement, refund_mode, total, taxable, cgst, sgst, igst,
                    late_reason, late_by, client_key, created_at, created_by, condition, responsibility, claim_kind)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, 0, 0, 0, 0, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                params![
                    number,
                    req.invoice_id,
                    fmt_date(day),
                    if exchange { "exchange" } else { "return" },
                    req.reason.trim(),
                    req.destination.as_str(),
                    match req.settlement {
                        Settlement::Refund(_) => "refund",
                        Settlement::ReduceDues => "reduce_dues",
                        Settlement::ExchangeCredit => "exchange_credit",
                    },
                    match req.settlement {
                        Settlement::Refund(m) => m.as_str(),
                        _ => "",
                    },
                    req.late_override.as_ref().map(|o| o.reason.trim().to_string()).unwrap_or_default(),
                    req.late_override.as_ref().map(|o| o.owner.id),
                    req.client_key,
                    now_string(),
                    user.id,
                    req.condition.trim(),
                    req.responsibility.trim(),
                    if in_window { "" } else { req.claim.trim() }
                ],
            )?;
            let rid = tx.last_insert_rowid();
            let (mut net, mut taxable, mut cgst, mut sgst, mut igst, mut cost) = (Paise::ZERO, Paise::ZERO, Paise::ZERO, Paise::ZERO, Paise::ZERO, Paise::ZERO);
            for (l, q) in &wanted {
                let (lnet, ltax, lc, ls, li, lcost): (i64, i64, i64, i64, i64, i64) = tx.query_row(
                    "SELECT net, taxable, cgst, sgst, igst, cost FROM sales_lines WHERE id = ?1",
                    [l.line_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )?;
                let (anet, atax, ac, as_, ai, acost): (i64, i64, i64, i64, i64, i64) = tx.query_row(
                    "SELECT COALESCE(SUM(net), 0), COALESCE(SUM(taxable), 0), COALESCE(SUM(cgst), 0), COALESCE(SUM(sgst), 0), COALESCE(SUM(igst), 0), COALESCE(SUM(cost), 0)
                     FROM sales_return_lines WHERE invoice_line_id = ?1",
                    [l.line_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
                )?;
                let sh = |total: i64, already: i64| share(total, already, l.sold, l.returned, *q);
                let (rn, _rt_share, rc, rs, ri, rcost) = (sh(lnet, anet), sh(ltax, atax), sh(lc, ac), sh(ls, as_), sh(li, ai), sh(lcost, acost));
                // Keep tax + taxable == net on every return line.
                let rt = rn - (rc + rs + ri);
                tx.execute(
                    "INSERT INTO sales_return_lines(return_id, invoice_line_id, variant_id, qty, net, taxable, cgst, sgst, igst, cost)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![rid, l.line_id, l.variant_id, q.0, rn.0, rt.0, rc.0, rs.0, ri.0, rcost.0],
                )?;
                if let Some(vid) = l.variant_id {
                    match req.destination {
                        Destination::Available => {
                            let mref = MovementRef { kind: "sale_return", doc_type: "sales_return", doc_id: rid, user_id: Some(user.id), reason: req.reason.trim() };
                            let residual = stock_in(tx, vid, *q, rcost, &mref)?;
                            if !residual.is_zero() {
                                let mut j = Journal::new();
                                j.debit(acct::STOCK_ADJUSTMENT, residual, "Cost settlement").credit(acct::INVENTORY, residual, "Cost settlement");
                                post_journal(tx, day, "sales_return", rid, "Cost settlement", Some(user.id), &j)?;
                            }
                        }
                        _ => {
                            tx.execute(
                                "INSERT INTO held_stock(variant_id, state, qty, value, return_id, at, user_id) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                                params![vid, req.destination.held_state(), q.0, rcost.0, rid, now_string(), user.id],
                            )?;
                        }
                    }
                }
                net += rn;
                taxable += rt;
                cgst += rc;
                sgst += rs;
                igst += ri;
                cost += rcost;
            }
            // Refunds are rounded to the rupee like the bill; full returns give back exactly what was paid.
            let fully_returned: bool = tx.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM sales_lines l WHERE l.invoice_id = ?1 AND l.is_service = 0
                    AND l.qty > COALESCE((SELECT SUM(r.qty) FROM sales_return_lines r WHERE r.invoice_line_id = l.id), 0))",
                [req.invoice_id],
                |r| r.get(0),
            )?;
            let round_off = if fully_returned {
                let bill_round: i64 = tx.query_row("SELECT round_off FROM sales_invoices WHERE id = ?1", [req.invoice_id], |r| r.get(0))?;
                let earlier: i64 = tx.query_row(
                    "SELECT COALESCE(SUM(round_off), 0) FROM sales_returns WHERE invoice_id = ?1 AND id != ?2",
                    params![req.invoice_id, rid],
                    |r| r.get(0),
                )?;
                Paise(bill_round - earlier)
            } else {
                net.round_to_rupee().1
            };
            let amount = net + round_off;
            tx.execute(
                "UPDATE sales_returns SET total = ?1, taxable = ?2, cgst = ?3, sgst = ?4, igst = ?5, round_off = ?6, cost = ?7 WHERE id = ?8",
                params![amount.0, taxable.0, cgst.0, sgst.0, igst.0, round_off.0, cost.0, rid],
            )?;

            let memo = format!("Credit note {number}");
            // Never refund money that was not paid, or give it as credit: unpaid amounts on
            // this bill are cancelled first (returns module §12).
            let mut dues_reduced = Paise::ZERO;
            if matches!(req.settlement, Settlement::Refund(_) | Settlement::ExchangeCredit) {
                dues_reduced = unpaid_part(&tx, req.invoice_id, info.customer_id)?.min(amount);
            }
            if dues_reduced.0 > 0 {
                record_off_dues(tx, info.customer_id, dues_reduced, day, rid, &format!("{memo} (unpaid part cancelled)"), user.id)?;
            }
            let mut j = Journal::new();
            j.debit(acct::SALES_RETURNS, taxable, &memo);
            j.debit(acct::OUTPUT_CGST, cgst, &memo);
            j.debit(acct::OUTPUT_SGST, sgst, &memo);
            j.debit(acct::OUTPUT_IGST, igst, &memo);
            j.debit(acct::ROUND_OFF, round_off, &memo);
            match req.settlement {
                Settlement::Refund(mode) => {
                    let refund = amount - dues_reduced;
                    j.credit(acct::RECEIVABLES, dues_reduced, &memo);
                    let (account, upi) = crate::bank::money_account(tx, mode, None, false)?;
                    j.credit(&account, refund, &memo);
                    if refund.0 > 0 {
                        crate::bank::record_payment(
                            tx,
                            &crate::bank::Pay {
                                incoming: false,
                                party_type: if info.customer_id.is_some() { "customer" } else { "none" },
                                party_id: info.customer_id,
                                mode,
                                account: &account,
                                upi_id: upi,
                                amount: refund,
                                date: day,
                                doc_type: "sales_return",
                                doc_id: rid,
                                note: &memo,
                                user_id: user.id,
                                utr: "",
                            },
                        )?;
                    }
                }
                Settlement::ReduceDues if amount.0 > 0 => {
                    j.credit(acct::RECEIVABLES, amount, &memo);
                    record_off_dues(tx, info.customer_id, amount, day, rid, &format!("{memo} (return set against dues)"), user.id)?;
                }
                Settlement::ReduceDues => {}
                Settlement::ExchangeCredit => {
                    // Only what was paid becomes credit for the new bill.
                    j.credit(acct::RECEIVABLES, dues_reduced, &memo);
                    j.credit(acct::CUSTOMER_ADVANCES, amount - dues_reduced, &memo);
                }
            }
            // Cost of goods comes back: to sellable stock, or held for inspection/damage.
            let stock_account = if req.destination == Destination::Available { acct::INVENTORY } else { STOCK_HELD };
            j.debit(stock_account, cost, &memo);
            j.credit(acct::COGS, cost, &memo);
            post_journal(tx, day, "sales_return", rid, &memo, Some(user.id), &j)?;
            if exchange {
                // The credit waits, saved, until a new bill uses it (or the exchange is undone).
                crate::credits::create_credit(tx, "return", rid, &number, amount - dues_reduced, info.customer_id)?;
            }
            audit(tx, Some(user.id), "sale.return", "sales_return", Some(rid), &format!("{number} invoice={} amount={}", req.invoice_id, amount.to_plain()))?;
            if let Some(o) = &req.late_override {
                if !in_window {
                    audit(tx, Some(o.owner.id), "sale.return_outside_window", "sales_return", Some(rid), &format!("{} claim: {}", req.claim.trim(), o.reason.trim()))?;
                }
            }
            if req.settlement == Settlement::ReduceDues {
                dues_reduced = amount;
            }
            Ok(ReturnResult { id: rid, number, amount, dues_reduced, was_duplicate: false })
        })
    }

    /// Gives back exchange credit that the new bill did not use.
    pub fn refund_exchange_credit(&mut self, user: &User, amount: Paise, mode: PaymentMode, note: &str) -> StoreResult<()> {
        if amount.0 <= 0 {
            return Ok(());
        }
        let day = today();
        self.tx(|tx| {
            let (account, upi) = crate::bank::money_account(tx, mode, None, false)?;
            let pid = crate::bank::record_payment(
                tx,
                &crate::bank::Pay {
                    incoming: false,
                    party_type: "none",
                    party_id: None,
                    mode,
                    account: &account,
                    upi_id: upi,
                    amount,
                    date: day,
                    doc_type: "exchange_refund",
                    doc_id: 0,
                    note,
                    user_id: user.id,
                    utr: "",
                },
            )?;
            let mut j = Journal::new();
            j.debit(acct::CUSTOMER_ADVANCES, amount, note).credit(&account, amount, note);
            post_journal(tx, day, "exchange_refund", pid, note, Some(user.id), &j)?;
            audit(tx, Some(user.id), "sale.exchange_refund", "payment", Some(pid), &amount.to_plain())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn policy_boundaries() {
        let (r, e) = policy_dates(date!(2026 - 04 - 01), 7, 30);
        assert_eq!(r, Some(date!(2026 - 04 - 08)));
        assert_eq!(e, date!(2026 - 05 - 01));
        assert_eq!(policy_dates(date!(2026 - 04 - 01), 0, 30), (None, date!(2026 - 05 - 01)));
        assert_eq!(share(1_000, 0, Qty::units(3), Qty::ZERO, Qty::units(1)), Paise(333));
        assert_eq!(share(1_000, 666, Qty::units(3), Qty::units(2), Qty::units(1)), Paise(334));
    }
}
