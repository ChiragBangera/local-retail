//! Settings → Sales for customers (scheduled sales, Promotion PRD §5.1, §13–§15), and
//! clearing old stock from Reports → Stock → Slow stock in the same dialog (Promotion PRD
//! §5.7, §11.1–§11.2).

use std::cell::RefCell;
use std::collections::HashSet;

use retail_domain::Paise;
use retail_store::campaigns::{ClearanceItem, Cleared, SaleItem, SaleOff, SaleScope, SaleState, SaleTerms};
use retail_store::clock::{display_date, parse_date, today};

use retail_store::details::Detail;
use slint::{ComponentHandle, Model};

use crate::{CalMonth, CalRow, ClearRow, Promo, SaleRow, Shared, fmt};

/// What a sale can be on: everything, an item, or a brand (section and category were dropped
/// on 2026-11-21; sales made before on them still apply, but are not changed, only ended).
const SCOPES: [Option<Detail>; 3] = [None, Some(Detail::Item), Some(Detail::Brand)];

/// Where the items to clear come from: Slow stock as the report shows it, or a clearance
/// sale being changed.
#[derive(Default, Clone)]
enum Source {
    #[default]
    None,
    Slow { days: i64, within: retail_store::cuts::Only },
    Sale(i64),
    /// A third or fewer of a product's sizes left (Promotion PRD §5.7, §8).
    Broken,
    /// Back on sale as seconds, and pieces still held as damaged.
    Seconds,
}

/// The new clearance's source as the dialog's switch shows it.
fn source_index(s: &Source) -> i32 {
    match s {
        Source::Broken => 1,
        Source::Seconds => 2,
        _ => 0,
    }
}

/// The items in the dialog and the ones the owner unticked (by product).
#[derive(Default)]
struct Clearing {
    source: Source,
    items: Vec<ClearanceItem>,
    unticked: HashSet<i64>,
}

thread_local! {
    static CLEAR: RefCell<Clearing> = RefCell::new(Clearing::default());
}

/// The suggested most off for a new clearance sale; the owner changes it.
const FIRST_MOST: &str = "20";

/// "1 of 6 pieces sold or gone, ₹1,100 of ₹5,100 at cost (21% cleared)".
pub(crate) fn cleared_words(c: &Cleared) -> String {
    let unit = |q: retail_domain::Qty| if q.milli() % 1000 == 0 { fmt::plural(q.milli() / 1000, "piece", "pieces") } else { format!("{q} m") };
    let gone = c.start_qty - c.left_qty;
    let gone = if gone.is_positive() { gone } else { retail_domain::Qty::ZERO };
    format!(
        "{} of {} gone, {} of {} at cost ({}% cleared); {} left",
        if gone.milli() % 1000 == 0 { (gone.milli() / 1000).to_string() } else { format!("{gone} m") },
        unit(c.start_qty),
        (c.start_value - c.left_value).max(Paise::ZERO).format_inr(),
        c.start_value.format_inr(),
        c.cleared_bps() / 100,
        unit(c.left_qty)
    )
}

pub fn refresh(ctx: &Shared) {
    let store = ctx.store.borrow();
    let rows = store
        .sale_campaigns()
        .unwrap_or_default()
        .into_iter()
        .map(|c| {
            let r = store.sale_results(c.id).unwrap_or_default();
            let results = if r.bills == 0 {
                String::new()
            } else {
                format!(
                    "{} on {}: {} off for the sale, sold for {} before GST, {} gross profit after it{}.",
                    fmt::plural(r.pieces.milli() / 1000, "piece", "pieces"),
                    fmt::plural(r.bills, "bill", "bills"),
                    r.sale_off.format_inr(),
                    r.taxable.format_inr(),
                    r.profit().format_inr(),
                    if r.returned.is_positive() { format!("; {} came back", r.returned) } else { String::new() }
                )
            };
            let results = match store.clearance_progress(c.id).ok().flatten() {
                Some(p) => format!("{results}{}Old stock: {}.", if results.is_empty() { "" } else { " " }, cleared_words(&p)),
                None => results,
            };
            // The owner's call once it is over (Promotion PRD §17.2).
            let results = match store.sale_review(c.id).ok().and_then(|r| r.verdict.map(|v| (v, r.note))) {
                Some((v, note)) => format!("{results}{}Your call: {}{}", if results.is_empty() { "" } else { " " }, v.label(), if note.is_empty() { ".".to_string() } else { format!(": {note}") }),
                None => results,
            };
            // A vendor paying part (Promotion PRD §6, §9): what they owe and what is claimed.
            let funding = store.sale_funding(c.id).ok().flatten();
            let funding_words = funding
                .as_ref()
                .map(|f| {
                    let cap = if f.cap.0 > 0 { format!(" up to {}", fmt::money_short(f.cap)) } else { String::new() };
                    format!("{} pays {} of the discount{cap}: {} so far, {} claimed.", f.vendor, retail_domain::gst::pct(f.share_bps) + "%", fmt::money_short(f.owed), fmt::money_short(f.claimed))
                })
                .unwrap_or_default();
            let results = if funding_words.is_empty() { results } else if results.is_empty() { funding_words } else { format!("{results} {funding_words}") };
            let to_claim = funding.as_ref().map(|f| f.to_claim()).unwrap_or_default();
            // Its planned budget (Promotion PRD §11.3): a warning once it is passed.
            let over_budget = c.terms.plan.budget.0 > 0 && r.sale_off > c.terms.plan.budget;
            let results = if c.terms.plan.budget.0 > 0 {
                let b = format!(
                    "Budget {}: {} given{}.",
                    fmt::money_short(c.terms.plan.budget),
                    fmt::money_short(r.sale_off),
                    if over_budget { format!(", {} over", fmt::money_short(r.sale_off - c.terms.plan.budget)) } else { String::new() }
                );
                if results.is_empty() { b } else { format!("{results} {b}") }
            } else {
                results
            };
            let due = c.review_due();
            let kind = match c.state {
                _ if due => "warning",
                SaleState::Live if over_budget => "warning",
                SaleState::Live => "success",
                SaleState::Scheduled => "info",
                SaleState::Paused => "warning",
                SaleState::Over => "",
            };
            let version = match c.version {
                1 => String::new(),
                2 => " · changed once".to_string(),
                v => format!(" · changed {} times", v - 1),
            };
            let review = match c.terms.review {
                Some(r) if c.state != SaleState::Over && c.reviewed_on.is_none_or(|d| d < r) => format!(" · review on {}", display_date(r)),
                _ => String::new(),
            };
            SaleRow {
                id: c.id as i32,
                title: c.terms.name.clone().into(),
                sub: format!("{}{review}{version} · approved by {}{}", c.words, c.approved_by, if c.terms.plan.note.is_empty() { String::new() } else { format!(" · Notes: {}", c.terms.plan.note) }).into(),
                results: results.into(),
                state: if due {
                    "Time to review"
                } else if over_budget && c.state == SaleState::Live {
                    "Over its budget"
                } else {
                    c.state.label()
                }
                .into(),
                kind: kind.into(),
                can_pause: matches!(c.state, SaleState::Live | SaleState::Paused),
                paused: c.state == SaleState::Paused,
                can_end: c.state != SaleState::Over,
                // A combo is changed by ending it and planning a new one.
                // A sale on a section or category (made before they were dropped) is ended and
                // planned again on an item instead.
                can_change: c.state != SaleState::Over && !matches!(c.terms.off, SaleOff::Combo(_)) && !matches!(c.terms.scope, SaleScope::Section(_) | SaleScope::Category(_)),
                review: due,
                can_review: c.state == SaleState::Over,
                can_claim: to_claim.0 > 0,
                claim_text: format!("Claim {}", fmt::money_short(to_claim)).into(),
            }
        })
        .collect();
    ctx.ui().global::<Promo>().set_rows(fmt::model(rows));
    calendar(ctx);
}

thread_local! {
    /// The first day of the financial year the calendar shows; None for this year.
    static CAL_YEAR: std::cell::Cell<Option<time::Date>> = const { std::cell::Cell::new(None) };
}

/// "21 Nov" (the year is the calendar's).
fn day_month(d: time::Date) -> String {
    display_date(d)[..6].to_string()
}

/// "Same days as the Raymond week on 2 sizes and colours": each other sale with some of the
/// same items on some of the same days.
pub(crate) fn clash_words(o: &[retail_store::sale_calendar::SaleOverlap]) -> String {
    let each: Vec<String> = o.iter().map(|o| format!("{} ({}, {})", o.name, if o.starts == o.ends { display_date(o.starts) } else { format!("{} to {}", day_month(o.starts), display_date(o.ends)) }, fmt::plural(o.shared, "size or colour", "sizes and colours"))).collect();
    format!("Same items on the same days as {}", each.join(" and "))
}

/// The year's sales (Promotion PRD §11.3): each sale's days as a bar across the financial year.
pub fn calendar(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let store = ctx.store.borrow();
    let years = store.sale_years(today()).unwrap_or_default();
    let this = years.iter().position(|(_, start)| *start <= today()).unwrap_or(0);
    let chosen = CAL_YEAR.with(|c| c.get()).and_then(|d| years.iter().position(|(_, start)| *start == d)).unwrap_or(this);
    p.set_cal_years(fmt::strings(years.iter().map(|(l, _)| format!("FY {l}"))));
    p.set_cal_year(chosen as i32);
    let day = years.get(chosen).map(|(_, start)| *start).unwrap_or_else(today);
    let Ok(cal) = store.sale_calendar(day) else { return };
    let days = ((cal.ends - cal.starts).whole_days() + 1).max(1) as f32;
    let at = |d: time::Date| ((d - cal.starts).whole_days() as f32 / days).clamp(0.0, 1.0);
    let mut months = Vec::new();
    let mut m = cal.starts;
    while m <= cal.ends {
        months.push(CalMonth { label: display_date(m)[3..6].to_string().into(), at: at(m) });
        m = m.checked_add(time::Duration::days(32)).map(|x| x.replace_day(1).unwrap_or(x)).unwrap_or(cal.ends + time::Duration::days(1));
    }
    p.set_cal_months(fmt::model(months));
    let t = today();
    p.set_cal_today(if cal.starts <= t && t <= cal.ends { at(t) + 0.5 / days } else { -1.0 });
    let rows: Vec<CalRow> = cal
        .sales
        .iter()
        .map(|x| {
            let s = &x.sale;
            let span = if s.terms.starts == x.last_day { display_date(s.terms.starts) } else { format!("{} to {}", day_month(s.terms.starts), display_date(x.last_day)) };
            let review = s.terms.review.filter(|r| *r >= cal.starts && *r <= cal.ends && *r <= x.last_day);
            let sub = match review {
                Some(r) => format!("{} · {span} · review on {}", s.state.label(), day_month(r)),
                None => format!("{} · {span}", s.state.label()),
            };
            CalRow {
                title: s.terms.name.clone().into(),
                sub: sub.into(),
                clash: if x.overlaps.is_empty() { "".into() } else { clash_words(&x.overlaps).into() },
                from: at(s.terms.starts.max(cal.starts)),
                to: at(x.last_day.min(cal.ends)) + 1.0 / days,
                review: review.map(|r| at(r) + 0.5 / days).unwrap_or(-1.0),
                kind: match s.state {
                    SaleState::Live => "success",
                    SaleState::Scheduled => "info",
                    SaleState::Paused => "warning",
                    SaleState::Over => "",
                }
                .into(),
            }
        })
        .collect();
    let sales_shown = !rows.is_empty();
    // The owner's festivals (Promotion PRD §11.3), in day order among the sales.
    let mut rows = rows;
    let mut starts: Vec<time::Date> = cal.sales.iter().map(|x| x.sale.terms.starts).collect();
    for fest in store.festivals_between(cal.starts, cal.ends).unwrap_or_default() {
        let at_row = starts.iter().position(|d| *d > fest.day).unwrap_or(starts.len());
        starts.insert(at_row, fest.day);
        rows.insert(
            at_row,
            CalRow {
                title: fest.name.clone().into(),
                sub: format!("{} · {}", if fest.every_year { "Every year" } else { "Festival" }, display_date(fest.day)).into(),
                clash: "".into(),
                from: at(fest.day),
                to: at(fest.day) + 1.0 / days,
                review: -1.0,
                kind: "festival".into(),
            },
        );
    }
    // The year's planned budgets beside the year's discount budget.
    let planned = store.planned_budgets(day).unwrap_or_default();
    let budgets = if planned.sales > 0 {
        let year = store.discount_budget(cal.starts).ok().map(|(b, _)| b).filter(|b| b.amount.0 > 0).map(|b| format!(" Your discount budget for the year: {}.", fmt::money_short(b.amount))).unwrap_or_default();
        format!(
            " Planned for {}: {} to give away, {} given so far.{year}",
            fmt::plural(planned.sales, "sale", "sales"),
            fmt::money_short(planned.planned),
            fmt::money_short(planned.used)
        )
    } else {
        String::new()
    };
    p.set_cal_note(
        if !sales_shown {
            format!("No sales in the financial year {} yet; festival days are marked.{budgets}", cal.label)
        } else {
            format!("Each sale's days in the financial year {}, with a ring on its review day, festivals marked, and a blue line at today. Where two sales have the same items on the same days, a piece gets only one of them: a combo first, then the one giving it more off.{budgets}", cal.label)
        }
        .into(),
    );
    p.set_cal_rows(fmt::model(rows));
}

fn scope_values(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let names: Vec<String> = match SCOPES[p.get_scope_kind().clamp(0, 2) as usize].clone() {
        Some(d) => ctx.store.borrow().detail_values(d).map(|v| v.into_iter().map(|x| x.name).collect()).unwrap_or_default(),
        None => vec![],
    };
    p.set_scope_values(fmt::strings(names));
    p.set_scope_value(0);
}

thread_local! {
    /// The vendors in the sale dialog's menu (after "No vendor"), and the notes the sale being
    /// changed keeps (only Plan a combo shows them).
    static VENDORS: RefCell<Vec<i64>> = const { RefCell::new(Vec::new()) };
    static KEEP_NOTE: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Fills the dialog's vendor row (Promotion PRD §6, §9) from a plan: none for a new sale.
fn load_plan(ctx: &Shared, plan: &retail_store::campaigns::SalePlan) {
    let vendors: Vec<(i64, String)> = ctx.store.borrow().vendors("").unwrap_or_default().into_iter().map(|v| (v.id, v.name)).collect();
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let mut names = vec!["No vendor".to_string()];
    names.extend(vendors.iter().map(|v| v.1.clone()));
    p.set_vendor_names(fmt::strings(names));
    let at = plan.vendor.and_then(|v| vendors.iter().position(|x| x.0 == v.vendor_id)).map(|i| i as i32 + 1).unwrap_or(0);
    p.set_vendor_index(at);
    p.set_vendor_share(plan.vendor.map(|v| retail_domain::gst::pct(v.share_bps)).unwrap_or_else(|| "50".into()).into());
    p.set_vendor_cap(plan.vendor.filter(|v| v.cap.0 > 0).map(|v| v.cap.to_plain().trim_end_matches(".00").to_string()).unwrap_or_default().into());
    p.set_step_on(plan.step.map(|x| display_date(x.from)).unwrap_or_default().into());
    p.set_step_most(plan.step.map(|x| retail_domain::gst::pct(x.most_bps)).unwrap_or_default().into());
    p.set_stop_reorder(false);
    p.set_keep_template(false);
    p.set_budget(if plan.budget.0 > 0 { plan.budget.to_plain().trim_end_matches(".00").to_string().into() } else { "".into() });
    VENDORS.with(|x| *x.borrow_mut() = vendors.into_iter().map(|v| v.0).collect());
    KEEP_NOTE.with(|x| *x.borrow_mut() = plan.note.clone());
}

/// The plan as typed: the vendor's part, if one is picked.
fn plan_typed(p: &Promo) -> Result<retail_store::campaigns::SalePlan, String> {
    let note = KEEP_NOTE.with(|x| x.borrow().clone());
    let at = p.get_vendor_index();
    let vendor_id = if at > 0 { VENDORS.with(|x| x.borrow().get(at as usize - 1).copied()) } else { None };
    // A clearance sale going deeper later (Promotion PRD §11.2): both fields or neither.
    let step = if p.get_clearing() {
        let (on, most) = (p.get_step_on(), p.get_step_most());
        let (on, most) = (on.trim(), most.trim().trim_end_matches('%').trim());
        match (on.is_empty(), most.is_empty()) {
            (true, true) => None,
            (false, false) => {
                let from = parse_date(on).map_err(|e| e.to_string())?;
                let most_bps = Paise::parse(most).map_err(|_| format!("Then at most: '{most}' is not a number"))?.0;
                Some(retail_store::campaigns::MarkdownStep { from, most_bps })
            }
            _ => return Err("To go deeper later, type both the day and the most off then".into()),
        }
    } else {
        None
    };
    let stop_reorder = p.get_clearing() && p.get_stop_reorder();
    let budget = p.get_budget();
    let budget = budget.trim().replace(',', "");
    let budget = if budget.is_empty() { Paise::ZERO } else { Paise::parse(&budget).map_err(|_| format!("Plan to give away: '{budget}' is not an amount"))? };
    let Some(vendor_id) = vendor_id else { return Ok(retail_store::campaigns::SalePlan { note, vendor: None, step, stop_reorder, budget }) };
    let share = p.get_vendor_share();
    let share = share.trim().trim_end_matches('%').trim();
    let share_bps = Paise::parse(share).map_err(|_| format!("The vendor's share: '{share}' is not a number"))?.0;
    let cap = p.get_vendor_cap();
    let cap = cap.trim().replace(',', "");
    let cap = if cap.is_empty() { Paise::ZERO } else { Paise::parse(&cap).map_err(|_| format!("Up to: '{cap}' is not an amount"))? };
    Ok(retail_store::campaigns::SalePlan { note, vendor: Some(retail_store::campaigns::VendorShare { vendor_id, share_bps, cap }), step, stop_reorder, budget })
}

/// The most off typed for a clearance sale, in basis points, or what to correct.
fn most_bps(p: &Promo) -> Result<i64, String> {
    let v = p.get_most();
    let v = v.trim().trim_end_matches('%').trim();
    if v.is_empty() {
        return Err("Type the most off any item may have, such as 20".into());
    }
    let bps = Paise::parse(v).map_err(|_| format!("'{v}' is not a number"))?.0;
    if !(100..=9_000).contains(&bps) {
        return Err("The most off is between 1% and 90%".into());
    }
    Ok(bps)
}

/// The sizes and colours ticked, each at its suggested share.
fn ticked() -> Vec<SaleItem> {
    CLEAR.with(|c| {
        let c = c.borrow();
        c.items.iter().filter(|i| i.off_bps > 0 && !c.unticked.contains(&i.product_id)).map(|i| SaleItem { variant_id: i.variant_id, off_bps: i.off_bps }).collect()
    })
}

/// The terms typed in the dialog, or what to correct.
pub(crate) fn terms(p: &Promo) -> Result<SaleTerms, String> {
    let starts = parse_date(&p.get_starts()).map_err(|e| e.to_string())?;
    let ends = parse_date(&p.get_ends()).map_err(|e| e.to_string())?;
    if p.get_clearing() {
        let review = p.get_review();
        let review = if review.trim().is_empty() { None } else { Some(parse_date(&review).map_err(|e| e.to_string())?) };
        return Ok(SaleTerms { name: p.get_name().trim().to_string(), starts, ends, off: SaleOff::Percent(most_bps(p)?), scope: SaleScope::Items(ticked()), stack: p.get_stack(), review, min_pieces: 1, min_spend: retail_domain::Paise::ZERO, plan: plan_typed(p)? });
    }
    let v = p.get_off_value();
    let v = v.trim().trim_end_matches('%').replace(',', "");
    if v.is_empty() {
        return Err(if p.get_off_kind() == 2 { "Type how many to buy, for example 2".into() } else { "Type how much off".into() });
    }
    let amount = Paise::parse(v.trim()).map_err(|_| format!("'{}' is not a number", v.trim()))?;
    // Buy X get Y free: X to buy and Y free make groups of X + Y.
    let pieces = |s: &str, what: &str| -> Result<i64, String> { s.trim().parse::<i64>().map_err(|_| format!("{what}: '{}' is not a number of pieces", s.trim())) };
    let (off, free_group) = match p.get_off_kind() {
        0 => (SaleOff::Percent(amount.0), None),
        1 => (SaleOff::Amount(amount), None),
        _ => {
            let buy = pieces(&v, "Buy")?;
            let typed = p.get_free_pieces();
            let free = pieces(if typed.trim().is_empty() { "1" } else { typed.as_str() }, "Get free")?;
            (SaleOff::Free(free), Some(buy + free))
        }
    };
    let value = p.get_scope_values().row_data(p.get_scope_value().max(0) as usize).map(|x| x.to_string()).unwrap_or_default();
    let scope = match p.get_scope_kind() {
        1 => SaleScope::Item(value),
        2 => SaleScope::Brand(value),
        _ => SaleScope::All,
    };
    if !matches!(scope, SaleScope::All) && p.get_scope_values().row_count() == 0 {
        return Err("Nothing is on that list yet (Products → Lists)".into());
    }
    // A sale changed here keeps the review day it had; one run again keeps it as far in.
    let review = ctx_review(p.get_change_id());
    // Multi-buy: empty or 1 is every piece.
    let min = p.get_min_pieces();
    let min_pieces = match free_group {
        Some(group) => group,
        None if min.trim().is_empty() => 1,
        None => min.trim().parse::<i64>().map_err(|_| format!("Buy at least: '{}' is not a number of pieces", min.trim()))?,
    };
    // Spend threshold: empty is any amount.
    let spend = p.get_min_spend();
    let spend = spend.trim().replace(',', "");
    let min_spend = if spend.is_empty() { Paise::ZERO } else { Paise::parse(&spend).map_err(|_| format!("When the bill reaches: '{spend}' is not an amount"))? };
    Ok(SaleTerms { name: p.get_name().trim().to_string(), starts, ends, off, scope, stack: p.get_stack(), review, min_pieces, min_spend, plan: plan_typed(p)? })
}

/// Checks the sale as typed and says what it covers and what it leaves out.
pub fn check(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    p.set_error("".into());
    let t = match terms(&p) {
        Ok(t) => t,
        Err(_) => {
            p.set_check("".into());
            return;
        }
    };
    if t.name.is_empty() {
        p.set_check("".into());
        return;
    }
    if matches!(&t.scope, SaleScope::Items(items) if items.is_empty()) {
        p.set_check_kind("warning".into());
        p.set_check("Nothing is ticked: tick the items to put in the sale.".into());
        return;
    }
    match ctx.store.borrow().check_sale(&t) {
        Ok(c) => {
            let mut text = if c.pieces.is_positive() {
                format!(
                    "In the sale now: {} in stock worth {} at listed prices ({} at cost). If all of it sold in the sale, {} off.",
                    fmt::plural(c.pieces.milli() / 1000, "piece", "pieces"),
                    c.listed.format_inr(),
                    c.at_cost.format_inr(),
                    c.off_if_all_sold.format_inr()
                )
            } else {
                "Nothing in stock is in this sale now.".to_string()
            };
            if !c.below_safe.is_empty() {
                let some: Vec<String> = c.below_safe.iter().take(3).map(|(n, _, each, safe)| format!("{n} at {} (safe price {})", each.format_inr(), safe.format_inr())).collect();
                let more = if c.below_safe.len() > 3 { format!(" and {} more", c.below_safe.len() - 3) } else { String::new() };
                text.push_str(&format!(" Left out, as the sale price would be below the safe price: {}{more}.", some.join(", ")));
            }
            if !c.no_cost.is_empty() {
                text.push_str(&format!(" Left out with no cost known: {}.", fmt::plural(c.no_cost.len() as i64, "item", "items")));
            }
            if p.get_clearing() {
                let held = CLEAR.with(|c| {
                    let c = c.borrow();
                    let mut ids: Vec<i64> = c.items.iter().filter(|i| i.off_bps == 0 || c.unticked.contains(&i.product_id)).map(|i| i.product_id).collect();
                    ids.sort_unstable();
                    ids.dedup();
                    ids.len() as i64
                });
                if held > 0 {
                    text.push_str(&format!(" At full price for now: {}.", fmt::plural(held, "item", "items")));
                }
            }
            let over_budget = t.plan.budget.0 > 0 && c.off_if_all_sold > t.plan.budget;
            if over_budget {
                text.push_str(&format!(" That is more than its budget of {}: the sale goes on past it, and its row says when it does.", t.plan.budget.format_inr()));
            }
            if let Some(st) = t.plan.step {
                text.push_str(&format!(
                    " From {}: {} deeper, up to {}%; if all of it sold then, {} off.",
                    display_date(st.from),
                    fmt::plural(c.step_deeper, "size or colour goes", "sizes and colours go"),
                    retail_domain::gst::pct(st.most_bps),
                    c.step_off_if_all_sold.format_inr()
                ));
            }
            // Another sale on the same items and days (Promotion PRD §11.3): only one goes on a piece.
            let except = (p.get_change_id() > 0).then(|| p.get_change_id() as i64);
            let clash = ctx.store.borrow().sale_overlaps(&t, except).unwrap_or_default();
            if !clash.is_empty() {
                text.push_str(&format!(" {}: each piece gets only one sale, {}.", clash_words(&clash), if clash.iter().any(|o| o.combo) { "a combo's sets first, then the one giving it more off" } else { "the one giving it more off" }));
            }
            p.set_check_kind(if c.below_safe.is_empty() && c.no_cost.is_empty() && clash.is_empty() && !over_budget { "success" } else { "warning" }.into());
            p.set_check(text.into());
        }
        Err(e) => {
            p.set_check("".into());
            p.set_error(e.to_string().into());
        }
    }
}

pub fn open_plan(ctx: &Shared) {
    REVIEW.with(|r| *r.borrow_mut() = None);
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    p.set_clearing(false);
    p.set_change_id(0);
    p.set_progress("".into());
    p.set_review("".into());
    p.set_name("".into());
    p.set_starts(display_date(today()).into());
    p.set_ends(display_date(today() + time::Duration::days(6)).into());
    p.set_off_kind(0);
    p.set_off_value("".into());
    p.set_min_pieces("".into());
    p.set_min_spend("".into());
    p.set_free_pieces("1".into());
    p.set_scope_kind(1);
    scope_values(ctx);
    p.set_stack(false);
    load_plan(ctx, &Default::default());
    p.set_check("".into());
    p.set_error("".into());
    p.set_open(true);
}

fn approve(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let Some(owner) = ctx.user().filter(|u| u.is_owner()) else { return p.set_error("Only the owner can approve a sale".into()) };
    let t = match terms(&p) {
        Ok(t) => t,
        Err(e) => return p.set_error(e.into()),
    };
    let change = p.get_change_id() as i64;
    let result = if change > 0 { ctx.store.borrow_mut().change_sale(&owner, change, &t).map(|_| change) } else { ctx.store.borrow_mut().approve_sale(&owner, &t) };
    match result {
        Ok(id) => {
            p.set_open(false);
            if change == 0 && p.get_keep_template() && !p.get_clearing() {
                let kept = ctx.store.borrow_mut().save_sale_template(&owner, &t);
                if let Err(e) = kept {
                    ctx.error(&e);
                }
            }
            let words = ctx.store.borrow().sale_campaign(id).map(|c| c.words).unwrap_or_default();
            let place = if ctx.ui().global::<crate::App>().get_page() == "offers" { "" } else { " It is on Offers." };
            ctx.toast(format!("{} {}: {words}.{place}", t.name, if change > 0 { "changed" } else { "approved" }), "success");
            refresh(ctx);
        }
        Err(e) => p.set_error(e.to_string().into()),
    }
}

fn show_festivals(ctx: &Shared) {
    let rows = ctx
        .store
        .borrow()
        .festivals()
        .unwrap_or_default()
        .into_iter()
        .map(|f| crate::ListRow { id: f.id as i32, title: f.name.into(), sub: if f.every_year { format!("{} every year", &display_date(f.day)[..6]) } else { display_date(f.day) }.into(), ..Default::default() })
        .collect();
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    p.set_fest_rows(fmt::model(rows));
    p.set_fest_error("".into());
}

/// Opens Festival dates (Promotion PRD §11.3).
pub fn open_festivals(ctx: &Shared) {
    show_festivals(ctx);
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    p.set_fest_name("".into());
    p.set_fest_day("".into());
    p.set_fest_every(false);
    p.set_fest_open(true);
}

/// Claims the vendor's part of a sale (owner only): taken off what the shop owes them.
pub fn claim(ctx: &Shared, id: i64) {
    let Some(owner) = ctx.user().filter(|u| u.is_owner()) else { return ctx.toast("Only the owner can claim from a vendor", "danger") };
    let amount = ctx.store.borrow().sale_funding(id).ok().flatten().map(|f| (f.vendor.clone(), f.to_claim()));
    let r = ctx.store.borrow_mut().claim_sale_funding(&owner, id, "");
    match (r, amount) {
        (Ok(number), Some((vendor, amount))) => {
            ctx.toast(format!("Claimed {} from {vendor} ({number}): taken off what you owe them. It is on their statement.", fmt::money_short(amount)), "success");
            refresh(ctx);
        }
        (Err(e), _) => ctx.error(&e),
        _ => {}
    }
}

/// The review day of the sale being changed, kept when its other terms change.
fn ctx_review(id: i32) -> Option<time::Date> {
    REVIEW.with(|r| r.borrow().filter(|(i, _)| *i == id).and_then(|(_, d)| d))
}

thread_local! {
    static REVIEW: RefCell<Option<(i32, Option<time::Date>)>> = const { RefCell::new(None) };
}

/// The items (products) in the list, biggest value at cost first: the rows' order.
fn product_order(c: &Clearing) -> Vec<i64> {
    let mut order: Vec<i64> = Vec::new();
    for i in &c.items {
        if !order.contains(&i.product_id) {
            order.push(i.product_id);
        }
    }
    let value = |pid: i64| c.items.iter().filter(|i| i.product_id == pid).map(|i| i.value).sum::<Paise>();
    order.sort_by_key(|pid| std::cmp::Reverse(value(*pid)));
    order
}

/// One row per item (its sizes and colours together), biggest value first.
fn clear_rows(ctx: &Shared) {
    let rows = CLEAR.with(|c| {
        let c = c.borrow();
        product_order(&c)
            .into_iter()
            .map(|pid| {
                let parts: Vec<&ClearanceItem> = c.items.iter().filter(|i| i.product_id == pid).collect();
                let first = parts[0];
                let qty = |i: &ClearanceItem| if i.metres { format!("{} m", i.qty) } else { i.qty.to_string() };
                let sizes: Vec<String> = parts
                    .iter()
                    .map(|i| {
                        let label = [i.size.as_str(), i.color.as_str()].into_iter().filter(|x| !x.trim().is_empty()).collect::<Vec<_>>().join(" ");
                        if label.is_empty() { if i.metres { qty(i) } else { fmt::plural(i.qty.milli() / 1000, "piece", "pieces") } } else { format!("{label} ×{}", qty(i)) }
                    })
                    .collect();
                let days = parts.iter().map(|i| i.days_unsold).min().unwrap_or(0);
                let age = if parts.iter().all(|i| i.never_sold) { format!("never sold, in the shop {days} days") } else { format!("no sale in {days} days") };
                let mut sub = format!("{} · {age} · {} at cost", sizes.join(", "), parts.iter().map(|i| i.value).sum::<Paise>().format_inr());
                let offs: Vec<i64> = parts.iter().filter(|i| i.off_bps > 0).map(|i| i.off_bps).collect();
                let held: Vec<&&ClearanceItem> = parts.iter().filter(|i| i.off_bps == 0).collect();
                if !held.is_empty() {
                    if offs.is_empty() {
                        sub.push_str(&format!(". {}", held[0].hold));
                    } else {
                        let which: Vec<String> = held.iter().map(|i| [i.size.as_str(), i.color.as_str()].join(" ").trim().to_string()).collect();
                        sub.push_str(&format!(". {} at full price: {}", which.join(", "), held[0].hold.to_lowercase()));
                    }
                }
                let off = match (offs.iter().min(), offs.iter().max()) {
                    (Some(lo), Some(hi)) if lo == hi => {
                        let each: Vec<Paise> = parts.iter().filter(|i| i.off_bps > 0).map(|i| i.sale_price).collect();
                        let same = each.iter().all(|e| *e == each[0]);
                        if same { format!("{}% off, {} each", lo / 100, each[0].format_inr()) } else { format!("{}% off", lo / 100) }
                    }
                    (Some(lo), Some(hi)) => format!("{}–{}% off", lo / 100, hi / 100),
                    _ => "Full price for now".to_string(),
                };
                ClearRow { title: fmt::item_name(&first.name, &first.brand).into(), sub: sub.into(), off: off.into(), ticked: !offs.is_empty() && !c.unticked.contains(&pid), held: offs.is_empty() }
            })
            .collect::<Vec<_>>()
    });
    ctx.ui().global::<Promo>().set_clear_rows(fmt::model(rows));
}

/// Suggests each item's share again at the most typed, from Slow stock or the sale changed.
fn load_items(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let most = match most_bps(&p) {
        Ok(m) => m,
        Err(e) => {
            p.set_check("".into());
            return p.set_error(e.into());
        }
    };
    p.set_error("".into());
    let source = CLEAR.with(|c| c.borrow().source.clone());
    let items = {
        let store = ctx.store.borrow();
        match &source {
            Source::Slow { days, within } => store.clearance_candidates(today(), *days, within, most),
            Source::Sale(id) => store.clearance_for_sale(*id, most),
            Source::Broken => store.broken_size_candidates(today(), most),
            Source::Seconds => store.seconds_candidates(today(), most),
            Source::None => Ok(vec![]),
        }
    };
    match items {
        Ok(items) => CLEAR.with(|c| c.borrow_mut().items = items),
        Err(e) => p.set_error(e.to_string().into()),
    }
    clear_rows(ctx);
    check(ctx);
}

/// The new clearance's candidates: no sale in 90 days (or as Slow stock showed them), broken
/// sizes, or seconds and damaged stock.
pub fn set_source(ctx: &Shared, i: i32) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let (source, note) = match i {
        1 => (Source::Broken, "Products with a third or fewer of their sizes and colours left, biggest value first. Each gets the most off up to this that keeps it at or above its safe price; untick any to keep at full price.".to_string()),
        2 => (Source::Seconds, "Pieces back on sale as seconds, and pieces still held as damaged (put those back on sale as seconds first). Each gets the most off up to this that keeps it at or above its safe price.".to_string()),
        _ => (Source::Slow { days: 90, within: Default::default() }, "Items with no sale in 90 days, biggest value first. Each gets the most off up to this that keeps it at or above its safe price; untick any to keep at full price.".to_string()),
    };
    // Slow stock as the report showed it stays as it was.
    let keep = CLEAR.with(|c| matches!(c.borrow().source, Source::Slow { .. }) && i == 0);
    if !keep {
        CLEAR.with(|c| *c.borrow_mut() = Clearing { source, ..Default::default() });
        p.set_clear_note(note.into());
    }
    p.set_clear_source(source_index(&CLEAR.with(|c| c.borrow().source.clone())));
    load_items(ctx);
}

/// Reports → Stock → Slow stock → Plan a clearance sale…: the slow items as the report shows
/// them (its days, and one group's items when a group is open), all ticked but those better
/// not discounted yet.
pub fn open_clearance(ctx: &Shared) {
    if !ctx.is_owner() {
        return ctx.toast("Only the owner can plan a sale", "danger");
    }
    let spec = crate::admin::screen_spec(ctx);
    let days = crate::admin::slow_days(spec.slow);
    open_clearance_for(ctx, days, spec.kept_title().map(|group| (spec.only(), group)));
}

/// Plan a clearance sale on items with no sale in `days` days, or only one group's (with its
/// title), as Slow stock shows them; Start from a goal uses it with 90 days and every item.
pub fn open_clearance_for(ctx: &Shared, days: i64, within: Option<(retail_store::cuts::Only, String)>) {
    if !ctx.is_owner() {
        return ctx.toast("Only the owner can plan a sale", "danger");
    }
    let (within, group) = match within {
        Some((w, g)) => (w, g),
        None => (Default::default(), String::new()),
    };
    CLEAR.with(|c| *c.borrow_mut() = Clearing { source: Source::Slow { days, within }, ..Default::default() });
    REVIEW.with(|r| *r.borrow_mut() = None);
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    p.set_clearing(true);
    p.set_change_id(0);
    p.set_progress("".into());
    p.set_name("Clearance sale".into());
    p.set_starts(display_date(today()).into());
    p.set_ends(display_date(today() + time::Duration::days(29)).into());
    p.set_review(display_date(today() + time::Duration::days(14)).into());
    p.set_most(FIRST_MOST.into());
    p.set_off_kind(0);
    p.set_stack(false);
    let from = if group.is_empty() { String::new() } else { format!(" in {group}") };
    load_plan(ctx, &Default::default());
    p.set_clear_source(0);
    p.set_clear_new(true);
    p.set_clear_note(format!("Items{from} with no sale in {days} days, biggest value first. Each gets the most off up to this that keeps it at or above its safe price; untick any to keep at full price.").into());
    p.set_check("".into());
    p.set_error("".into());
    load_items(ctx);
    p.set_open(true);
}

/// Change… on a sale: its terms to change as a new version. A clearance sale lists its items
/// still in the shop, suggested again, with what it has cleared so far (Promotion PRD §11.2).
pub fn open_change(ctx: &Shared, id: i64) {
    let Ok(c) = ctx.store.borrow().sale_campaign(id) else { return };
    let progress = ctx.store.borrow().clearance_progress(id).ok().flatten();
    let progress = match &progress {
        Some(g) => format!("Since it began: {}. Below are its items still in the shop, suggested again. Raise At most to go deeper.", cleared_words(g)),
        None => String::new(),
    };
    open_terms(ctx, id, &c, progress, false);
}

/// Opens the sale dialog on terms from a template (Promotion PRD §11.3), as a new sale.
pub fn open_from_terms(ctx: &Shared, t: &SaleTerms, note: String) {
    if !ctx.is_owner() {
        return ctx.toast("Only the owner can plan a sale", "danger");
    }
    let c = retail_store::campaigns::Campaign { id: 0, version: 0, terms: t.clone(), words: String::new(), state: SaleState::Scheduled, approved_by: String::new(), reviewed_on: None };
    open_terms(ctx, 0, &c, note, true);
}

/// Run again… on a sale that is over (Promotion PRD §11.3): its terms as a new sale from
/// today, as many days as before, with today's stock and costs checked again; a clearance
/// sale lists its items still in the shop. A combo opens in Plan a combo.
pub fn open_again(ctx: &Shared, id: i64) {
    if !ctx.is_owner() {
        return ctx.toast("Only the owner can plan a sale", "danger");
    }
    let store = ctx.store.borrow();
    let (Ok(old), again) = (store.sale_campaign(id), store.sale_again(id, today())) else { return };
    let verdict = store.sale_review(id).ok().and_then(|r| r.verdict.map(|v| (v, r.note)));
    drop(store);
    let t = match again {
        Ok(t) => t,
        Err(e) => return ctx.error(&e),
    };
    let mut note = format!("Planned again from the {} ({}). Today's stock and costs are checked again; change the days if you need to.", old.terms.name, old.words);
    if let Some((v, n)) = verdict {
        note.push_str(&format!(" Last time you said: {}{}.", v.label(), if n.is_empty() { String::new() } else { format!(" ({n})") }));
    }
    if let (SaleScope::Combo(parts), SaleOff::Combo(price)) = (&t.scope, t.off) {
        crate::combo_plan::plan_parts(ctx, parts, price.to_plain().trim_end_matches(".00"));
        let ui = ctx.ui();
        let p = ui.global::<Promo>();
        p.set_cb_set_note(t.plan.note.clone().into());
        p.set_cb_name(t.name.clone().into());
        p.set_cb_starts(display_date(t.starts).into());
        p.set_cb_ends(display_date(t.ends).into());
        p.set_cb_stack(t.stack);
        p.set_cb_note(note.into());
        crate::combo_plan::refresh(ctx);
        return;
    }
    let c = retail_store::campaigns::Campaign { terms: t, ..old };
    open_terms(ctx, id, &c, note, true);
}

/// Opens the sale dialog on `c`'s terms: to change sale `id` as a new version, or (`again`)
/// to approve them as a new sale.
fn open_terms(ctx: &Shared, id: i64, c: &retail_store::campaigns::Campaign, progress: String, again: bool) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let change = if again { 0 } else { id as i32 };
    p.set_change_id(change);
    REVIEW.with(|r| *r.borrow_mut() = Some((change, c.terms.review)));
    p.set_name(c.terms.name.clone().into());
    p.set_starts(display_date(c.terms.starts).into());
    p.set_ends(display_date(c.terms.ends).into());
    p.set_stack(c.terms.stack);
    p.set_min_pieces(if c.terms.min_pieces > 1 { c.terms.min_pieces.to_string().into() } else { "".into() });
    p.set_min_spend(if c.terms.min_spend.0 > 0 { c.terms.min_spend.to_plain().trim_end_matches(".00").to_string().into() } else { "".into() });
    p.set_check("".into());
    p.set_error("".into());
    p.set_progress(progress.into());
    load_plan(ctx, &c.terms.plan);
    if let SaleScope::Items(_) = &c.terms.scope {
        CLEAR.with(|x| *x.borrow_mut() = Clearing { source: Source::Sale(id), ..Default::default() });
        p.set_clearing(true);
        p.set_clear_new(false);
        let most = match c.terms.off {
            SaleOff::Percent(b) => b,
            SaleOff::Amount(_) | SaleOff::Free(_) | SaleOff::Combo(_) => 2_000,
        };
        p.set_most(retail_domain::gst::pct(most).into());
        // At the review, the next one in two weeks (if the sale lasts that long).
        let next = match c.terms.review {
            Some(_) if c.review_due() => Some(today() + time::Duration::days(14)).filter(|d| *d <= c.terms.ends),
            None if again => Some(c.terms.starts + time::Duration::days(14)).filter(|d| *d <= c.terms.ends),
            other => other,
        };
        p.set_review(next.map(display_date).unwrap_or_default().into());
        p.set_clear_note("Each item gets the most off up to this that keeps it at or above its safe price; untick any to take it out of the sale.".into());
        load_items(ctx);
    } else {
        p.set_clearing(false);
        p.set_review("".into());
        let (kind, value) = match c.terms.off {
            SaleOff::Percent(b) => (0, retail_domain::gst::pct(b)),
            SaleOff::Amount(a) => (1, a.to_plain().trim_end_matches(".00").to_string()),
            SaleOff::Free(y) => (2, (c.terms.min_pieces - y).to_string()),
            // Combos are not changed here (no Change… on them).
            SaleOff::Combo(p) => (1, p.to_plain()),
        };
        p.set_off_kind(kind);
        p.set_off_value(value.into());
        p.set_free_pieces(match c.terms.off {
            SaleOff::Free(y) => y.to_string().into(),
            _ => "1".into(),
        });
        let (k, key) = match &c.terms.scope {
            SaleScope::Item(v) => (1, v.clone()),
            SaleScope::Brand(v) => (2, v.clone()),
            _ => (0, String::new()),
        };
        p.set_scope_kind(k);
        scope_values(ctx);
        let values = p.get_scope_values();
        let at = (0..values.row_count()).find(|i| values.row_data(*i).is_some_and(|x| retail_store::cuts::detail_key(&x) == retail_store::cuts::detail_key(&key))).unwrap_or(0);
        p.set_scope_value(at as i32);
        check(ctx);
    }
    p.set_open(true);
}

pub fn wire(ctx: &Shared) {
    ctx.on_page("offers", refresh);
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let c = ctx.clone();
    p.on_plan(move || open_plan(&c));
    let c = ctx.clone();
    p.on_changed(move || check(&c));
    let c = ctx.clone();
    p.on_scope_changed(move || {
        scope_values(&c);
        check(&c);
    });
    let c = ctx.clone();
    p.on_approve(move || approve(&c));
    let c = ctx.clone();
    p.on_plan_clearance(move || open_clearance(&c));
    let c = ctx.clone();
    p.on_most_changed(move || load_items(&c));
    let c = ctx.clone();
    p.on_clear_source_changed(move |i| set_source(&c, i));
    let c = ctx.clone();
    p.on_toggle_item(move |i| {
        let pid = CLEAR.with(|x| product_order(&x.borrow()).get(i.max(0) as usize).copied());
        if let Some(pid) = pid {
            CLEAR.with(|x| {
                let mut x = x.borrow_mut();
                if !x.unticked.remove(&pid) {
                    x.unticked.insert(pid);
                }
            });
        }
        clear_rows(&c);
        check(&c);
    });
    let c = ctx.clone();
    p.on_change(move |id| open_change(&c, id as i64));
    let c = ctx.clone();
    p.on_claim(move |id| claim(&c, id as i64));
    let c = ctx.clone();
    p.on_open_festivals(move || open_festivals(&c));
    let c = ctx.clone();
    p.on_fest_add(move || {
        let ui = c.ui();
        let p = ui.global::<Promo>();
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return p.set_fest_error("Only the owner can change festival dates".into()) };
        let day = match parse_date(&p.get_fest_day()) {
            Ok(d) => d,
            Err(_) => return p.set_fest_error("Type the day like 26-08-2027".into()),
        };
        let r = c.store.borrow_mut().add_festival(&owner, &p.get_fest_name(), day, p.get_fest_every());
        match r {
            Ok(_) => {
                p.set_fest_name("".into());
                p.set_fest_day("".into());
                p.set_fest_every(false);
                show_festivals(&c);
                refresh(&c);
            }
            Err(e) => p.set_fest_error(e.to_string().into()),
        }
    });
    let c = ctx.clone();
    p.on_fest_remove(move |id| {
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return };
        if let Err(e) = c.store.borrow_mut().remove_festival(&owner, id as i64) {
            c.ui().global::<Promo>().set_fest_error(e.to_string().into());
        }
        show_festivals(&c);
        refresh(&c);
    });
    let c = ctx.clone();
    p.on_open_review(move |id| open_review(&c, id as i64));
    let c = ctx.clone();
    p.on_again(move |id| open_again(&c, id as i64));
    let c = ctx.clone();
    p.on_cal_year_changed(move || {
        let start = c.store.borrow().sale_years(today()).ok().and_then(|y| y.get(c.ui().global::<Promo>().get_cal_year().max(0) as usize).map(|(_, d)| *d));
        CAL_YEAR.with(|x| x.set(start));
        calendar(&c);
    });
    let c = ctx.clone();
    p.on_rv_save(move || save_review(&c));
    let c = ctx.clone();
    p.on_keep(move |id| {
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return };
        let r = c.store.borrow_mut().keep_sale(&owner, id as i64);
        match r {
            Ok(()) => {
                let ends = c.store.borrow().sale_campaign(id as i64).map(|s| display_date(s.terms.ends)).unwrap_or_default();
                c.toast(format!("Kept as it is. It ends on {ends}"), "success");
            }
            Err(e) => c.error(&e),
        }
        refresh(&c);
    });
    let c = ctx.clone();
    p.on_pause(move |id, paused| {
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return };
        let r = c.store.borrow_mut().pause_sale(&owner, id as i64, paused);
        match r {
            Ok(()) => c.toast(if paused { "Sale paused: it stops at the counter now" } else { "Sale on again" }, "success"),
            Err(e) => c.error(&e),
        }
        refresh(&c);
    });
    let c = ctx.clone();
    p.on_end(move |id| {
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return };
        let r = c.store.borrow_mut().end_sale(&owner, id as i64);
        match r {
            Ok(()) => c.toast("Sale ended. Bills already made keep it", "success"),
            Err(e) => c.error(&e),
        }
        refresh(&c);
    });
}

thread_local! {
    /// The sale the end-of-sale review shows.
    static REVIEWED: std::cell::Cell<i64> = const { std::cell::Cell::new(0) };
}

/// The end-of-sale review (Promotion PRD §17.2): how it went, each item sold, returned, and
/// left in the shop, and the owner's call on it.
pub fn open_review(ctx: &Shared, id: i64) {
    let store = ctx.store.borrow();
    let (Ok(sale), Ok(r)) = (store.sale_campaign(id), store.sale_review(id)) else { return };
    drop(store);
    REVIEWED.with(|x| x.set(id));
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let res = &r.results;
    p.set_rv_title(format!("{}: how it went", sale.terms.name).into());
    p.set_rv_summary(if res.bills == 0 {
        format!("{}. Nothing sold in it.", sale.words).into()
    } else {
        format!(
            "{}. {} on {}, {} off from the sale, {} before GST, gross profit {}{}.",
            sale.words,
            fmt::plural(res.pieces.milli() / 1000, "piece", "pieces"),
            fmt::plural(res.bills, "bill", "bills"),
            res.sale_off.format_inr(),
            res.taxable.format_inr(),
            res.profit().format_inr(),
            if res.returned.is_zero() { String::new() } else { format!("; {} came back", res.returned) }
        )
        .into()
    });
    p.set_rv_items(fmt::model(
        r.items
            .iter()
            .map(|i| crate::ListRow {
                id: i.variant_id as i32,
                title: i.name.clone().into(),
                sub: if i.returned.is_zero() { "".into() } else { format!("{} came back", i.returned).into() },
                a: format!("{} sold", i.sold).into(),
                b: format!("{} left", i.left).into(),
                c: "".into(),
                kind: if i.sold.is_zero() { "warning".into() } else { "".into() },
                tag: if i.sold.is_zero() { "Still unsold".into() } else { "".into() },
                bar: 0.0,
                ..Default::default()
            })
            .collect(),
    ));
    p.set_rv_verdict(r.verdict.and_then(|v| retail_store::campaigns::SaleVerdict::ALL.iter().position(|x| *x == v)).map(|i| i as i32).unwrap_or(-1));
    p.set_rv_verdicts(fmt::strings(retail_store::campaigns::SaleVerdict::ALL.iter().map(|v| v.label().to_string())));
    p.set_rv_note(r.note.into());
    p.set_rv_error("".into());
    p.set_rv_open(true);
}

fn save_review(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let Some(verdict) = usize::try_from(p.get_rv_verdict()).ok().and_then(|i| retail_store::campaigns::SaleVerdict::ALL.get(i).copied()) else {
        return p.set_rv_error("Choose: run it again, change it next time, or do not repeat".into());
    };
    let user = ctx.actor();
    let id = REVIEWED.with(|x| x.get());
    let r = ctx.store.borrow_mut().record_sale_verdict(&user, id, verdict, &p.get_rv_note());
    match r {
        Ok(()) => {
            p.set_rv_open(false);
            refresh(ctx);
            ctx.toast("Kept with the sale for next time", "success");
        }
        Err(e) => p.set_rv_error(e.to_string().into()),
    }
}
