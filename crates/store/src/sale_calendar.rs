//! The year's sales (Promotion PRD §11.3): every sale on the financial year's days, the sales
//! that share items on the same days (only one of them goes on each piece at the counter),
//! and a sale that is over planned again from today's stock and costs rather than copied
//! blindly.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension};
use time::{Date, Duration};

use crate::budget::year_of;
use crate::campaigns::{Campaign, SaleItem, SaleOff, SaleScope, SaleState, SaleTerms, in_scope, load_campaign};
use crate::clock::parse_date;
use crate::{Store, StoreResult, invalid};

/// Another sale on some of the same sizes and colours on some of the same days.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleOverlap {
    pub id: i64,
    pub name: String,
    /// Its days, as it ran or will run (an early end counts).
    pub starts: Date,
    pub ends: Date,
    /// Sizes and colours in both.
    pub shared: i64,
    /// It is a combo, whose sets take their pieces before any other sale.
    pub combo: bool,
}

/// One sale on the calendar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarSale {
    pub sale: Campaign,
    /// The last day it ran or will run: the day it was ended, if that came first.
    pub last_day: Date,
    pub overlaps: Vec<SaleOverlap>,
}

/// The sales of one financial year, earliest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleCalendar {
    /// "2026-27".
    pub label: String,
    pub starts: Date,
    pub ends: Date,
    pub sales: Vec<CalendarSale>,
}

/// The day a sale was ended early, if it was.
fn ended_on(conn: &Connection, id: i64) -> StoreResult<Option<Date>> {
    let at: Option<String> = conn
        .query_row("SELECT MAX(substr(at, 1, 10)) FROM audit_events WHERE action = 'sale_campaign.end' AND entity = 'sales_campaign' AND entity_id = ?1", [id], |r| r.get(0))
        .optional()?
        .flatten();
    Ok(at.as_deref().map(parse_date).transpose()?)
}

fn last_day(conn: &Connection, c: &Campaign) -> StoreResult<Date> {
    Ok(match ended_on(conn, c.id)? {
        Some(d) if c.state == SaleState::Over => d.min(c.terms.ends).max(c.terms.starts),
        _ => c.terms.ends,
    })
}

fn ids(conn: &Connection, scope: &SaleScope) -> StoreResult<HashSet<i64>> {
    Ok(in_scope(conn, scope)?.into_iter().map(|(id, _, _)| id).collect())
}

/// The sales among `others` on some of the same days as `starts..=ends` and some of `mine`.
fn overlapping(mine: &HashSet<i64>, starts: Date, ends: Date, others: &[(Campaign, Date, HashSet<i64>)]) -> Vec<SaleOverlap> {
    others
        .iter()
        .filter(|(o, last, _)| o.terms.starts <= ends && starts <= *last)
        .filter_map(|(o, last, theirs)| {
            let shared = mine.intersection(theirs).count() as i64;
            (shared > 0).then(|| SaleOverlap { id: o.id, name: o.terms.name.clone(), starts: o.terms.starts, ends: *last, shared, combo: matches!(o.terms.off, SaleOff::Combo(_)) })
        })
        .collect()
}

impl Store {
    /// The sales not over yet, other than `except`, that would be on some of the same items
    /// on some of the same days as the sale planned in `t`.
    pub fn sale_overlaps(&self, t: &SaleTerms, except: Option<i64>) -> StoreResult<Vec<SaleOverlap>> {
        let c = self.conn();
        let mut others = Vec::new();
        for s in self.sale_campaigns()? {
            if s.state == SaleState::Over || Some(s.id) == except {
                continue;
            }
            let theirs = ids(c, &s.terms.scope)?;
            others.push((s.clone(), s.terms.ends, theirs));
        }
        let mut out = overlapping(&ids(c, &t.scope)?, t.starts, t.ends, &others);
        out.sort_by_key(|o| (o.starts, o.id));
        Ok(out)
    }

    /// The sales on any day of the financial year that `day` is in, earliest first, each
    /// with the others it shares items and days with.
    pub fn sale_calendar(&self, day: Date) -> StoreResult<SaleCalendar> {
        let c = self.conn();
        let (label, starts, ends) = year_of(c, day)?;
        let mut sales = Vec::new();
        for s in self.sale_campaigns()? {
            let last = last_day(c, &s)?;
            if s.terms.starts <= ends && last >= starts {
                let theirs = ids(c, &s.terms.scope)?;
                sales.push((s, last, theirs));
            }
        }
        sales.sort_by_key(|(s, _, _)| (s.terms.starts, s.id));
        let out = sales
            .iter()
            .map(|(s, last, mine)| {
                let others: Vec<(Campaign, Date, HashSet<i64>)> = sales.iter().filter(|(o, _, _)| o.id != s.id).cloned().collect();
                CalendarSale { sale: s.clone(), last_day: *last, overlaps: overlapping(mine, s.terms.starts, *last, &others) }
            })
            .collect();
        Ok(SaleCalendar { label, starts, ends, sales: out })
    }

    /// The financial years to show on the calendar: from the year of the first sale to this
    /// year or the year of the last one, whichever is later, as (label, first day), latest
    /// first. Only this year when there are no sales.
    pub fn sale_years(&self, today: Date) -> StoreResult<Vec<(String, Date)>> {
        let c = self.conn();
        let (first, last): (Option<String>, Option<String>) = c.query_row(
            "SELECT MIN(v.starts_on), MAX(v.ends_on) FROM sales_campaigns s JOIN campaign_versions v ON v.campaign_id = s.id AND v.version = s.version",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let first = first.as_deref().map(parse_date).transpose()?.unwrap_or(today).min(today);
        let last = last.as_deref().map(parse_date).transpose()?.unwrap_or(today).max(today);
        let mut out = Vec::new();
        let mut day = first;
        while day <= last {
            let (label, start, end) = year_of(c, day)?;
            out.push((label, start));
            day = end + Duration::days(1);
        }
        out.reverse();
        Ok(out)
    }

    /// A sale planned again from `starts` (Promotion PRD §11.3): its name and terms, as many
    /// days as before, and its review day as far in; a sale on chosen items keeps those still
    /// in the shop, each suggested again from today's cost at its old most (a share that no
    /// longer keeps it at its safe price leaves it out). The owner checks and approves it as
    /// a new sale.
    pub fn sale_again(&self, id: i64, starts: Date) -> StoreResult<SaleTerms> {
        let old = load_campaign(self.conn(), id)?;
        let mut t = old.terms.clone();
        t.starts = starts;
        t.ends = starts + (old.terms.ends - old.terms.starts);
        t.review = old.terms.review.map(|r| starts + (r - old.terms.starts));
        if let (SaleScope::Items(_), SaleOff::Percent(most)) = (&old.terms.scope, old.terms.off) {
            let items: Vec<SaleItem> = self.clearance_for_sale(id, most)?.into_iter().filter(|i| i.off_bps > 0).map(|i| SaleItem { variant_id: i.variant_id, off_bps: i.off_bps }).collect();
            if items.is_empty() {
                return invalid("None of this sale's items are in the shop now at a price that keeps them at their safe price");
            }
            t.scope = SaleScope::Items(items);
        }
        Ok(t)
    }
}
