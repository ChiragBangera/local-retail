//! Customer details and consent, what each customer buys, the counter card, the customer's
//! history, merging duplicates, and removing a customer (Customers PRD §3, §4, §6, §9).

use std::collections::HashMap;

use retail_domain::{Paise, Qty};
use rusqlite::{Connection, OptionalExtension, params};
use time::{Date, Month};

use crate::clock::{display_date, fmt_date, now_string, parse_date, today};
use crate::parties::Customer;
use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

/// Languages for prepared messages: (code, name).
pub const LANGUAGES: [(&str, &str); 3] = [("en", "English"), ("kn", "Kannada"), ("hi", "Hindi")];

/// The details a person types, all optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomerDetails {
    pub email: String,
    /// Another number for the same customer, such as a husband's or daughter's.
    pub phone2: String,
    pub area: String,
    /// "12 Mar", "12-03", or "12-03-1985"; empty for none.
    pub birthday: String,
    pub anniversary: String,
    /// One of [`LANGUAGES`]' codes.
    pub language: String,
    /// No reminders of any kind; calls only.
    pub no_messages: bool,
}

/// Everything the customer page shows about one customer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomerProfile {
    pub customer: Customer,
    pub email: String,
    pub phone2: String,
    pub area: String,
    /// As stored: `MM-DD` or `YYYY-MM-DD`; see [`day_month_text`].
    pub birthday: String,
    pub anniversary: String,
    pub language: String,
    /// "" not asked yet, "yes", or "no".
    pub offers: String,
    pub offers_on: Option<String>,
    pub offers_by: String,
    pub no_messages: bool,
    pub removed: bool,
    // Worked out from bills and orders.
    pub first_visit: Option<String>,
    pub last_visit: Option<String>,
    pub visits: i64,
    pub bills: i64,
    /// Bills less customer returns, this financial year and in all.
    pub spent_year: Paise,
    pub spent_all: Paise,
    pub average_bill: Paise,
    /// The size bought most of each item, most bought item first ("Kurti", "M").
    pub usual_sizes: Vec<(String, String)>,
    /// Top items and brands by what was spent on them, after returns (PRD 1.17: the item
    /// took the place of section and category).
    pub items: Vec<(String, Paise)>,
    pub brands: Vec<(String, Paise)>,
    pub stitching_orders: i64,
    /// The date of the oldest bill (or old dues) not yet paid off, payments clearing the
    /// oldest first.
    pub oldest_due: Option<String>,
}

/// One line on the counter card (Customers PRD §4): "warning" or "info".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardLine {
    pub kind: String,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CounterCard {
    pub lines: Vec<CardLine>,
    /// Not asked yet whether offers may be sent.
    pub ask_offers: bool,
}

/// One thing that happened with a customer, for the History list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    pub date: String,
    pub what: String,
    pub detail: String,
    pub amount: Paise,
}

/// Reads "12 Mar", "12-03", "12/03/1985", or "1985-03-12" as a day and month, with the year
/// when given: stored as `MM-DD` or `YYYY-MM-DD`. Empty stays empty.
pub fn parse_day_month(input: &str) -> StoreResult<String> {
    let s = input.trim();
    if s.is_empty() {
        return Ok(String::new());
    }
    let parts: Vec<&str> = s.split(['-', '/', '.', ' ', ',']).filter(|p| !p.is_empty()).collect();
    let has_year = parts.len() == 3 || parts.iter().any(|p| p.len() == 4 && p.chars().all(|c| c.is_ascii_digit()));
    if has_year {
        let d = parse_date(s)?;
        return Ok(fmt_date(d));
    }
    // No year: try it in a leap year so 29 February is allowed.
    let d = parse_date(&format!("{s} 2024")).or_else(|_| parse_date(&format!("{s}-2024")))?;
    Ok(format!("{:02}-{:02}", d.month() as u8, d.day()))
}

/// "12 Mar" or "12 Mar 1985".
pub fn day_month_text(stored: &str) -> String {
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let Some((year, month, day)) = split_day_month(stored) else { return String::new() };
    let m = M[month as usize - 1];
    match year {
        Some(y) => format!("{day:02} {m} {y}"),
        None => format!("{day:02} {m}"),
    }
}

fn split_day_month(stored: &str) -> Option<(Option<i32>, u8, u8)> {
    let parts: Vec<&str> = stored.split('-').collect();
    match parts.as_slice() {
        [m, d] => Some((None, m.parse().ok()?, d.parse().ok()?)),
        [y, m, d] => Some((Some(y.parse().ok()?), m.parse().ok()?, d.parse().ok()?)),
        _ => None,
    }
}

/// The next time a day and month comes round, from `from` on (29 February is kept on
/// 28 February in other years).
pub fn next_occurrence(stored: &str, from: Date) -> Option<Date> {
    let (_, month, day) = split_day_month(stored)?;
    let month = Month::try_from(month).ok()?;
    for year in [from.year(), from.year() + 1] {
        let d = Date::from_calendar_date(year, month, day).or_else(|_| Date::from_calendar_date(year, month, day - 1)).ok()?;
        if d >= from {
            return Some(d);
        }
    }
    None
}

/// "Mon 16 Nov".
pub fn short_date(d: Date) -> String {
    let wd = d.weekday().to_string();
    let full = display_date(d);
    format!("{} {}", &wd[..3], &full[..full.len() - 5])
}

/// The oldest bill or old dues not yet paid off (payments clear the oldest first), and the
/// total owed. `None` when the customer owes nothing.
pub(crate) fn oldest_unpaid(conn: &Connection, customer_id: i64) -> StoreResult<Option<(String, Paise)>> {
    let mut paid: i64 = conn.query_row(
        "SELECT COALESCE(SUM(amount), 0) FROM payments WHERE party_type = 'customer' AND party_id = ?1 AND doc_type = 'due_receipt'",
        [customer_id],
        |r| r.get(0),
    )?;
    let mut st = conn.prepare(
        "SELECT date, amount FROM (
            SELECT 1 AS kind, id, date, due AS amount FROM sales_invoices WHERE customer_id = ?1 AND status = 'final' AND tailoring_book = 0 AND due > 0
            UNION ALL SELECT 0, id, date, amount FROM opening_balances WHERE party_type = 'customer' AND party_id = ?1)
         ORDER BY date, kind, id",
    )?;
    let charges: Vec<(String, i64)> = st.query_map([customer_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    let mut oldest = None;
    let mut owed = 0;
    for (date, amount) in charges {
        let used = paid.min(amount).max(0);
        paid -= used;
        if amount - used > 0 {
            owed += amount - used;
            if oldest.is_none() {
                oldest = Some(date);
            }
        }
    }
    Ok(oldest.map(|d| (d, Paise(owed))))
}

fn financial_year_start(conn: &Connection, day: Date) -> StoreResult<Date> {
    let m: u8 = conn.query_row("SELECT fy_start_month FROM company WHERE id = 1", [], |r| r.get(0)).optional()?.unwrap_or(4);
    Ok(retail_domain::numbering::financial_year(day, Month::try_from(m).unwrap_or(Month::April)).1)
}

/// Adds values that differ only in capitals and spaces, keeping the spelling seen first;
/// biggest first, top three.
fn top(rows: impl Iterator<Item = (String, Paise)>) -> Vec<(String, Paise)> {
    let mut sums: Vec<(String, String, Paise)> = Vec::new();
    for (name, amount) in rows {
        let key = name.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
        if key.is_empty() {
            continue;
        }
        match sums.iter_mut().find(|(k, _, _)| *k == key) {
            Some(x) => x.2 += amount,
            None => sums.push((key, name.trim().to_string(), amount)),
        }
    }
    sums.retain(|x| x.2.0 > 0);
    sums.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.cmp(&b.1)));
    sums.into_iter().take(3).map(|(_, n, a)| (n, a)).collect()
}

const PROFILE_SELECT: &str = "SELECT email, phone2, area, birthday, anniversary, language, offers, offers_on,
        COALESCE((SELECT name FROM users WHERE id = customers.offers_by), ''), no_messages, removed_at IS NOT NULL
     FROM customers WHERE id = ?1";

impl Store {
    /// Saves the optional details; owners and cashiers both may.
    pub fn save_customer_details(&mut self, user: &User, id: i64, d: &CustomerDetails) -> StoreResult<()> {
        self.customer(id)?;
        let phone2 = crate::parties::normalize_phone(&d.phone2);
        if !phone2.is_empty() && phone2.len() != 10 {
            return invalid("Enter the other mobile number as 10 digits, or leave it empty");
        }
        let email = d.email.trim().to_string();
        if !email.is_empty() && (!email.contains('@') || email.contains(' ') || !email.split('@').nth(1).is_some_and(|h| h.contains('.'))) {
            return invalid("That email address does not look right");
        }
        let birthday = parse_day_month(&d.birthday).map_err(|_| StoreError::Invalid("Type the birthday as day and month, like 12 Mar or 12-03-1985".into()))?;
        let anniversary = parse_day_month(&d.anniversary).map_err(|_| StoreError::Invalid("Type the anniversary as day and month, like 5 Dec or 05-12-2010".into()))?;
        let language = if LANGUAGES.iter().any(|(c, _)| *c == d.language) { d.language.clone() } else { "en".to_string() };
        self.tx(|tx| {
            tx.execute(
                "UPDATE customers SET email = ?1, phone2 = ?2, area = ?3, birthday = ?4, anniversary = ?5, language = ?6, no_messages = ?7 WHERE id = ?8",
                params![email, phone2, d.area.trim(), birthday, anniversary, language, d.no_messages, id],
            )?;
            audit(tx, Some(user.id), "customer.details", "customer", Some(id), if d.no_messages { "do not message" } else { "" })
        })
    }

    /// Records whether the customer agreed to receive offers on WhatsApp, today, by `user`.
    pub fn set_offers(&mut self, user: &User, id: i64, yes: bool) -> StoreResult<()> {
        self.customer(id)?;
        self.tx(|tx| {
            tx.execute(
                "UPDATE customers SET offers = ?1, offers_on = ?2, offers_by = ?3 WHERE id = ?4",
                params![if yes { "yes" } else { "no" }, fmt_date(today()), user.id, id],
            )?;
            audit(tx, Some(user.id), "customer.offers", "customer", Some(id), if yes { "agreed to offers" } else { "no offers" })
        })
    }

    pub fn customer_profile(&self, id: i64) -> StoreResult<CustomerProfile> {
        let c = self.conn();
        let customer = self.customer(id)?;
        let mut p = c.query_row(PROFILE_SELECT, [id], |r| {
            Ok(CustomerProfile {
                email: r.get(0)?,
                phone2: r.get(1)?,
                area: r.get(2)?,
                birthday: r.get(3)?,
                anniversary: r.get(4)?,
                language: r.get(5)?,
                offers: r.get(6)?,
                offers_on: r.get(7)?,
                offers_by: r.get(8)?,
                no_messages: r.get(9)?,
                removed: r.get(10)?,
                ..Default::default()
            })
        })?;
        p.customer = customer;
        let year_from = fmt_date(financial_year_start(c, today())?);
        let (bills, spent_all, spent_year): (i64, i64, i64) = c.query_row(
            &format!(
                "SELECT COALESCE(SUM(CASE WHEN {full} THEN 0 ELSE 1 END), 0), COALESCE(SUM(i.total - COALESCE((SELECT SUM(r.total) FROM sales_returns r WHERE r.invoice_id = i.id), 0)), 0),
                        COALESCE(SUM(CASE WHEN i.date >= ?2 THEN i.total - COALESCE((SELECT SUM(r.total) FROM sales_returns r WHERE r.invoice_id = i.id), 0) ELSE 0 END), 0)
                 FROM sales_invoices i WHERE i.customer_id = ?1 AND i.status = 'final' AND i.tailoring_order_id IS NULL",
                full = crate::sales::returned_in_full("i")
            ),
            params![id, year_from],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        p.bills = bills;
        p.spent_all = Paise(spent_all);
        p.spent_year = Paise(spent_year);
        p.average_bill = if bills > 0 { Paise(spent_all / bills) } else { Paise::ZERO };
        let (first, last, visits): (Option<String>, Option<String>, i64) = c.query_row(
            "SELECT MIN(d), MAX(d), COUNT(DISTINCT d) FROM (
                SELECT date AS d FROM sales_invoices WHERE customer_id = ?1 AND status = 'final'
                UNION ALL SELECT booked_on FROM tailoring_orders WHERE customer_id = ?1 AND own_use = 0)",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        (p.first_visit, p.last_visit, p.visits) = (first, last, visits);
        p.stitching_orders = c.query_row("SELECT COUNT(*) FROM tailoring_orders WHERE customer_id = ?1 AND status != 'cancelled'", [id], |r| r.get(0))?;
        p.oldest_due = oldest_unpaid(c, id)?.map(|(d, _)| d);

        // What they kept: each bill line less what came back.
        let mut st = c.prepare(
            "SELECT p.item, p.category, p.brand, p.name, v.size,
                    l.qty - COALESCE((SELECT SUM(r.qty) FROM sales_return_lines r WHERE r.invoice_line_id = l.id), 0),
                    l.net - COALESCE((SELECT SUM(r.net) FROM sales_return_lines r WHERE r.invoice_line_id = l.id), 0)
             FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
             JOIN variants v ON v.id = l.variant_id JOIN products p ON p.id = v.product_id
             WHERE i.customer_id = ?1 AND i.status = 'final' AND l.is_service = 0",
        )?;
        let lines: Vec<(String, String, String, String, String, i64, i64)> =
            st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?.collect::<Result<_, _>>()?;
        p.items = top(lines.iter().map(|l| (l.0.clone(), Paise(l.6))));
        p.brands = top(lines.iter().map(|l| (l.2.clone(), Paise(l.6))));
        // The size kept most of each item (else the older category, else the product's name).
        let mut sizes: HashMap<(String, String), (String, i64)> = HashMap::new();
        let mut group_qty: HashMap<String, (String, i64)> = HashMap::new();
        for (item, category, _, name, size, kept, _) in &lines {
            if size.trim().is_empty() || *kept <= 0 {
                continue;
            }
            let group = [item, category, name].into_iter().find(|x| !x.trim().is_empty()).cloned().unwrap_or_default();
            let gk = group.trim().to_lowercase();
            sizes.entry((gk.clone(), size.trim().to_lowercase())).or_insert_with(|| (size.trim().to_string(), 0)).1 += kept;
            group_qty.entry(gk).or_insert_with(|| (group.trim().to_string(), 0)).1 += kept;
        }
        let mut groups: Vec<(String, String, i64)> = group_qty.into_iter().map(|(k, (n, q))| (k, n, q)).collect();
        groups.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.cmp(&b.1)));
        for (gk, name, _) in groups.into_iter().take(4) {
            let best = sizes.iter().filter(|((g, _), _)| *g == gk).max_by(|a, b| a.1.1.cmp(&b.1.1).then(b.1.0.cmp(&a.1.0))).map(|(_, (s, _))| s.clone());
            if let Some(size) = best {
                p.usual_sizes.push((name, size));
            }
        }
        Ok(p)
    }

    /// What the counter card shows beside the bill (Customers PRD §4). It never blocks the bill.
    pub fn counter_card(&self, id: i64) -> StoreResult<CounterCard> {
        let p = self.customer_profile(id)?;
        let c = self.conn();
        let mut lines = Vec::new();
        // The most they may owe (PRD §14): said beside the dues; on its own only when it is
        // the customer's own limit, as the shop's usual one is the same for everyone.
        let limit = self.customer_credit_limit(id)?;
        let dues = p.customer.dues;
        if dues.0 > 0 {
            let since = p.oldest_due.as_deref().and_then(|d| parse_date(d).ok()).map(|d| format!(" since {}", display_date(d))).unwrap_or_default();
            // Short, as the card sits beside the bill.
            let room = match limit.applies() {
                Some(l) if l.is_zero() => ", and may not owe without the owner".to_string(),
                Some(l) if dues > l => format!(", over the {} they may owe", l.format_inr()),
                Some(l) if dues == l => ", all they may owe".to_string(),
                Some(l) => format!(", may owe up to {}", l.format_inr()),
                None => String::new(),
            };
            lines.push(CardLine { kind: "warning".into(), text: format!("Owes {}{since}{room}", dues.format_inr()) });
        } else if let Some(l) = limit.own {
            let text = if l.is_zero() { "May not owe anything without the owner".to_string() } else { format!("May owe up to {}", l.format_inr()) };
            lines.push(CardLine { kind: "info".into(), text });
        }
        let t = today();
        let mut st = c.prepare(
            "SELECT o.status, o.due_on, COALESCE((SELECT GROUP_CONCAT(CASE WHEN j.pieces > 1 THEN j.pieces || ' × ' || j.job_type ELSE j.job_type END, ', ') FROM tailoring_jobs j WHERE j.order_id = o.id), ''),
                    COALESCE((SELECT MAX(at) FROM tailoring_events e WHERE e.order_id = o.id AND e.status = 'ready'), '')
             FROM tailoring_orders o WHERE o.customer_id = ?1 AND o.status NOT IN ('delivered', 'cancelled') ORDER BY o.due_on",
        )?;
        let orders: Vec<(String, String, String, String)> = st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?;
        for (status, due, jobs, ready_at) in orders {
            let jobs = if jobs.is_empty() { "Stitching".to_string() } else { jobs };
            if status == "ready" {
                let since = ready_at.get(..10).and_then(|d| parse_date(d).ok()).map(|d| format!(" since {}", short_date(d))).unwrap_or_default();
                lines.push(CardLine { kind: "info".into(), text: format!("{jobs} ready to collect{since}") });
            } else if let Ok(d) = parse_date(&due) {
                if d < t {
                    lines.push(CardLine { kind: "warning".into(), text: format!("{jobs} was due on {}", short_date(d)) });
                } else if (d - t).whole_days() <= 2 {
                    lines.push(CardLine { kind: "info".into(), text: format!("{jobs} due on {}", short_date(d)) });
                }
            }
        }
        if !p.usual_sizes.is_empty() {
            lines.push(CardLine { kind: "info".into(), text: format!("Usual sizes: {}", p.usual_sizes.iter().map(|(g, s)| format!("{g} {s}")).collect::<Vec<_>>().join(" · ")) });
        }
        for (what, stored) in [("Birthday", &p.birthday), ("Anniversary", &p.anniversary)] {
            if let Some(d) = next_occurrence(stored, t) {
                match (d - t).whole_days() {
                    0 => lines.push(CardLine { kind: "info".into(), text: format!("{what} today") }),
                    1..=6 => lines.push(CardLine { kind: "info".into(), text: format!("{what} on {}", short_date(d)) }),
                    _ => {}
                }
            }
        }
        Ok(CounterCard { lines, ask_offers: p.offers.is_empty() && !p.no_messages && !p.removed })
    }

    /// Bills, returns, payments, stitching orders, and reminders, newest first.
    pub fn customer_history(&self, id: i64) -> StoreResult<Vec<HistoryEntry>> {
        let c = self.conn();
        let mut out: Vec<(String, i64, HistoryEntry)> = Vec::new();
        let mut push = |key: String, order: i64, e: HistoryEntry| out.push((key, order, e));
        let mut st = c.prepare("SELECT number, date, total, due, status, created_at FROM sales_invoices WHERE customer_id = ?1 AND tailoring_order_id IS NULL")?;
        for r in st.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?)))? {
            let (n, d, total, due, status, at) = r?;
            let detail = if status == "cancelled" { "cancelled".to_string() } else if due > 0 { format!("{} left due", Paise(due).format_inr()) } else { String::new() };
            push(at, 1, HistoryEntry { date: d, what: format!("Bill {n}"), detail, amount: Paise(total) });
        }
        let mut st = c.prepare(
            "SELECT r.number, r.date, r.total, r.kind, r.reason, r.created_at FROM sales_returns r JOIN sales_invoices i ON i.id = r.invoice_id WHERE i.customer_id = ?1",
        )?;
        for r in st.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?)))? {
            let (n, d, total, kind, reason, at) = r?;
            push(at, 2, HistoryEntry { date: d, what: format!("{} {n}", if kind == "exchange" { "Exchange" } else { "Return" }), detail: reason, amount: Paise(total) });
        }
        let mut st = c.prepare(&format!(
            "SELECT p.date, p.mode, p.amount, p.note, p.created_at FROM payments p WHERE p.party_type = 'customer' AND p.party_id = ?1 AND p.doc_type = 'due_receipt' AND NOT {}",
            crate::reports::SET_AGAINST_DUES
        ))?;
        for r in st.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?)))? {
            let (d, mode, amount, note, at) = r?;
            let how = retail_domain::accounting::PaymentMode::parse(&mode).map(|m| m.label()).unwrap_or("");
            push(at, 3, HistoryEntry { date: d, what: format!("Dues paid by {how}"), detail: note, amount: Paise(amount) });
        }
        let mut st = c.prepare("SELECT date, amount, note, created_at FROM opening_balances WHERE party_type = 'customer' AND party_id = ?1")?;
        for r in st.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)))? {
            let (d, amount, note, at) = r?;
            push(at, 0, HistoryEntry { date: d, what: "Old dues from before the app".into(), detail: note, amount: Paise(amount) });
        }
        let mut st = c.prepare(
            "SELECT o.number, o.booked_on, o.total, o.status, COALESCE((SELECT GROUP_CONCAT(CASE WHEN j.pieces > 1 THEN j.pieces || ' × ' || j.job_type ELSE j.job_type END, ', ') FROM tailoring_jobs j WHERE j.order_id = o.id), ''), o.created_at
             FROM tailoring_orders o WHERE o.customer_id = ?1",
        )?;
        for r in st.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?)))? {
            let (n, d, total, status, jobs, at) = r?;
            let state = match status.as_str() {
                "delivered" => "handed over",
                "cancelled" => "cancelled",
                "ready" => "ready to collect",
                _ => "in progress",
            };
            push(at, 4, HistoryEntry { date: d, what: format!("Stitching order {n}"), detail: format!("{jobs} · {state}"), amount: Paise(total) });
        }
        let mut st = c.prepare("SELECT r.kind, r.action, r.date, r.skip_until, r.note, r.amount, r.created_at, COALESCE(u.name, '') FROM reminders r LEFT JOIN users u ON u.id = r.created_by WHERE r.customer_id = ?1")?;
        for r in st.query_map([id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<String>>(3)?, r.get::<_, String>(4)?, r.get::<_, i64>(5)?, r.get::<_, String>(6)?, r.get::<_, String>(7)?))
        })? {
            let (kind, action, d, until, note, amount, at, by) = r?;
            let what = crate::reminders::kind_name(&kind);
            let (verb, extra) = match action.as_str() {
                "sent" => ("WhatsApp sent", String::new()),
                "called" => ("Called", String::new()),
                _ => ("Skipped", until.as_deref().and_then(|u| parse_date(u).ok()).map(|u| format!("until {}", display_date(u))).unwrap_or_default()),
            };
            let detail = [extra, note, if by.is_empty() { String::new() } else { format!("by {by}") }].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
            push(at, 5, HistoryEntry { date: d, what: format!("{verb}: {what}"), detail, amount: Paise(amount) });
        }
        out.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
        Ok(out.into_iter().map(|(_, _, e)| e).collect())
    }

    /// Moves everything of `other` (bills, dues, payments, old dues, stitching orders,
    /// measurements, reminders) to `keep`, fills `keep`'s empty details from it, and removes
    /// `other`. Owner only, and recorded.
    pub fn merge_customers(&mut self, owner: &User, keep: i64, other: i64) -> StoreResult<()> {
        require_owner(owner)?;
        if keep == other {
            return invalid("Choose two different customers to merge");
        }
        let a = self.customer(keep)?;
        let b = self.customer(other)?;
        let (pa, pb) = (self.customer_profile(keep)?, self.customer_profile(other)?);
        if pa.removed || pb.removed {
            return invalid("A removed customer cannot be merged");
        }
        self.tx(|tx| {
            tx.execute("UPDATE sales_invoices SET customer_id = ?1 WHERE customer_id = ?2", params![keep, other])?;
            tx.execute("UPDATE tailoring_orders SET customer_id = ?1 WHERE customer_id = ?2", params![keep, other])?;
            tx.execute("UPDATE customer_measurements SET customer_id = ?1 WHERE customer_id = ?2", params![keep, other])?;
            tx.execute("UPDATE payments SET party_id = ?1 WHERE party_type = 'customer' AND party_id = ?2", params![keep, other])?;
            tx.execute("UPDATE opening_balances SET party_id = ?1 WHERE party_type = 'customer' AND party_id = ?2", params![keep, other])?;
            tx.execute("UPDATE reminders SET customer_id = ?1 WHERE customer_id = ?2", params![keep, other])?;
            tx.execute("INSERT OR IGNORE INTO offer_list_customers(list_id, customer_id) SELECT list_id, ?1 FROM offer_list_customers WHERE customer_id = ?2", params![keep, other])?;
            tx.execute("DELETE FROM offer_list_customers WHERE customer_id = ?1", [other])?;
            // The kept record keeps its own details and takes the other's where it has none;
            // the other's mobile becomes the second number.
            let fill = |a: &str, b: &str| if a.trim().is_empty() { b.to_string() } else { a.to_string() };
            let phone2 = if pa.phone2.is_empty() && !b.phone.is_empty() && b.phone != a.phone { b.phone.clone() } else { fill(&pa.phone2, &pb.phone2) };
            let (offers, on, by): (String, Option<String>, Option<i64>) = if pa.offers.is_empty() && !pb.offers.is_empty() {
                tx.query_row("SELECT offers, offers_on, offers_by FROM customers WHERE id = ?1", [other], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            } else {
                tx.query_row("SELECT offers, offers_on, offers_by FROM customers WHERE id = ?1", [keep], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            };
            let notes = match (a.notes.trim(), b.notes.trim()) {
                (x, "") => x.to_string(),
                ("", y) => y.to_string(),
                (x, y) => format!("{x} · {y}"),
            };
            tx.execute("UPDATE customers SET phone = NULL WHERE id = ?1", [other])?;
            tx.execute(
                "UPDATE customers SET phone = COALESCE(phone, ?1), phone2 = ?2, email = ?3, area = ?4, birthday = ?5, anniversary = ?6, address = ?7,
                     gstin = ?8, state_code = ?9, notes = ?10, offers = ?11, offers_on = ?12, offers_by = ?13, no_messages = (no_messages OR ?14)
                 WHERE id = ?15",
                params![
                    (!b.phone.is_empty() && a.phone.is_empty()).then(|| b.phone.clone()),
                    if phone2 == a.phone { String::new() } else { phone2 },
                    fill(&pa.email, &pb.email),
                    fill(&pa.area, &pb.area),
                    fill(&pa.birthday, &pb.birthday),
                    fill(&pa.anniversary, &pb.anniversary),
                    fill(&a.address, &b.address),
                    fill(&a.gstin, &b.gstin),
                    fill(&a.state_code, &b.state_code),
                    notes,
                    offers,
                    on,
                    by,
                    pb.no_messages,
                    keep
                ],
            )?;
            tx.execute("DELETE FROM customers WHERE id = ?1", [other])?;
            audit(tx, Some(owner.id), "customer.merge", "customer", Some(keep), &format!("{} {} merged into {} {}", b.name, b.phone, a.name, a.phone))
        })
    }

    /// Removes a customer at their request (Customers PRD §9). One with no bills, orders,
    /// or payments is deleted; one with them keeps the records for GST and accounts, but
    /// their name becomes "Customer removed" and every other detail is cleared. Returns
    /// `true` when anonymized. Owner only; refused while they owe money or have stitching
    /// open.
    pub fn remove_customer(&mut self, owner: &User, id: i64) -> StoreResult<bool> {
        require_owner(owner)?;
        let c = self.customer(id)?;
        if c.dues.0 != 0 {
            return invalid(format!("{} owes {}. Settle the dues first", c.name, c.dues.format_inr()));
        }
        let open: i64 = self.conn().query_row("SELECT COUNT(*) FROM tailoring_orders WHERE customer_id = ?1 AND status NOT IN ('delivered', 'cancelled')", [id], |r| r.get(0))?;
        if open > 0 {
            return invalid("They have stitching orders still open. Hand them over or cancel them first");
        }
        self.tx(|tx| {
            let has_records: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM sales_invoices WHERE customer_id = ?1) OR EXISTS(SELECT 1 FROM tailoring_orders WHERE customer_id = ?1)
                    OR EXISTS(SELECT 1 FROM payments WHERE party_type = 'customer' AND party_id = ?1)
                    OR EXISTS(SELECT 1 FROM opening_balances WHERE party_type = 'customer' AND party_id = ?1)",
                [id],
                |r| r.get(0),
            )?;
            tx.execute("DELETE FROM customer_measurements WHERE customer_id = ?1", [id])?;
            tx.execute("DELETE FROM reminders WHERE customer_id = ?1", [id])?;
            tx.execute("DELETE FROM offer_list_customers WHERE customer_id = ?1", [id])?;
            if has_records {
                tx.execute(
                    "UPDATE customers SET name = 'Customer removed', phone = NULL, phone2 = '', email = '', address = '', area = '', birthday = '', anniversary = '',
                         notes = '', gstin = '', offers = '', offers_on = NULL, offers_by = NULL, no_messages = 1, removed_at = ?1 WHERE id = ?2",
                    params![now_string(), id],
                )?;
            } else {
                tx.execute("DELETE FROM customers WHERE id = ?1", [id])?;
            }
            audit(tx, Some(owner.id), "customer.remove", "customer", Some(id), if has_records { "details cleared, bills kept" } else { "deleted" })?;
            Ok(has_records)
        })
    }

    /// Records that the owner printed or saved everything held about a customer.
    pub fn record_customer_export(&mut self, owner: &User, id: i64, what: &str) -> StoreResult<()> {
        require_owner(owner)?;
        self.tx(|tx| audit(tx, Some(owner.id), "customer.export", "customer", Some(id), what))
    }

    /// Pieces or metres a customer kept of each bill line, for tests and reports.
    pub fn customer_kept(&self, id: i64) -> StoreResult<Qty> {
        Ok(Qty(self.conn().query_row(
            "SELECT COALESCE(SUM(l.qty - COALESCE((SELECT SUM(r.qty) FROM sales_return_lines r WHERE r.invoice_line_id = l.id), 0)), 0)
             FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id WHERE i.customer_id = ?1 AND i.status = 'final' AND l.is_service = 0",
            [id],
            |r| r.get(0),
        )?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_and_month() {
        assert_eq!(parse_day_month("12 Mar").unwrap(), "03-12");
        assert_eq!(parse_day_month("12-03").unwrap(), "03-12");
        assert_eq!(parse_day_month("29/02").unwrap(), "02-29");
        assert_eq!(parse_day_month("12-03-1985").unwrap(), "1985-03-12");
        assert_eq!(parse_day_month("").unwrap(), "");
        assert!(parse_day_month("31 Feb").is_err());
        assert_eq!(day_month_text("03-12"), "12 Mar");
        assert_eq!(day_month_text("1985-03-12"), "12 Mar 1985");
        let d = |s: &str| parse_date(s).unwrap();
        assert_eq!(next_occurrence("03-12", d("2026-03-12")), Some(d("2026-03-12")));
        assert_eq!(next_occurrence("03-12", d("2026-03-13")), Some(d("2027-03-12")));
        assert_eq!(next_occurrence("1990-02-29", d("2026-02-01")), Some(d("2026-02-28")));
        assert_eq!(short_date(d("2026-11-16")), "Mon 16 Nov");
    }
}

/// The ready-made customer lists (Customers PRD §7), in the order the screen offers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Owes,
    ToCollect,
    NotVisited,
    Top,
    Birthdays,
    New,
    BoughtFrom,
}

impl ListKind {
    pub const ALL: [ListKind; 7] = [ListKind::Owes, ListKind::ToCollect, ListKind::NotVisited, ListKind::Top, ListKind::Birthdays, ListKind::New, ListKind::BoughtFrom];

    pub fn title(self) -> &'static str {
        match self {
            ListKind::Owes => "Owes money",
            ListKind::ToCollect => "Stitching to collect",
            ListKind::NotVisited => "Not visited in 6 months",
            ListKind::Top => "Top customers this year",
            ListKind::Birthdays => "Birthdays this week",
            ListKind::New => "New customers this month",
            ListKind::BoughtFrom => "Bought from",
        }
    }

    pub fn from_index(i: i32) -> ListKind {
        usize::try_from(i).ok().and_then(|i| Self::ALL.get(i).copied()).unwrap_or(ListKind::Owes)
    }
}

/// Which list, and for Bought from: the section, category, or brand, and how many months.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListQuery {
    pub kind: ListKind,
    pub detail: crate::details::Detail,
    pub value: String,
    pub months: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListedCustomer {
    pub id: i64,
    pub name: String,
    pub phone: String,
    /// "", "yes", or "no".
    pub offers: String,
    pub no_messages: bool,
    /// Why they are on the list, in words.
    pub detail: String,
    pub amount: Paise,
}

impl ListedCustomer {
    /// Can be sent an offer: agreed, has a mobile, and has not asked for no messages.
    pub fn offer_ok(&self) -> bool {
        self.offers == "yes" && !self.no_messages && self.phone.len() == 10
    }
}

fn detail_key(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

impl Store {
    /// One of the ready-made customer lists. Owner only.
    pub fn customer_list(&self, owner: &User, q: &ListQuery) -> StoreResult<Vec<ListedCustomer>> {
        require_owner(owner)?;
        let c = self.conn();
        let t = today();
        let people: Vec<ListedCustomer> = c
            .prepare("SELECT id, name, COALESCE(phone, ''), offers, no_messages FROM customers WHERE removed_at IS NULL")?
            .query_map([], |r| Ok(ListedCustomer { id: r.get(0)?, name: r.get(1)?, phone: r.get(2)?, offers: r.get(3)?, no_messages: r.get(4)?, ..Default::default() }))?
            .collect::<Result<_, _>>()?;
        let mut out: Vec<(String, ListedCustomer)> = Vec::new();
        let visits = |id: i64| -> StoreResult<(Option<String>, Option<String>)> {
            Ok(c.query_row(
                "SELECT MIN(d), MAX(d) FROM (SELECT date AS d FROM sales_invoices WHERE customer_id = ?1 AND status = 'final'
                 UNION ALL SELECT booked_on FROM tailoring_orders WHERE customer_id = ?1 AND own_use = 0)",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?)
        };
        match q.kind {
            ListKind::Owes => {
                for p in people {
                    if let Some((since, owed)) = oldest_unpaid(c, p.id)? {
                        let d = parse_date(&since)?;
                        out.push((since.clone(), ListedCustomer { detail: match (t - d).whole_days() {
                            0 => "Owes since today".to_string(),
                            1 => format!("Owes since {}, 1 day", display_date(d)),
                            n => format!("Owes since {}, {n} days", display_date(d)),
                        }, amount: owed, ..p }));
                    }
                }
                out.sort_by(|a, b| a.0.cmp(&b.0));
            }
            ListKind::ToCollect => {
                for p in people {
                    let orders: Vec<(String, String, i64)> = c
                        .prepare(
                            "SELECT o.number, COALESCE((SELECT MAX(at) FROM tailoring_events e WHERE e.order_id = o.id AND e.status = 'ready'), o.due_on), o.total - o.advance
                             FROM tailoring_orders o WHERE o.customer_id = ?1 AND o.status = 'ready' ORDER BY 2",
                        )?
                        .query_map([p.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                        .collect::<Result<_, _>>()?;
                    if let Some((_, first, _)) = orders.first() {
                        let since = first.get(..10).unwrap_or(first).to_string();
                        let text = orders.iter().map(|(n, at, _)| format!("{n} ready since {}", at.get(..10).and_then(|d| parse_date(d).ok()).map(short_date).unwrap_or_default())).collect::<Vec<_>>().join("; ");
                        let balance = Paise(orders.iter().map(|o| o.2).sum::<i64>()).max(Paise::ZERO);
                        out.push((since, ListedCustomer { detail: text, amount: balance, ..p }));
                    }
                }
                out.sort_by(|a, b| a.0.cmp(&b.0));
            }
            ListKind::NotVisited => {
                let cutoff = fmt_date(t - time::Duration::days(180));
                for p in people {
                    if let (_, Some(last)) = visits(p.id)? {
                        if last < cutoff {
                            let spent = self.customer_profile(p.id)?.spent_all;
                            out.push((last.clone(), ListedCustomer { detail: format!("Last visit {}", parse_date(&last).map(display_date).unwrap_or(last)), amount: spent, ..p }));
                        }
                    }
                }
                out.sort_by(|a, b| b.1.amount.cmp(&a.1.amount).then(a.0.cmp(&b.0)));
            }
            ListKind::Top => {
                for p in people {
                    let pr = self.customer_profile(p.id)?;
                    if pr.spent_year.0 > 0 {
                        let bills: i64 = c.query_row(
                            &format!(
                                "SELECT COUNT(*) FROM sales_invoices i WHERE i.customer_id = ?1 AND i.status = 'final' AND i.tailoring_order_id IS NULL AND i.date >= ?2 AND NOT {}",
                                crate::sales::returned_in_full("i")
                            ),
                            params![p.id, fmt_date(financial_year_start(c, t)?)],
                            |r| r.get(0),
                        )?;
                        out.push((String::new(), ListedCustomer { detail: format!("{} this year, {} in all", if bills == 1 { "1 bill".to_string() } else { format!("{bills} bills") }, pr.spent_all.format_inr()), amount: pr.spent_year, ..p }));
                    }
                }
                out.sort_by(|a, b| b.1.amount.cmp(&a.1.amount).then(a.1.name.cmp(&b.1.name)));
                out.truncate(50);
            }
            ListKind::Birthdays => {
                for p in people {
                    let (b, a): (String, String) = c.query_row("SELECT birthday, anniversary FROM customers WHERE id = ?1", [p.id], |r| Ok((r.get(0)?, r.get(1)?)))?;
                    let mut soon: Vec<(Date, &str)> = [(b, "Birthday"), (a, "Anniversary")]
                        .iter()
                        .filter_map(|(s, w)| next_occurrence(s, t).filter(|d| (*d - t).whole_days() <= 6).map(|d| (d, *w)))
                        .collect();
                    soon.sort();
                    if let Some((d, w)) = soon.first() {
                        let when = if *d == t { "today".to_string() } else { format!("on {}", short_date(*d)) };
                        out.push((fmt_date(*d), ListedCustomer { detail: format!("{w} {when}"), ..p }));
                    }
                }
                out.sort_by(|a, b| a.0.cmp(&b.0));
            }
            ListKind::New => {
                let month_start = fmt_date(Date::from_calendar_date(t.year(), t.month(), 1).unwrap_or(t));
                for p in people {
                    if let (Some(first), _) = visits(p.id)? {
                        if first >= month_start {
                            let spent = self.customer_profile(p.id)?.spent_all;
                            out.push((first.clone(), ListedCustomer { detail: format!("First visit {}", parse_date(&first).map(display_date).unwrap_or(first)), amount: spent, ..p }));
                        }
                    }
                }
                out.sort_by(|a, b| b.0.cmp(&a.0));
            }
            ListKind::BoughtFrom => {
                let key = detail_key(&q.value);
                if key.is_empty() {
                    return invalid(format!("Choose the {}", q.detail.noun()));
                }
                let col = match q.detail {
                    crate::details::Detail::Brand => "p.brand",
                    crate::details::Detail::Item => "p.item",
                    crate::details::Detail::Model(_) => "p.model",
                    crate::details::Detail::SubItem(_) => "p.sub_item",
                    crate::details::Detail::Section => "p.department",
                    crate::details::Detail::Category => "p.category",
                    crate::details::Detail::Size => "v.size",
                    crate::details::Detail::Colour => "v.color",
                    crate::details::Detail::Other(_) => return invalid("Choose a brand, item, section, or category"),
                };
                let months = q.months.clamp(1, 60);
                let from = t.checked_sub(time::Duration::days(months * 30 + months / 2)).unwrap_or(t);
                let mut st = c.prepare(&format!(
                    "SELECT i.customer_id, {col}, l.net - COALESCE((SELECT SUM(r.net) FROM sales_return_lines r WHERE r.invoice_line_id = l.id), 0)
                     FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id JOIN variants v ON v.id = l.variant_id JOIN products p ON p.id = v.product_id
                     WHERE i.status = 'final' AND i.customer_id IS NOT NULL AND i.date >= ?1"
                ))?;
                let rows: Vec<(i64, String, i64)> = st.query_map([fmt_date(from)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
                let mut spent: HashMap<i64, i64> = HashMap::new();
                for (cid, value, net) in rows {
                    if detail_key(&value) == key {
                        *spent.entry(cid).or_default() += net;
                    }
                }
                let period = if months == 12 { "the last 12 months".to_string() } else { format!("the last {months} months") };
                for p in people {
                    if let Some(amount) = spent.get(&p.id).copied().filter(|a| *a > 0) {
                        out.push((String::new(), ListedCustomer { detail: format!("{} on {} in {period}", Paise(amount).format_inr(), q.value.trim()), amount: Paise(amount), ..p }));
                    }
                }
                out.sort_by(|a, b| b.1.amount.cmp(&a.1.amount).then(a.1.name.cmp(&b.1.name)));
            }
        }
        Ok(out.into_iter().map(|(_, l)| l).collect())
    }

    /// Makes offer reminders for the customers on a list who agreed to offers (and have a
    /// mobile and did not ask for no messages); the rest are left out. Returns the list's
    /// id, how many were added, and how many were left out. Owner only.
    pub fn make_offer_list(&mut self, owner: &User, name: &str, message: &str, customers: &[ListedCustomer]) -> StoreResult<(i64, usize, usize)> {
        require_owner(owner)?;
        let name = crate::posting::required(name, "name for this offer, like Diwali sarees")?;
        let message = crate::posting::required(message, "message")?;
        if crate::reminders::has_upi_field(&message) {
            return invalid("An offer cannot carry the UPI ID");
        }
        let ok: Vec<&ListedCustomer> = customers.iter().filter(|c| c.offer_ok()).collect();
        if ok.is_empty() {
            return invalid("Nobody on this list has agreed to offers on WhatsApp");
        }
        let left_out = customers.len() - ok.len();
        self.tx(|tx| {
            tx.execute("INSERT INTO offer_lists(name, message, created_at, created_by) VALUES (?1, ?2, ?3, ?4)", params![name, message, now_string(), owner.id])?;
            let id = tx.last_insert_rowid();
            for c in &ok {
                tx.execute("INSERT OR IGNORE INTO offer_list_customers(list_id, customer_id) VALUES (?1, ?2)", params![id, c.id])?;
            }
            audit(tx, Some(owner.id), "offers.list", "offer_list", Some(id), &format!("{name}: {} customers, {left_out} left out", ok.len()))?;
            Ok((id, ok.len(), left_out))
        })
    }

    /// Records that the owner printed or saved a customer list.
    pub fn record_list_export(&mut self, owner: &User, title: &str, count: usize, how: &str) -> StoreResult<()> {
        require_owner(owner)?;
        self.tx(|tx| audit(tx, Some(owner.id), "customers.export", "customer_list", None, &format!("{title}: {count} customers, {how}")))
    }
}
