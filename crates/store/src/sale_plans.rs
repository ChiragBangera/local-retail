//! The year's sales, continued (Promotion PRD §11.3; built 2026-11-21): sale templates kept
//! apart from sales, the owner's festival days on the calendar, and the planned budgets of the
//! year's sales.
//!
//! - A template keeps a sale's terms (how much off, on what, the conditions, how many days,
//!   the review, a vendor's part, the budget) under the sale's name, never its prices or
//!   costs. Starting a sale from it plans a new sale from the day chosen, checked against
//!   today's stock and costs as any other (§11.3 "without copying old prices/costs blindly").
//!   Combos and clearance sales have Run again… instead (their parts and items change).
//!   Saving one with the same name replaces it.
//! - Festival days are the owner's (none at first): a name and a day, or the same date every
//!   year (an anniversary). Festivals that move (Diwali, Onam) are added for each year.
//! - Each sale may carry a planned budget; the year's planned budgets and what the sales have
//!   given away so far are added up for the calendar, beside the year's discount budget.

use retail_domain::Paise;
use rusqlite::{OptionalExtension, params};
use time::{Date, Duration, Month};

use crate::campaigns::{SaleOff, SalePlan, SaleScope, SaleTerms, VendorShare};
use crate::clock::{fmt_date, now_string, parse_date};
use crate::cuts::detail_key;
use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

/// A sale template as kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleTemplate {
    pub id: i64,
    pub name: String,
    /// Its terms from `today` (the days only show how long it runs).
    pub terms: SaleTerms,
}

/// A festival or anniversary on the calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Festival {
    pub id: i64,
    pub name: String,
    pub day: Date,
    pub every_year: bool,
}

/// The year's planned budgets (Promotion PRD §11.3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlannedBudgets {
    /// Sales in the year with a budget, what they plan to give away, and what they have given.
    pub sales: i64,
    pub planned: Paise,
    pub used: Paise,
}

fn tidy(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The same month and day in `year` (29 February is 28 February in other years).
fn in_year(d: Date, year: i32) -> Date {
    Date::from_calendar_date(year, d.month(), d.day()).or_else(|_| Date::from_calendar_date(year, Month::February, 28)).unwrap_or(d)
}

impl Store {
    /// Keeps a sale's terms as a template under its name (owner only). Returns its id.
    pub fn save_sale_template(&mut self, owner: &User, t: &SaleTerms) -> StoreResult<i64> {
        require_owner(owner)?;
        let name = tidy(&t.name);
        if name.is_empty() {
            return invalid("Give the sale a name to keep it as a template");
        }
        let (scope_kind, scope_value) = match &t.scope {
            SaleScope::All => ("all", String::new()),
            SaleScope::Item(v) => ("item", detail_key(v)),
            SaleScope::Brand(v) => ("brand", detail_key(v)),
            _ => return invalid("Combos and clearance sales are planned again with Run again…, not kept as templates"),
        };
        let (off_kind, off_value) = match t.off {
            SaleOff::Percent(b) => ("percent", b),
            SaleOff::Amount(p) => ("amount", p.0),
            SaleOff::Free(y) => ("free", y),
            SaleOff::Combo(_) => return invalid("Combos are planned again with Run again…"),
        };
        let days = (t.ends - t.starts).whole_days() + 1;
        let review_after = t.review.map(|r| (r - t.starts).whole_days());
        self.tx(|tx| {
            tx.execute(
                "INSERT INTO sale_templates(name, key, off_kind, off_value, scope_kind, scope_value, stack, min_pieces, min_spend, days, review_after, vendor_id, vendor_share_bps, vendor_cap, budget, created_at, created_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
                 ON CONFLICT(key) DO UPDATE SET name = excluded.name, off_kind = excluded.off_kind, off_value = excluded.off_value, scope_kind = excluded.scope_kind,
                   scope_value = excluded.scope_value, stack = excluded.stack, min_pieces = excluded.min_pieces, min_spend = excluded.min_spend, days = excluded.days,
                   review_after = excluded.review_after, vendor_id = excluded.vendor_id, vendor_share_bps = excluded.vendor_share_bps, vendor_cap = excluded.vendor_cap,
                   budget = excluded.budget, created_at = excluded.created_at, created_by = excluded.created_by",
                params![
                    name,
                    detail_key(&name),
                    off_kind,
                    off_value,
                    scope_kind,
                    scope_value,
                    t.stack,
                    t.min_pieces.max(1),
                    t.min_spend.0.max(0),
                    days.max(1),
                    review_after,
                    t.plan.vendor.map(|v| v.vendor_id),
                    t.plan.vendor.map(|v| v.share_bps).unwrap_or(0),
                    t.plan.vendor.map(|v| v.cap.0).unwrap_or(0),
                    t.plan.budget.0.max(0),
                    now_string(),
                    owner.id
                ],
            )?;
            let id: i64 = tx.query_row("SELECT id FROM sale_templates WHERE key = ?1", [detail_key(&name)], |r| r.get(0))?;
            audit(tx, Some(owner.id), "save_sale_template", "sale_template", Some(id), &name)?;
            Ok(id)
        })
    }

    /// The templates, by name, each as terms from `starts`.
    pub fn sale_templates(&self, starts: Date) -> StoreResult<Vec<SaleTemplate>> {
        let c = self.conn();
        let mut st = c.prepare(
            "SELECT t.id, t.name, t.off_kind, t.off_value, t.scope_kind, t.scope_value, t.stack, t.min_pieces, t.min_spend, t.days, t.review_after, t.vendor_id, t.vendor_share_bps, t.vendor_cap, t.budget,
                    COALESCE((SELECT name FROM detail_values WHERE detail = CASE t.scope_kind WHEN 'item' THEN 'item' ELSE 'brand' END AND key = t.scope_value), t.scope_value)
             FROM sale_templates t ORDER BY t.name",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, bool>(6)?,
                (r.get::<_, i64>(7)?, r.get::<_, i64>(8)?, r.get::<_, i64>(9)?, r.get::<_, Option<i64>>(10)?),
                (r.get::<_, Option<i64>>(11)?, r.get::<_, i64>(12)?, r.get::<_, i64>(13)?, r.get::<_, i64>(14)?),
                r.get::<_, String>(15)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name, off_kind, off_value, scope_kind, stack, (min_pieces, min_spend, days, review_after), (vendor_id, share, cap, budget), scope_name) = row?;
            let off = match off_kind.as_str() {
                "percent" => SaleOff::Percent(off_value),
                "free" => SaleOff::Free(off_value),
                _ => SaleOff::Amount(Paise(off_value)),
            };
            let scope = match scope_kind.as_str() {
                "item" => SaleScope::Item(scope_name),
                "brand" => SaleScope::Brand(scope_name),
                _ => SaleScope::All,
            };
            let vendor = vendor_id.filter(|_| share > 0).map(|vendor_id| VendorShare { vendor_id, share_bps: share, cap: Paise(cap) });
            let terms = SaleTerms {
                name: name.clone(),
                starts,
                ends: starts + Duration::days(days - 1),
                off,
                scope,
                stack,
                review: review_after.map(|n| starts + Duration::days(n)),
                min_pieces,
                min_spend: Paise(min_spend),
                plan: SalePlan { vendor, budget: Paise(budget), ..Default::default() },
            };
            out.push(SaleTemplate { id, name, terms });
        }
        Ok(out)
    }

    /// Removes a template (owner only); sales started from it are not touched.
    pub fn remove_sale_template(&mut self, owner: &User, id: i64) -> StoreResult<()> {
        require_owner(owner)?;
        self.tx(|tx| {
            if tx.execute("DELETE FROM sale_templates WHERE id = ?1", [id])? == 0 {
                return Err(StoreError::NotFound("Template".into()));
            }
            audit(tx, Some(owner.id), "remove_sale_template", "sale_template", Some(id), "")
        })
    }

    /// Adds a festival or anniversary for the calendar (owner only).
    pub fn add_festival(&mut self, owner: &User, name: &str, day: Date, every_year: bool) -> StoreResult<i64> {
        require_owner(owner)?;
        let name = tidy(name);
        if name.chars().count() < 2 || name.chars().count() > 40 {
            return invalid("Name the festival in 2 to 40 letters, for example Onam");
        }
        self.tx(|tx| {
            let clash: Option<i64> = tx.query_row("SELECT id FROM festival_days WHERE lower(name) = lower(?1) AND day = ?2", params![name, fmt_date(day)], |r| r.get(0)).optional()?;
            if clash.is_some() {
                return invalid(format!("{name} on that day is already on the calendar"));
            }
            tx.execute("INSERT INTO festival_days(name, day, every_year, created_at, created_by) VALUES (?1, ?2, ?3, ?4, ?5)", params![name, fmt_date(day), every_year, now_string(), owner.id])?;
            let id = tx.last_insert_rowid();
            audit(tx, Some(owner.id), "add_festival", "festival", Some(id), &name)?;
            Ok(id)
        })
    }

    /// Takes a festival off the calendar (owner only).
    pub fn remove_festival(&mut self, owner: &User, id: i64) -> StoreResult<()> {
        require_owner(owner)?;
        self.tx(|tx| {
            if tx.execute("DELETE FROM festival_days WHERE id = ?1", [id])? == 0 {
                return Err(StoreError::NotFound("Festival".into()));
            }
            audit(tx, Some(owner.id), "remove_festival", "festival", Some(id), "")
        })
    }

    /// The festivals as kept, by day.
    pub fn festivals(&self) -> StoreResult<Vec<Festival>> {
        let mut st = self.conn().prepare("SELECT id, name, day, every_year FROM festival_days ORDER BY day, id")?;
        let rows: Vec<(i64, String, String, bool)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?;
        rows.into_iter().map(|(id, name, day, every_year)| Ok(Festival { id, name, day: parse_date(&day)?, every_year })).collect()
    }

    /// The festivals falling between `from` and `to`, an every-year one on its date in each
    /// year, by day.
    pub fn festivals_between(&self, from: Date, to: Date) -> StoreResult<Vec<Festival>> {
        let mut out = Vec::new();
        for f in self.festivals()? {
            if f.every_year {
                for year in from.year()..=to.year() {
                    let d = in_year(f.day, year);
                    if d >= from && d <= to && d >= f.day {
                        out.push(Festival { day: d, ..f.clone() });
                    }
                }
            } else if f.day >= from && f.day <= to {
                out.push(f);
            }
        }
        out.sort_by_key(|f| (f.day, f.id));
        Ok(out)
    }

    /// The next festival from `day` within 120 days, for a festival sale to aim at.
    pub fn next_festival(&self, day: Date) -> StoreResult<Option<Festival>> {
        Ok(self.festivals_between(day, day + Duration::days(120))?.into_iter().next())
    }

    /// The planned budgets of the sales on any day of the financial year `day` is in, and
    /// what those sales have given away so far.
    pub fn planned_budgets(&self, day: Date) -> StoreResult<PlannedBudgets> {
        let cal = self.sale_calendar(day)?;
        let mut out = PlannedBudgets::default();
        for s in cal.sales {
            if s.sale.terms.plan.budget.0 > 0 {
                out.sales += 1;
                out.planned += s.sale.terms.plan.budget;
                out.used += self.sale_results(s.sale.id)?.sale_off;
            }
        }
        Ok(out)
    }
}
