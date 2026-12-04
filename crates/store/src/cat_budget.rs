//! Item discount budgets (PRD §12; Discount and Profit Engine PRD §9): under the whole-shop
//! budget, the owner may allow an amount of discount, a share of sales, or both, for any item
//! on the shop's Item list (every Kurti, whatever its brand). Until 2026-11-21 these were per
//! category; section and category were dropped then, and the table and names here still say
//! "category" where they mean the item. They count and carry over like the shop's budget:
//! the discount on this year's bills for the category's products, less the part on goods
//! since returned, against the same pace; a category without a budget for this year uses
//! its latest earlier one, and clearing it means none this year. Home warns at the shop
//! budget's marks, once each per category per year. Sales are never stopped.

use std::collections::BTreeMap;

use retail_domain::Paise;
use retail_domain::money::div_round;
use rusqlite::{OptionalExtension, params};
use time::Date;

use crate::budget::{BudgetStatus, DiscountBudget, year_of};
use crate::clock::{fmt_date, now_string, parse_date, today};
use crate::cuts::detail_key;
use crate::details::Detail;
use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// The most a share-of-sales budget may allow: half of sales.
const MAX_PCT_BPS: i64 = 5_000;

/// One category's budget this year and how much of it is used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryBudget {
    /// The category as the list spells it, and its key.
    pub category: String,
    pub key: String,
    /// The status, counted on the category's products only; its budget's marks are the shop
    /// budget's.
    pub status: BudgetStatus,
}

fn seen_key(year_start: Date, key: &str) -> String {
    format!("discount.category_seen.{}.{key}", fmt_date(year_start))
}

impl Store {
    /// Sets this financial year's budget for a category on the list (owner only). Both zero
    /// means none this year. Returns the category's name as the list spells it.
    pub fn set_category_budget(&mut self, owner: &User, category: &str, amount: Paise, pct_bps: i64) -> StoreResult<String> {
        require_owner(owner)?;
        let Some(name) = self.listed_value(Detail::Item, category)? else {
            return invalid(format!("'{}' is not on your list of items", category.trim()));
        };
        if amount < Paise::ZERO {
            return invalid("The budget cannot be less than zero");
        }
        if !(0..=MAX_PCT_BPS).contains(&pct_bps) {
            return invalid("Enter a share of sales between 0 and 50%, for example 5");
        }
        let (label, start, _) = year_of(self.conn(), today())?;
        let key = detail_key(&name);
        self.tx(|tx| {
            tx.execute(
                "INSERT INTO category_budgets(year_start, category, amount, pct_bps, set_at, set_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(year_start, category) DO UPDATE SET amount = excluded.amount, pct_bps = excluded.pct_bps, set_at = excluded.set_at, set_by = excluded.set_by",
                params![fmt_date(start), key, amount.0, pct_bps, now_string(), owner.id],
            )?;
            tx.execute("DELETE FROM settings WHERE key = ?1", [seen_key(start, &key)])?;
            let what = if amount.0 == 0 && pct_bps == 0 {
                "none".to_string()
            } else {
                [
                    (amount.0 > 0).then(|| amount.format_inr()),
                    (pct_bps > 0).then(|| format!("at most {}% of sales", retail_domain::gst::pct(pct_bps))),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(", ")
            };
            audit(tx, Some(owner.id), "discount_budget.category", "settings", None, &format!("{label} {name}: {what}"))
        })?;
        Ok(name)
    }

    /// The categories with a budget for the financial year holding `on` (their own, or
    /// carried over), each with its status, in the list's order of names.
    pub fn category_budgets(&self, on: Date) -> StoreResult<Vec<CategoryBudget>> {
        let c = self.conn();
        let (_, year_start, _) = year_of(c, on)?;
        // The latest row for each category up to this year.
        let mut st = c.prepare(
            "SELECT b.category, b.year_start, b.amount, b.pct_bps FROM category_budgets b
             WHERE b.year_start = (SELECT MAX(x.year_start) FROM category_budgets x WHERE x.category = b.category AND x.year_start <= ?1)",
        )?;
        let rows: Vec<(String, String, i64, i64)> = st.query_map([fmt_date(year_start)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?;
        // No category has a budget (most shops): the year's sales are not summed for nothing
        // (2026-11-28: Home took 75 ms here on a year of 20,000 bills).
        if rows.iter().all(|(_, _, amount, pct_bps)| *amount == 0 && *pct_bps == 0) {
            return Ok(Vec::new());
        }
        let shop = self.discount_budget_status(on)?;
        let names: BTreeMap<String, String> = self.detail_values(Detail::Item)?.into_iter().map(|v| (detail_key(&v.name), v.name)).collect();
        // This year's discount and sales by category, less returned pieces' shares.
        let (from, to) = (fmt_date(year_start), fmt_date(on));
        let mut given: BTreeMap<String, (i64, i64)> = BTreeMap::new();
        let mut st = c.prepare(
            "SELECT p.item, COALESCE(SUM(l.gross), 0), COALESCE(SUM(l.line_discount + l.bill_share), 0)
             FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id JOIN variants v ON v.id = l.variant_id JOIN products p ON p.id = v.product_id
             WHERE i.status = 'final' AND i.date BETWEEN ?1 AND ?2 GROUP BY p.item",
        )?;
        for row in st.query_map([&from, &to], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))? {
            let (cat, gross, disc) = row?;
            let e = given.entry(detail_key(&cat)).or_default();
            e.0 += gross;
            e.1 += disc;
        }
        let mut back: BTreeMap<String, (i64, i64)> = BTreeMap::new();
        let mut st = c.prepare(
            "SELECT p.item, l.qty, l.gross, l.line_discount + l.bill_share, rl.qty
             FROM sales_return_lines rl JOIN sales_lines l ON l.id = rl.invoice_line_id JOIN sales_invoices i ON i.id = l.invoice_id
             JOIN variants v ON v.id = l.variant_id JOIN products p ON p.id = v.product_id
             WHERE i.status = 'final' AND i.date BETWEEN ?1 AND ?2",
        )?;
        for row in st.query_map([&from, &to], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?)))? {
            let (cat, sold, gross, disc, qty) = row?;
            if sold > 0 {
                let e = back.entry(detail_key(&cat)).or_default();
                e.0 += div_round(gross as i128 * qty as i128, sold as i128);
                e.1 += div_round(disc as i128 * qty as i128, sold as i128);
            }
        }
        let mut out = Vec::new();
        for (key, from_year, amount, pct_bps) in rows {
            if amount == 0 && pct_bps == 0 {
                continue;
            }
            let (gross, disc) = given.get(&key).copied().unwrap_or_default();
            let (gross_back, disc_back) = back.get(&key).copied().unwrap_or_default();
            let from_year = parse_date(&from_year)?;
            let carried_from = if from_year != year_start { Some(year_of(c, from_year)?.0) } else { None };
            out.push(CategoryBudget {
                category: names.get(&key).cloned().unwrap_or_else(|| key.clone()),
                key,
                status: BudgetStatus {
                    budget: DiscountBudget { amount: Paise(amount), pct_bps, warn_at: shop.budget.warn_at.clone() },
                    carried_from,
                    given: Paise(disc),
                    returned: Paise(disc_back),
                    gross: Paise(gross - gross_back),
                    ..shop.clone()
                },
            });
        }
        out.sort_by(|a, b| a.category.to_lowercase().cmp(&b.category.to_lowercase()));
        Ok(out)
    }

    /// The highest mark Home has shown the owner for a category this year.
    pub fn category_mark_seen(&self, year_start: Date, key: &str) -> u8 {
        self.conn().query_row("SELECT value FROM settings WHERE key = ?1", [seen_key(year_start, key)], |r| r.get::<_, String>(0)).optional().ok().flatten().and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    /// Records that the owner has seen a category's warning at `mark` this year.
    pub fn see_category_mark(&mut self, owner: &User, year_start: Date, key: &str, mark: u8) -> StoreResult<()> {
        require_owner(owner)?;
        if mark > self.category_mark_seen(year_start, key) {
            self.set_setting(&seen_key(year_start, key), &mark.to_string())?;
        }
        Ok(())
    }
}
