//! Customer reports (Customers PRD §10): new and returning customers by month, top
//! customers for a period, and reminders sent with the dues collected after them.

use std::collections::{HashMap, HashSet};

use retail_domain::Paise;
use time::{Date, Duration};

use crate::clock::{fmt_date, parse_date};
use crate::{Store, StoreResult};

/// One calendar month of bills (cancelled bills left out).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomerMonth {
    /// `YYYY-MM`.
    pub month: String,
    /// Named customers whose first visit was this month, and those who came before.
    pub new: i64,
    pub returning: i64,
    /// Bills, GST included, from each kind of customer, and from walk-ins (no name).
    pub new_sales: Paise,
    pub returning_sales: Paise,
    pub walkin_sales: Paise,
}

impl CustomerMonth {
    pub fn sales(&self) -> Paise {
        self.new_sales + self.returning_sales + self.walkin_sales
    }

    /// Returning customers' share of all the month's sales, in basis points.
    pub fn returning_share_bps(&self) -> Option<i64> {
        let all = self.sales().0;
        (all > 0).then(|| retail_domain::money::div_round(self.returning_sales.0 as i128 * 10_000, all as i128))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TopCustomer {
    pub id: i64,
    pub name: String,
    pub phone: String,
    pub bills: i64,
    /// Days with a bill or a stitching order booked.
    pub visits: i64,
    /// Bills less returns against them, GST included.
    pub spent: Paise,
}

/// Reminders of one kind in a period.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReminderStat {
    pub kind: String,
    pub sent: i64,
    pub called: i64,
    pub skipped: i64,
    pub customers: i64,
    /// Dues only: what those customers paid off within 7 days of a reminder (each payment
    /// counted once).
    pub collected: Paise,
}

impl Store {
    /// Named customers by month, new or returning, and the month's sales by kind of
    /// customer (Customers PRD §10).
    pub fn customers_by_month(&self, from: Date, to: Date) -> StoreResult<Vec<CustomerMonth>> {
        self.books_open()?;
        let c = self.conn();
        // Each customer's first visit ever: a bill or a stitching order.
        let first: HashMap<i64, String> = c
            .prepare(
                "SELECT customer_id, MIN(date) FROM sales_invoices WHERE status = 'final' AND tailoring_order_id IS NULL AND customer_id IS NOT NULL GROUP BY customer_id",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let bills: Vec<(Option<i64>, String, i64)> = c
            .prepare("SELECT customer_id, date, total FROM sales_invoices WHERE status = 'final' AND tailoring_order_id IS NULL AND date BETWEEN ?1 AND ?2 ORDER BY date")?
            .query_map([fmt_date(from), fmt_date(to)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        let mut months: Vec<CustomerMonth> = Vec::new();
        let mut seen: HashMap<String, (HashSet<i64>, HashSet<i64>)> = HashMap::new();
        for (cid, date, total) in bills {
            let month = date[..7].to_string();
            if months.last().is_none_or(|m| m.month != month) {
                months.push(CustomerMonth { month: month.clone(), ..Default::default() });
            }
            let m = months.last_mut().expect("pushed");
            let (new, back) = seen.entry(month.clone()).or_default();
            match cid {
                None => m.walkin_sales += Paise(total),
                Some(id) => {
                    let is_new = first.get(&id).is_some_and(|f| f[..7] == month);
                    if is_new {
                        m.new_sales += Paise(total);
                        new.insert(id);
                    } else {
                        m.returning_sales += Paise(total);
                        back.insert(id);
                    }
                }
            }
        }
        for m in &mut months {
            if let Some((new, back)) = seen.get(&m.month) {
                m.new = new.len() as i64;
                m.returning = back.len() as i64;
            }
        }
        Ok(months)
    }

    /// The customers who spent most in the period, biggest first (at most `limit`).
    pub fn top_customers(&self, from: Date, to: Date, limit: usize) -> StoreResult<Vec<TopCustomer>> {
        self.books_open()?;
        let c = self.conn();
        let (f, t) = (fmt_date(from), fmt_date(to));
        let mut st = c.prepare(
            &format!(
                "SELECT i.customer_id, c.name, COALESCE(c.phone, ''), SUM(CASE WHEN {full} THEN 0 ELSE 1 END),
                        SUM(i.total - COALESCE((SELECT SUM(r.total) FROM sales_returns r WHERE r.invoice_id = i.id), 0))
                 FROM sales_invoices i JOIN customers c ON c.id = i.customer_id
                 WHERE i.status = 'final' AND i.tailoring_order_id IS NULL AND i.date BETWEEN ?1 AND ?2 AND c.removed_at IS NULL
                 GROUP BY i.customer_id",
                full = crate::sales::returned_in_full("i")
            ),
        )?;
        let mut out: Vec<TopCustomer> = st
            .query_map([&f, &t], |r| Ok(TopCustomer { id: r.get(0)?, name: r.get(1)?, phone: r.get(2)?, bills: r.get(3)?, spent: Paise(r.get(4)?), visits: 0 }))?
            .collect::<Result<_, _>>()?;
        out.retain(|x| x.spent.0 > 0);
        out.sort_by(|a, b| b.spent.cmp(&a.spent).then(a.name.cmp(&b.name)));
        out.truncate(limit);
        for x in &mut out {
            x.visits = c.query_row(
                "SELECT COUNT(DISTINCT date) FROM sales_invoices WHERE customer_id = ?1 AND status = 'final' AND tailoring_order_id IS NULL AND date BETWEEN ?2 AND ?3",
                rusqlite::params![x.id, f, t],
                |r| r.get(0),
            )?;
        }
        Ok(out)
    }

    /// What each named customer spent in `[from, to]`, as Top customers counts it (bills less
    /// returns against them, GST included), by customer id: each year's share beside a
    /// customer's total when Top customers covers several years.
    pub fn spent_by_customer(&self, from: Date, to: Date) -> StoreResult<Vec<(i64, Paise)>> {
        self.books_open()?;
        let mut st = self.conn().prepare(
            "SELECT i.customer_id, SUM(i.total - COALESCE((SELECT SUM(r.total) FROM sales_returns r WHERE r.invoice_id = i.id), 0))
             FROM sales_invoices i WHERE i.status = 'final' AND i.tailoring_order_id IS NULL AND i.customer_id IS NOT NULL AND i.date BETWEEN ?1 AND ?2
             GROUP BY i.customer_id ORDER BY i.customer_id",
        )?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| Ok((r.get(0)?, Paise(r.get(1)?))))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Reminders sent, calls made, and skips in the period by kind, and for dues, what was
    /// paid within 7 days after a reminder (Customers PRD §10).
    pub fn reminders_sent(&self, from: Date, to: Date) -> StoreResult<Vec<ReminderStat>> {
        self.books_open()?;
        let c = self.conn();
        let rows: Vec<(String, String, i64, String)> = c
            .prepare("SELECT kind, action, customer_id, date FROM reminders WHERE date BETWEEN ?1 AND ?2 ORDER BY date, id")?
            .query_map([fmt_date(from), fmt_date(to)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<_, _>>()?;
        let mut out: Vec<ReminderStat> = Vec::new();
        let mut who: HashMap<String, HashSet<i64>> = HashMap::new();
        let mut counted: HashSet<i64> = HashSet::new();
        for (kind, action, cid, date) in rows {
            let i = match out.iter().position(|s| s.kind == kind) {
                Some(i) => i,
                None => {
                    out.push(ReminderStat { kind: kind.clone(), ..Default::default() });
                    out.len() - 1
                }
            };
            let s = &mut out[i];
            match action.as_str() {
                "sent" => s.sent += 1,
                "called" => s.called += 1,
                _ => s.skipped += 1,
            }
            who.entry(kind.clone()).or_default().insert(cid);
            if kind == "dues" && action != "skipped" {
                let d = parse_date(&date)?;
                let payments: Vec<(i64, i64)> = c
                    .prepare(
                        "SELECT id, amount FROM payments WHERE party_type = 'customer' AND party_id = ?1 AND doc_type = 'due_receipt'
                         AND EXISTS (SELECT 1 FROM journals j WHERE j.doc_type = 'due_receipt' AND j.doc_id = payments.id)
                         AND date BETWEEN ?2 AND ?3",
                    )?
                    .query_map(rusqlite::params![cid, fmt_date(d), fmt_date(d + Duration::days(7))], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<Result<_, _>>()?;
                for (pid, amount) in payments {
                    if counted.insert(pid) {
                        s.collected += Paise(amount);
                    }
                }
            }
        }
        for s in &mut out {
            s.customers = who.get(&s.kind).map(|w| w.len() as i64).unwrap_or(0);
        }
        let rank = |k: &str| crate::reminders::KINDS.iter().position(|x| *x == k).unwrap_or(99);
        out.sort_by_key(|s| rank(&s.kind));
        Ok(out)
    }
}
