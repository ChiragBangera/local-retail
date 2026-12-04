//! Shared posting helpers used inside command transactions: document numbers, journals,
//! stock movements, and audit events.

use retail_domain::accounting::Journal;
use retail_domain::costing::StockPosition;
use retail_domain::numbering::{document_number, financial_year};
use retail_domain::{Paise, Qty};
use rusqlite::{Connection, OptionalExtension, params};
use time::{Date, Month};

use crate::clock::{fmt_date, now_string};
use crate::{StoreResult, invalid};

/// The day of the newest bill, credit note, or debit note: GST documents must keep their dates
/// in number order (PRD §24 Release hardening R4).
pub(crate) fn latest_gst_day(conn: &Connection) -> StoreResult<Option<String>> {
    Ok(conn.query_row(
        "SELECT MAX(d) FROM (SELECT MAX(date) AS d FROM sales_invoices UNION ALL SELECT MAX(date) FROM sales_returns UNION ALL SELECT MAX(date) FROM purchase_returns)",
        [],
        |r| r.get(0),
    )?)
}

/// Bills, credit notes, and debit notes are refused while the computer's date is earlier than
/// the newest of them, so their numbers and GST months never go out of order.
fn check_gst_day(conn: &Connection, day: Date) -> StoreResult<()> {
    if let Some(latest) = latest_gst_day(conn)?
        && fmt_date(day) < latest
    {
        let shown = crate::clock::parse_date(&latest).map(crate::clock::display_date).unwrap_or(latest);
        return invalid(format!(
            "The computer's date is {}, but the last bill was made on {shown}. Correct the computer's date and time, then try again",
            crate::clock::display_date(day)
        ));
    }
    Ok(())
}

/// Allocates the next number in a financial-year series, e.g. `INV/2026-27/0001`.
pub fn next_number(conn: &Connection, doc_type: &str, prefix: &str, day: Date) -> StoreResult<(String, String)> {
    if matches!(doc_type, "sale" | "tailoring_bill" | "credit_note" | "debit_note" | "no_bill_return") {
        check_gst_day(conn, day)?;
    }
    let fy_month: u8 = conn
        .query_row("SELECT fy_start_month FROM company WHERE id = 1", [], |r| r.get(0))
        .optional()?
        .unwrap_or(4);
    let month = Month::try_from(fy_month).unwrap_or(Month::April);
    let (fy, _) = financial_year(day, month);
    let next: i64 = conn
        .query_row("SELECT next FROM doc_sequences WHERE doc_type = ?1 AND fy = ?2", (doc_type, &fy), |r| r.get(0))
        .optional()?
        .unwrap_or(1);
    conn.execute(
        "INSERT INTO doc_sequences(doc_type, fy, next) VALUES (?1, ?2, ?3)
         ON CONFLICT(doc_type, fy) DO UPDATE SET next = excluded.next",
        (doc_type, &fy, next + 1),
    )?;
    Ok((document_number(prefix, &fy, next), fy))
}

/// The shop's book. The tailoring business keeps its own (Tailoring module §9).
pub const SHOP_BOOK: &str = "shop";
pub const TAILORING_BOOK: &str = "tailoring";

/// Validates and writes a balanced journal for a business document, in the shop's book.
pub fn post_journal(
    conn: &Connection,
    day: Date,
    doc_type: &str,
    doc_id: i64,
    narration: &str,
    user_id: Option<i64>,
    journal: &Journal,
) -> StoreResult<i64> {
    post_journal_in(conn, SHOP_BOOK, day, doc_type, doc_id, narration, user_id, journal)
}

/// [`post_journal`] in the given book: each book balances on its own.
#[allow(clippy::too_many_arguments)]
pub fn post_journal_in(
    conn: &Connection,
    book: &str,
    day: Date,
    doc_type: &str,
    doc_id: i64,
    narration: &str,
    user_id: Option<i64>,
    journal: &Journal,
) -> StoreResult<i64> {
    journal.validate()?;
    conn.execute(
        "INSERT INTO journals(date, doc_type, doc_id, narration, created_at, created_by, book) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![fmt_date(day), doc_type, doc_id, narration, now_string(), user_id, book],
    )?;
    let jid = conn.last_insert_rowid();
    let mut stmt = conn.prepare_cached(
        "INSERT INTO journal_lines(journal_id, account_code, debit, credit, memo, book) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    for l in &journal.lines {
        stmt.execute(params![jid, l.account, l.debit.0, l.credit.0, l.memo, book])?;
    }
    Ok(jid)
}

pub fn load_position(conn: &Connection, variant_id: i64) -> StoreResult<StockPosition> {
    let p = conn
        .query_row(
            "SELECT qty, value, last_unit_cost FROM stock_balances WHERE variant_id = ?1",
            [variant_id],
            |r| Ok(StockPosition { qty: Qty(r.get(0)?), value: Paise(r.get(1)?), last_unit_cost: Paise(r.get(2)?) }),
        )
        .optional()?;
    Ok(p.unwrap_or_default())
}

pub(crate) fn save_position(conn: &Connection, variant_id: i64, p: &StockPosition) -> StoreResult<()> {
    conn.execute(
        "INSERT INTO stock_balances(variant_id, qty, value, last_unit_cost) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(variant_id) DO UPDATE SET qty = excluded.qty, value = excluded.value, last_unit_cost = excluded.last_unit_cost",
        params![variant_id, p.qty.0, p.value.0, p.last_unit_cost.0],
    )?;
    Ok(())
}

pub struct MovementRef<'a> {
    pub kind: &'a str,
    pub doc_type: &'a str,
    pub doc_id: i64,
    pub user_id: Option<i64>,
    pub reason: &'a str,
}

pub(crate) fn record_movement(conn: &Connection, variant_id: i64, qty: Qty, value: Paise, m: &MovementRef) -> StoreResult<()> {
    conn.execute(
        "INSERT INTO stock_movements(variant_id, qty, value, kind, doc_type, doc_id, at, user_id, reason)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![variant_id, qty.0, value.0, m.kind, m.doc_type, m.doc_id, now_string(), m.user_id, m.reason],
    )?;
    Ok(())
}

/// Stock IN at a total cost. Returns any residual value that must be posted as a stock
/// adjustment (only when a deficit is exactly cleared at a different price).
pub fn stock_in(conn: &Connection, variant_id: i64, qty: Qty, total_cost: Paise, m: &MovementRef) -> StoreResult<Paise> {
    if !qty.is_positive() {
        return invalid("Stock coming in must be more than zero");
    }
    let mut p = load_position(conn, variant_id)?;
    p.receive(qty, total_cost);
    record_movement(conn, variant_id, qty, total_cost, m)?;
    let residual = p.residual().unwrap_or(Paise::ZERO);
    if !residual.is_zero() {
        p.clear_residual();
        record_movement(conn, variant_id, Qty::ZERO, -residual, &MovementRef { kind: "cost_adjustment", ..*m })?;
    }
    save_position(conn, variant_id, &p)?;
    Ok(residual)
}

/// Stock OUT. Returns the cost leaving inventory (weighted average).
pub fn stock_out(conn: &Connection, variant_id: i64, qty: Qty, m: &MovementRef) -> StoreResult<Paise> {
    if !qty.is_positive() {
        return invalid("Stock going out must be more than zero");
    }
    let mut p = load_position(conn, variant_id)?;
    let cost = p.issue(qty);
    record_movement(conn, variant_id, -qty, -cost, m)?;
    save_position(conn, variant_id, &p)?;
    Ok(cost)
}

pub fn audit(conn: &Connection, user_id: Option<i64>, action: &str, entity: &str, entity_id: Option<i64>, detail: &str) -> StoreResult<()> {
    conn.execute(
        "INSERT INTO audit_events(at, user_id, action, entity, entity_id, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![now_string(), user_id, action, entity, entity_id, detail],
    )?;
    Ok(())
}

/// Text that may be stored but must not be blank.
pub fn required(value: &str, what: &str) -> StoreResult<String> {
    let v = value.trim();
    if v.is_empty() {
        return invalid(format!("Enter the {what}"));
    }
    Ok(v.to_string())
}
