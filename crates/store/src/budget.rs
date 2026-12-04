//! The yearly discount budget (PRD §12; Discount and Profit Engine PRD §9).
//!
//! The owner allows an amount of discount for a financial year, a share of sales, or both.
//! The status says how much is used (discount on this year's bills, less the part on goods
//! since returned), how much the pace expects by today, where the year ends at that pace,
//! and which of the owner's warning marks are reached. Reaching the budget never stops a
//! sale; it only makes the discount visible.

use retail_domain::Paise;
use retail_domain::money::div_round;
use rusqlite::{Connection, OptionalExtension, params};
use time::{Date, Duration, Month};

use crate::clock::{fmt_date, now_string, parse_date, today};
use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// The marks, in percent of the budget, at which Home can warn. All three are on at first.
pub const MARKS: [u8; 3] = [75, 90, 100];

/// The most a share-of-sales budget may allow: half of sales.
const MAX_PCT_BPS: i64 = 5_000;

/// Projections wait until a tenth of the year's sales are normally made (about five weeks
/// in an even year), so one early discount does not project a wild year end.
const PROJECT_FROM_BPS: i64 = 1_000;

/// What the owner allows for discounts in one financial year.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscountBudget {
    /// The most discount for the year; zero when none is set.
    pub amount: Paise,
    /// The most discount as a share of sales at listed price, in basis points (500 = 5%);
    /// zero when none is set.
    pub pct_bps: i64,
    /// The marks (from [`MARKS`]) at which Home warns, lowest first.
    pub warn_at: Vec<u8>,
}

impl Default for DiscountBudget {
    fn default() -> Self {
        DiscountBudget { amount: Paise::ZERO, pct_bps: 0, warn_at: MARKS.to_vec() }
    }
}

impl DiscountBudget {
    pub fn is_set(&self) -> bool {
        self.amount > Paise::ZERO || self.pct_bps > 0
    }
}

/// Where this financial year's discount stands against its budget on one day.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetStatus {
    /// The financial year ("2026-27"), its first and last day, and the day looked at.
    pub label: String,
    pub year_start: Date,
    pub year_end: Date,
    pub on: Date,
    pub budget: DiscountBudget,
    /// The year whose budget is used ("2025-26") when none was set for this one.
    pub carried_from: Option<String>,
    /// Discount on this year's finalized bills up to `on` (line discounts and each line's
    /// share of bill discounts, GST included), and the part of it on goods since returned.
    pub given: Paise,
    pub returned: Paise,
    /// Sales at listed price on the same bills, less the goods returned.
    pub gross: Paise,
    /// How much of a year's sales are normally made by `on`, in basis points: from last
    /// year's bills when the shop has a whole year of them, else the share of days passed.
    pub season_bps: i64,
    pub season_from_last_year: bool,
}

impl BudgetStatus {
    /// The discount that counts against the budget.
    pub fn used(&self) -> Paise {
        self.given - self.returned
    }

    /// The share of the amount used, in basis points (10 000 is all of it).
    pub fn amount_used_bps(&self) -> Option<i64> {
        (self.budget.amount > Paise::ZERO).then(|| div_round(self.used().0 as i128 * 10_000, self.budget.amount.0 as i128))
    }

    /// Discount as a share of sales at listed price so far, in basis points.
    pub fn rate_bps(&self) -> i64 {
        if self.gross.0 <= 0 { 0 } else { div_round(self.used().0 as i128 * 10_000, self.gross.0 as i128) }
    }

    /// What the share-of-sales budget allows on the sales so far.
    pub fn allowed_so_far(&self) -> Option<Paise> {
        (self.budget.pct_bps > 0).then(|| self.gross.mul_bps(self.budget.pct_bps))
    }

    /// The share of what the share-of-sales budget allows that is used, in basis points.
    pub fn pct_used_bps(&self) -> Option<i64> {
        (self.budget.pct_bps > 0).then(|| div_round(self.rate_bps() as i128 * 10_000, self.budget.pct_bps as i128))
    }

    /// The fuller of the two budgets, in basis points.
    pub fn used_bps(&self) -> Option<i64> {
        match (self.amount_used_bps(), self.pct_used_bps()) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }

    /// What is left of the amount; negative once it is passed.
    pub fn left(&self) -> Option<Paise> {
        (self.budget.amount > Paise::ZERO).then(|| self.budget.amount - self.used())
    }

    /// How much of the amount the pace expects to be used by now.
    pub fn expected(&self) -> Option<Paise> {
        (self.budget.amount > Paise::ZERO).then(|| self.budget.amount.mul_bps(self.season_bps))
    }

    /// Where the year's discount ends if it carries on at the pace so far; none until enough
    /// of the year has passed to say.
    pub fn projected(&self) -> Option<Paise> {
        (self.season_bps >= PROJECT_FROM_BPS).then(|| Paise(div_round(self.used().0 as i128 * 10_000, self.season_bps as i128)))
    }

    /// Whether the year ends over the amount at the pace so far.
    pub fn heading_over(&self) -> bool {
        matches!((self.projected(), self.budget.amount), (Some(p), a) if a > Paise::ZERO && p > a)
    }

    /// The highest of the owner's warning marks reached, or 0.
    pub fn mark(&self) -> u8 {
        let used = self.used_bps().unwrap_or(0);
        self.budget.warn_at.iter().copied().filter(|m| used >= *m as i64 * 100).max().unwrap_or(0)
    }
}

/// The financial year holding `day`: its label, first day, and last day.
pub fn year_of(conn: &Connection, day: Date) -> StoreResult<(String, Date, Date)> {
    let m: u8 = conn.query_row("SELECT fy_start_month FROM company WHERE id = 1", [], |r| r.get(0)).optional()?.unwrap_or(4);
    let month = Month::try_from(m).unwrap_or(Month::April);
    let (label, start) = retail_domain::numbering::financial_year(day, month);
    let next = Date::from_calendar_date(start.year() + 1, month, 1).expect("valid date");
    Ok((label, start, next - Duration::days(1)))
}

/// The same day a year earlier; 29 February becomes the 28th.
fn year_before(d: Date) -> Date {
    Date::from_calendar_date(d.year() - 1, d.month(), d.day())
        .or_else(|_| Date::from_calendar_date(d.year() - 1, d.month(), d.day() - 1))
        .expect("valid date")
}

fn parse_marks(text: &str) -> Vec<u8> {
    let mut v: Vec<u8> = text.split(',').filter_map(|m| m.trim().parse().ok()).filter(|m| MARKS.contains(m)).collect();
    v.sort_unstable();
    v.dedup();
    v
}

fn seen_key(year_start: Date) -> String {
    format!("discount.budget_seen.{}", fmt_date(year_start))
}

/// Sales at listed price on finalized bills in `[from, to]`, less the listed price of pieces
/// that came back in it (a returned piece is not a sale).
fn gross_between(conn: &Connection, from: Date, to: Date) -> StoreResult<Paise> {
    Ok(Paise(conn.query_row(
        "SELECT (SELECT COALESCE(SUM(l.gross), 0) FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
                 WHERE i.status = 'final' AND i.tailoring_order_id IS NULL AND i.date BETWEEN ?1 AND ?2)
              - (SELECT COALESCE(CAST(ROUND(SUM(1.0 * l.gross * rl.qty / l.qty)) AS INTEGER), 0)
                 FROM sales_return_lines rl JOIN sales_lines l ON l.id = rl.invoice_line_id JOIN sales_returns sr ON sr.id = rl.return_id
                 JOIN sales_invoices i ON i.id = l.invoice_id
                 WHERE i.tailoring_order_id IS NULL AND l.qty > 0 AND sr.date BETWEEN ?1 AND ?2)",
        [fmt_date(from), fmt_date(to)],
        |r| r.get(0),
    )?))
}

impl Store {
    /// The budget for the financial year starting `year_start`: its own, else the latest
    /// earlier year's, carried over (with that year's first day), else none.
    pub fn discount_budget(&self, year_start: Date) -> StoreResult<(DiscountBudget, Option<Date>)> {
        let row: Option<(String, i64, i64, String)> = self
            .conn()
            .query_row(
                "SELECT year_start, amount, pct_bps, warn_at FROM discount_budgets WHERE year_start <= ?1 ORDER BY year_start DESC LIMIT 1",
                [fmt_date(year_start)],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        Ok(match row {
            None => (DiscountBudget::default(), None),
            Some((from, amount, pct_bps, warn_at)) => {
                let from = parse_date(&from)?;
                (DiscountBudget { amount: Paise(amount), pct_bps, warn_at: parse_marks(&warn_at) }, (from != year_start).then_some(from))
            }
        })
    }

    /// Whether the owner has ever set a budget (or set none on purpose) for any year.
    pub fn discount_budget_ever_set(&self) -> bool {
        self.conn().query_row("SELECT EXISTS(SELECT 1 FROM discount_budgets)", [], |r| r.get(0)).unwrap_or(false)
    }

    /// Sets this financial year's budget (owner only). An empty budget means none this year,
    /// and stops an earlier year's from carrying over. Home's warnings start again from the
    /// lowest mark. Returns the year's label.
    pub fn set_discount_budget(&mut self, owner: &User, budget: &DiscountBudget) -> StoreResult<String> {
        require_owner(owner)?;
        if budget.amount < Paise::ZERO {
            return invalid("The budget cannot be less than zero");
        }
        if !(0..=MAX_PCT_BPS).contains(&budget.pct_bps) {
            return invalid("Enter a share of sales between 0 and 50%, for example 5");
        }
        if budget.warn_at.iter().any(|m| !MARKS.contains(m)) {
            return invalid("Warnings can be at 75%, 90%, or 100% of the budget");
        }
        let (label, start, _) = year_of(self.conn(), today())?;
        let mut marks = budget.warn_at.clone();
        marks.sort_unstable();
        marks.dedup();
        let marks = marks.iter().map(u8::to_string).collect::<Vec<_>>().join(",");
        self.tx(|tx| {
            tx.execute(
                "INSERT INTO discount_budgets(year_start, amount, pct_bps, warn_at, set_at, set_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(year_start) DO UPDATE SET amount = excluded.amount, pct_bps = excluded.pct_bps, warn_at = excluded.warn_at, set_at = excluded.set_at, set_by = excluded.set_by",
                params![fmt_date(start), budget.amount.0, budget.pct_bps, marks, now_string(), owner.id],
            )?;
            tx.execute("DELETE FROM settings WHERE key = ?1", [seen_key(start)])?;
            let amount = if budget.amount > Paise::ZERO { budget.amount.format_inr() } else { "no amount".into() };
            let share = if budget.pct_bps > 0 { format!("at most {}% of sales", retail_domain::gst::pct(budget.pct_bps)) } else { "no share of sales".into() };
            let warn = if marks.is_empty() { "no warnings".to_string() } else { format!("warnings at {}%", marks.replace(',', "%, ")) };
            audit(tx, Some(owner.id), "discount_budget.set", "settings", None, &format!("{label}: {amount}, {share}, {warn}"))
        })?;
        Ok(label)
    }

    /// Whether the financial year holding `on` has a discount budget: quick, where the status
    /// sums the year's sales.
    pub fn discount_budget_set(&self, on: Date) -> StoreResult<bool> {
        let (_, year_start, _) = year_of(self.conn(), on)?;
        Ok(self.discount_budget(year_start)?.0.is_set())
    }

    /// The financial year holding `on`, its budget, and its discount up to `on`.
    pub fn discount_budget_status(&self, on: Date) -> StoreResult<BudgetStatus> {
        let c = self.conn();
        let (label, year_start, year_end) = year_of(c, on)?;
        let (budget, carried) = self.discount_budget(year_start)?;
        let carried_from = match carried {
            Some(d) => Some(year_of(c, d)?.0),
            None => None,
        };
        let (from, to) = (fmt_date(year_start), fmt_date(on));
        let (gross, given): (i64, i64) = c.query_row(
            "SELECT COALESCE(SUM(l.gross), 0), COALESCE(SUM(l.line_discount + l.bill_share), 0)
             FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
             WHERE i.status = 'final' AND i.tailoring_order_id IS NULL AND i.date BETWEEN ?1 AND ?2",
            [&from, &to],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        // Each returned piece takes back its line's share of the discount and of the sale.
        let mut st = c.prepare(
            "SELECT l.qty, l.gross, l.line_discount + l.bill_share, rl.qty
             FROM sales_return_lines rl JOIN sales_lines l ON l.id = rl.invoice_line_id JOIN sales_invoices i ON i.id = l.invoice_id
             WHERE i.status = 'final' AND i.date BETWEEN ?1 AND ?2",
        )?;
        let back: Vec<(i64, i64, i64, i64)> = st.query_map([&from, &to], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?;
        let (mut returned, mut gross_back) = (0i64, 0i64);
        for (sold, line_gross, line_disc, qty) in back {
            if sold > 0 {
                returned += div_round(line_disc as i128 * qty as i128, sold as i128);
                gross_back += div_round(line_gross as i128 * qty as i128, sold as i128);
            }
        }
        let (season_bps, season_from_last_year) = self.season_share(year_start, year_end, on)?;
        Ok(BudgetStatus {
            label,
            year_start,
            year_end,
            on,
            budget,
            carried_from,
            given: Paise(given),
            returned: Paise(returned),
            gross: Paise(gross - gross_back),
            season_bps,
            season_from_last_year,
        })
    }

    /// How much of a year's sales are normally made by `on`. With bills from the whole of
    /// last year (the first within its first month), the share last year's sales had reached
    /// by the same day; otherwise the share of the year's days passed.
    fn season_share(&self, year_start: Date, year_end: Date, on: Date) -> StoreResult<(i64, bool)> {
        let c = self.conn();
        let last_start = year_before(year_start);
        let first: Option<String> = c.query_row("SELECT MIN(date) FROM sales_invoices WHERE status = 'final'", [], |r| r.get(0))?;
        let whole_year = first.and_then(|d| parse_date(&d).ok()).is_some_and(|d| d <= last_start + Duration::days(31));
        if whole_year {
            let whole = gross_between(c, last_start, year_start - Duration::days(1))?;
            let part = gross_between(c, last_start, year_before(on))?;
            if whole > Paise::ZERO && part > Paise::ZERO {
                return Ok((div_round(part.0 as i128 * 10_000, whole.0 as i128).min(10_000), true));
            }
        }
        let days = (year_end - year_start).whole_days() + 1;
        let passed = ((on - year_start).whole_days() + 1).clamp(0, days);
        Ok((div_round(passed as i128 * 10_000, days as i128), false))
    }

    /// The highest mark Home has already shown the owner this year.
    pub fn budget_mark_seen(&self, year_start: Date) -> u8 {
        self.setting(&seen_key(year_start)).ok().flatten().and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    /// Records that the owner has seen the warning at `mark` this year, so Home shows the
    /// next mark only (owner only).
    pub fn see_budget_mark(&mut self, owner: &User, year_start: Date, mark: u8) -> StoreResult<()> {
        require_owner(owner)?;
        if mark > self.budget_mark_seen(year_start) {
            self.set_setting(&seen_key(year_start), &mark.to_string())?;
        }
        Ok(())
    }
}
