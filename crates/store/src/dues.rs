//! What is left to pay on each of a customer's bills. One rule, used by every list, bill and
//! report: what is left on a bill is its due, less its own returns, less what was paid on that
//! bill; money paid on the account, not on a bill, then clears the oldest first.

use std::collections::HashMap;

use retail_domain::Paise;
use rusqlite::{Connection, params};
use time::Date;

use crate::clock::{fmt_date, parse_date};
use crate::{Store, StoreResult};

/// A bill, or old dues from before the app, that still has money left to pay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unpaid {
    /// The bill, or `None` for old dues.
    pub invoice_id: Option<i64>,
    /// The bill's number; empty for old dues.
    pub number: String,
    pub date: Date,
    pub total: Paise,
    pub left: Paise,
}

/// What a bill still asks for: the UPI printed on it as a QR and not seen yet, and what the
/// customer left to pay later. The two are never one sum: a QR for both would be paid once
/// and settle neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StillToPay {
    pub waiting: Paise,
    pub left: Paise,
    /// The UPI ID the waiting money was printed with.
    pub upi_id: Option<i64>,
}

impl StillToPay {
    /// What a QR on the bill is for: the UPI it waits for, else what is left.
    pub fn for_qr(&self) -> Paise {
        if self.waiting.0 > 0 { self.waiting } else { self.left }
    }
}

/// Whose charges to work out.
pub(crate) enum Of<'a> {
    Customers(&'a [i64]),
    Everyone,
}

/// One charge with what is left of it.
pub(crate) struct Charge {
    pub customer_id: i64,
    pub invoice_id: Option<i64>,
    pub number: String,
    pub date: String,
    pub total: i64,
    pub left: i64,
}

/// Every charge of `of`, oldest first, each with what is left on it (nothing on those paid
/// off), counting only what was there at the end of `as_of` when given. Two queries however
/// many customers and bills.
pub(crate) fn charges(conn: &Connection, of: Of, as_of: Option<Date>) -> StoreResult<Vec<Charge>> {
    let (who, one_of) = match of {
        Of::Customers(ids) => (serde_json::to_string(ids)?, "IN (SELECT value FROM json_each(?1))"),
        Of::Everyone => (String::new(), "IS NOT NULL AND ?1 = ''"),
    };
    let day = as_of.map(fmt_date);
    let mut st = conn.prepare_cached(&format!(
        "SELECT cid, id, number, date, total, due FROM (
            SELECT 1 AS kind, customer_id AS cid, id, number, date, total, due FROM sales_invoices
             WHERE customer_id {one_of} AND status = 'final' AND tailoring_book = 0 AND due > 0 AND (?2 IS NULL OR date <= ?2)
            UNION ALL SELECT 0, party_id, id, '', date, amount, amount FROM opening_balances
             WHERE party_type = 'customer' AND party_id {one_of} AND (?2 IS NULL OR date <= ?2))
         ORDER BY date, kind, id"
    ))?;
    let mut out: Vec<Charge> = st
        .query_map(params![who, day], |r| {
            let number: String = r.get(2)?;
            let id: i64 = r.get(1)?;
            Ok(Charge { customer_id: r.get(0)?, invoice_id: (!number.is_empty()).then_some(id), number, date: r.get(3)?, total: r.get(4)?, left: r.get(5)? })
        })?
        .collect::<Result<_, _>>()?;
    let at: HashMap<i64, usize> = out.iter().enumerate().filter_map(|(i, c)| c.invoice_id.map(|id| (id, i))).collect();
    // What was paid on a bill, and what a return set against dues took off (tied to the bill
    // the goods came back from), then what was paid on the account.
    let mut st = conn.prepare_cached(&format!(
        "SELECT p.party_id, COALESCE(p.bill_id, CASE WHEN {set_against} THEN (SELECT r.invoice_id FROM sales_returns r WHERE r.id = p.doc_id) END) AS bill, SUM(p.amount)
         FROM payments p WHERE p.party_type = 'customer' AND p.party_id {one_of} AND p.doc_type = 'due_receipt' AND (?2 IS NULL OR p.date <= ?2)
         GROUP BY p.party_id, bill",
        set_against = crate::reports::SET_AGAINST_DUES
    ))?;
    let credits: Vec<(i64, Option<i64>, i64)> = st.query_map(params![who, day], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
    let mut on_account: HashMap<i64, i64> = HashMap::new();
    for (cid, bill, amount) in credits {
        // More than its bill had left (a return set against dues can be), or a bill that is no
        // longer this customer's: the rest counts on the account, so the sum stays right.
        let used = match bill.and_then(|b| at.get(&b)).map(|i| &mut out[*i]).filter(|c| c.customer_id == cid) {
            Some(c) => {
                let used = amount.min(c.left).max(0);
                c.left -= used;
                used
            }
            None => 0,
        };
        *on_account.entry(cid).or_insert(0) += amount - used;
    }
    for c in &mut out {
        if let Some(credit) = on_account.get_mut(&c.customer_id) {
            let used = (*credit).min(c.left).max(0);
            *credit -= used;
            c.left -= used;
        }
    }
    Ok(out)
}

/// What is left on each shop bill of these customers, by bill.
pub(crate) fn left_on_bills(conn: &Connection, customers: &[i64]) -> StoreResult<HashMap<i64, Paise>> {
    if customers.is_empty() {
        return Ok(HashMap::new());
    }
    Ok(charges(conn, Of::Customers(customers), None)?.into_iter().filter_map(|c| c.invoice_id.map(|id| (id, Paise(c.left)))).collect())
}

/// What is left on one bill, a stitching bill's from its own book. Cancelled bills have none.
pub(crate) fn left_on_bill(conn: &Connection, invoice_id: i64) -> StoreResult<Paise> {
    let (status, customer_id, due, stitching): (String, Option<i64>, i64, bool) =
        conn.query_row("SELECT status, customer_id, due, tailoring_book = 1 FROM sales_invoices WHERE id = ?1", [invoice_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
    if status != "final" || due <= 0 {
        return Ok(Paise::ZERO);
    }
    if stitching {
        return crate::tailoring_money::due_left(conn, invoice_id);
    }
    match customer_id {
        Some(cid) => Ok(left_on_bills(conn, &[cid])?.remove(&invoice_id).unwrap_or(Paise::ZERO)),
        None => Ok(Paise::ZERO),
    }
}

/// Who owes, by customer: what they owe in all and their unpaid charges, oldest first.
pub(crate) fn owing(conn: &Connection, of: Of) -> StoreResult<HashMap<i64, Vec<Charge>>> {
    let mut out: HashMap<i64, Vec<Charge>> = HashMap::new();
    for c in charges(conn, of, None)?.into_iter().filter(|c| c.left > 0) {
        out.entry(c.customer_id).or_default().push(c);
    }
    Ok(out)
}

/// The day of the customer's oldest bill or old dues with money left.
pub(crate) fn oldest_unpaid(conn: &Connection, customer_id: i64) -> StoreResult<Option<String>> {
    Ok(charges(conn, Of::Customers(&[customer_id]), None)?.into_iter().find(|c| c.left > 0).map(|c| c.date))
}

impl Store {
    /// The customer's bills and old dues with money left on them, oldest first. Their sum is
    /// what the customer owes.
    pub fn unpaid_charges(&self, customer_id: i64) -> StoreResult<Vec<Unpaid>> {
        charges(self.conn(), Of::Customers(&[customer_id]), None)?
            .into_iter()
            .filter(|c| c.left > 0)
            .map(|c| Ok(Unpaid { invoice_id: c.invoice_id, number: c.number, date: parse_date(&c.date)?, total: Paise(c.total), left: Paise(c.left) }))
            .collect()
    }

    /// What a bill still asks for. A cancelled bill asks for nothing.
    pub fn bill_still_to_pay(&self, invoice_id: i64) -> StoreResult<StillToPay> {
        let c = self.conn();
        let (waiting, upi_id): (i64, Option<i64>) = c.query_row(
            "SELECT COALESCE(SUM(w.left_to_settle), 0), MAX(w.upi_id) FROM upi_waits w JOIN sales_invoices i ON i.id = w.invoice_id
             WHERE w.invoice_id = ?1 AND w.status = 'waiting' AND i.status = 'final'",
            [invoice_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(StillToPay { waiting: Paise(waiting), left: left_on_bill(c, invoice_id)?, upi_id })
    }
}
