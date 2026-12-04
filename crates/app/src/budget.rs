//! The yearly discount budget on screen (PRD §12): its line on Reports → Discount Watch and
//! on the printed report, its fields in Settings → Discounts, and its warnings on Home.

use retail_domain::Paise;
use retail_domain::gst::pct;
use retail_domain::money::div_round;
use retail_store::Store;
use retail_store::budget::{BudgetStatus, DiscountBudget, MARKS};
use retail_store::clock::{display_date, today};
use slint::ComponentHandle;

use crate::{Admin, Kpi, Shared, WorkItem, fmt};

/// What Discount Watch shows about the budget.
#[derive(Debug, Clone, PartialEq)]
pub struct Band {
    pub title: String,
    pub text: String,
    /// How full the bar is (0 to 1), and where the pace expects it to be by today (0 to 1;
    /// below 0 when there is no pace, for a share-of-sales budget).
    pub used: f32,
    pub pace: f32,
    /// "info", or "warning" from 90% used or when the year heads over the budget.
    pub kind: &'static str,
    /// False for the line that only says no budget is set.
    pub set: bool,
}

fn money(p: Paise) -> String {
    fmt::money_short(p).to_string()
}

/// An estimate, to the nearest rupee.
fn rupees(p: Paise) -> String {
    money(p.round_to_rupee().0)
}

/// Basis points as a whole percent: 4137 → 41.
fn whole(bps: i64) -> i64 {
    div_round(bps as i128, 100)
}

/// Discount Watch's line about the budget for the year holding `on`; none when no budget
/// was ever set and `nudge` is off. With `nudge`, a shop that never set one is told where to.
pub fn band(store: &Store, on: time::Date, nudge: bool) -> Option<Band> {
    let st = store.discount_budget_status(on).ok()?;
    if st.budget.is_set() {
        return Some(status_band(&st));
    }
    if !nudge || store.discount_budget_ever_set() {
        return None;
    }
    Some(Band {
        title: format!("No discount budget for {}", st.label),
        text: "Set a yearly amount, a share of sales, or both in Settings → Selling and returns → Discounts. Home then warns when the discount reaches 75%, 90%, and 100% of it; sales are never stopped.".into(),
        used: 0.0,
        pace: -1.0,
        kind: "info",
        set: false,
    })
}

/// The pace in words: what last year did by this date, or how much of the year has passed.
fn pace_words(st: &BudgetStatus) -> String {
    if st.season_from_last_year {
        format!("last year, {}% of the year's sales were made by this date", whole(st.season_bps))
    } else {
        format!("{}% of the year has passed", whole(st.season_bps))
    }
}

pub fn status_band(st: &BudgetStatus) -> Band {
    let b = &st.budget;
    let used = st.used();
    let mut text: Vec<String> = Vec::new();
    let (title, bar, pace) = if b.amount > Paise::ZERO {
        let ub = st.amount_used_bps().unwrap_or(0);
        let title = if used > b.amount {
            format!("Discount budget {}: {} used of {}, {} over ({}%)", st.label, money(used), money(b.amount), money(used - b.amount), whole(ub))
        } else {
            format!("Discount budget {}: {} used of {} ({}%), {} left", st.label, money(used), money(b.amount), whole(ub), money(b.amount - used))
        };
        // A year that has ended has no pace left to show.
        if st.on < st.year_end {
            text.push(format!("Expected by today {}: {}.", rupees(st.expected().unwrap_or_default()), pace_words(st)));
            text.push(match st.projected() {
                Some(p) if p > b.amount => format!("At this pace the year ends near {}, {} over the budget.", rupees(p), rupees(p - b.amount)),
                Some(p) => format!("At this pace the year ends near {}, within the budget.", rupees(p)),
                None => "Too early in the year to say where it ends.".into(),
            });
        }
        (title, ub, st.season_bps as f32 / 10_000.0)
    } else {
        let pu = st.pct_used_bps().unwrap_or(0);
        let title = format!("Discount budget {}: discount is {}% of sales, against at most {}% ({}% used)", st.label, pct(st.rate_bps()), pct(b.pct_bps), whole(pu));
        text.push(format!("{} given on sales of {} at listed price, which allow {}.", money(used), money(st.gross), rupees(st.allowed_so_far().unwrap_or_default())));
        (title, pu, -1.0)
    };
    if b.amount > Paise::ZERO && b.pct_bps > 0 {
        text.push(format!("Against the {}% of sales limit: discount is {}% of sales ({}% used).", pct(b.pct_bps), pct(st.rate_bps()), whole(st.pct_used_bps().unwrap_or(0))));
    }
    if st.returned > Paise::ZERO {
        text.push(format!("{} given on this year's bills, less {} on goods returned.", money(st.given), money(st.returned)));
    }
    if let Some(y) = &st.carried_from {
        text.push(format!("Carried over from {y}."));
    }
    let kind = if st.used_bps().unwrap_or(0) >= 9_000 || st.heading_over() { "warning" } else { "info" };
    Band { title, text: text.join(" "), used: (bar as f32 / 10_000.0).clamp(0.0, 1.0), pace, kind, set: true }
}

/// Discount Watch's headline figure for the year's discount budget (2026-12-03, in place of
/// the band over the table): what is left or how far over, how much is used, and the pace.
/// For the owner, a link to set or change it, and a shop that never set one is told it has
/// none; otherwise none without one.
pub fn kpi(store: &Store, on: time::Date, owner: bool) -> Option<Kpi> {
    let nudge = owner;
    let st = store.discount_budget_status(on).ok()?;
    let b = &st.budget;
    let label = format!("Discount budget {}", st.label);
    if !b.is_set() {
        if !nudge || store.discount_budget_ever_set() {
            return None;
        }
        return Some(Kpi { label: label.into(), value: "Not set".into(), note: "Home warns as the discount nears it".into(), kind: "".into(), action: if owner { "Set a budget" } else { "" }.into() });
    }
    let used = st.used();
    let (value, mut note) = if b.amount > Paise::ZERO {
        let of = format!("{}% used of {}", whole(st.amount_used_bps().unwrap_or(0)), money(b.amount));
        if used > b.amount { (format!("{} over", money(used - b.amount)), of) } else { (format!("{} left", money(b.amount - used)), of) }
    } else {
        (format!("{}% of sales", pct(st.rate_bps())), format!("at most {}% · {}% used", pct(b.pct_bps), whole(st.pct_used_bps().unwrap_or(0))))
    };
    // The pace, while the year runs and there is enough of it to say.
    if st.on < st.year_end && b.amount > Paise::ZERO {
        match st.projected() {
            Some(p) if p > b.amount => note.push_str(" · heading over"),
            Some(_) => note.push_str(" · within pace"),
            None => {}
        }
    }
    let warn = st.used_bps().unwrap_or(0) >= 9_000 || st.heading_over();
    Some(Kpi { label: label.into(), value: value.into(), note: note.into(), kind: if warn { "warning" } else { "" }.into(), action: if owner { "Change budget" } else { "" }.into() })
}

/// The line under a printed Discount Watch: where the year's budget stood on the report's
/// last day.
pub fn report_note(store: &Store, to: time::Date) -> String {
    let on = to.min(today());
    match store.discount_budget_status(on) {
        Ok(st) if st.budget.is_set() => {
            let b = status_band(&st);
            let line = format!("As of {}, {}.", display_date(on), b.title.replacen("Discount budget", "discount budget", 1));
            if b.text.is_empty() { line } else { format!("{line} {}", b.text) }
        }
        _ => String::new(),
    }
}

/// Fills Discount Watch's budget line (owner and accountant only).
pub fn show_band(ctx: &Shared, shown: bool) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let band = if shown { band(&ctx.store.borrow(), today(), ctx.is_owner()) } else { None };
    a.set_bud_show(band.is_some());
    if let Some(b) = band {
        a.set_bud_title(b.title.into());
        a.set_bud_text(b.text.into());
        a.set_bud_used(b.used);
        a.set_bud_pace(b.pace);
        a.set_bud_kind(b.kind.into());
        a.set_bud_set(b.set);
    }
}

/// How long is left of the year, roughly: "4 months", "12 days".
fn time_left(on: time::Date, end: time::Date) -> String {
    let days = (end - on).whole_days();
    if days >= 45 { fmt::plural(div_round(days as i128, 30), "month", "months") } else { fmt::plural(days.max(0), "day", "days") }
}

/// Home's warning when the discount has reached a mark the owner has not seen yet this
/// year, with the mark (owner only).
pub fn home_item(store: &Store) -> Option<(WorkItem, u8)> {
    // Without a budget there is nothing to warn about, and the year's sales are not summed.
    if !store.discount_budget_set(today()).ok()? {
        return None;
    }
    let st = store.discount_budget_status(today()).ok()?;
    let mark = st.mark();
    if !st.budget.is_set() || mark == 0 || mark <= store.budget_mark_seen(st.year_start) {
        return None;
    }
    let used = st.used();
    let b = &st.budget;
    let title = match (b.amount > Paise::ZERO, used > b.amount) {
        (true, true) => format!("Discount budget passed: {} used of {}", money(used), money(b.amount)),
        (true, false) => format!("Discount budget {}% used: {} of {}", whole(st.amount_used_bps().unwrap_or(0)), money(used), money(b.amount)),
        (false, _) => format!("Discount is {}% of sales, {}% of the {}% allowed", pct(st.rate_bps()), whole(st.pct_used_bps().unwrap_or(0)), pct(b.pct_bps)),
    };
    let left = time_left(st.on, st.year_end);
    let item = WorkItem {
        kind: if mark >= 90 { "warning" } else { "info" }.into(),
        title: title.into(),
        detail: format!("{left} of {} to go. Sales go on as usual; Discount Watch shows where the discount went.", st.label).into(),
        action: "See Discount Watch".into(),
        target: "discount-budget".into(),
    };
    Some((item, mark))
}

/// Opens Discount Watch for this financial year from Home's warning and marks the warning
/// seen, so Home shows the next mark only.
pub fn open_from_home(ctx: &Shared) {
    if let Some(owner) = ctx.user().filter(|u| u.is_owner()) {
        let (start, mark) = {
            let store = ctx.store.borrow();
            match store.discount_budget_status(today()) {
                Ok(st) => (st.year_start, st.mark()),
                Err(_) => return,
            }
        };
        if let Err(e) = ctx.store.borrow_mut().see_budget_mark(&owner, start, mark) {
            ctx.error(&e);
        }
    }
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    // Highest discounts for the year: where the budget went.
    a.set_report(1);
    a.set_period(crate::admin::P_YEAR);
    a.set_r_group(0);
    a.set_r_tops(true);
    a.set_r_outcomes(false);
    crate::admin::show_all(&a);
    crate::ctx::go(ctx, "reports");
}

/// Home's warnings for category budgets (PRD §12): one per category that reached a mark not
/// yet seen this year.
pub fn category_home_items(store: &Store) -> Vec<WorkItem> {
    let Ok(cats) = store.category_budgets(today()) else { return vec![] };
    cats.into_iter()
        .filter_map(|c| {
            let st = &c.status;
            let mark = st.mark();
            if mark == 0 || mark <= store.category_mark_seen(st.year_start, &c.key) {
                return None;
            }
            let used = st.used();
            let b = &st.budget;
            let title = match (b.amount > Paise::ZERO, used > b.amount) {
                (true, true) => format!("{} discount budget passed: {} used of {}", c.category, money(used), money(b.amount)),
                (true, false) => format!("{} discount budget {}% used: {} of {}", c.category, whole(st.amount_used_bps().unwrap_or(0)), money(used), money(b.amount)),
                (false, _) => format!("{} discount is {}% of its sales, {}% of the {}% allowed", c.category, pct(st.rate_bps()), whole(st.pct_used_bps().unwrap_or(0)), pct(b.pct_bps)),
            };
            Some(WorkItem {
                kind: if mark >= 90 { "warning" } else { "info" }.into(),
                title: title.into(),
                detail: format!("{} of {} to go. Sales go on as usual; Discount Watch by item name shows it.", time_left(st.on, st.year_end), st.label).into(),
                action: "See Discount Watch".into(),
                target: format!("discount-category:{}", c.key).into(),
            })
        })
        .collect()
}

/// Opens Discount Watch by item name for the year from a category's warning, and marks the
/// warning seen.
pub fn open_category_from_home(ctx: &Shared, key: &str) {
    if let Some(owner) = ctx.user().filter(|u| u.is_owner()) {
        let found = ctx.store.borrow().category_budgets(today()).ok().and_then(|cs| cs.into_iter().find(|c| c.key == key));
        if let Some(c) = found {
            if let Err(e) = ctx.store.borrow_mut().see_category_mark(&owner, c.status.year_start, &c.key, c.status.mark()) {
                ctx.error(&e);
            }
        }
    }
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    a.set_report(1);
    a.set_period(crate::admin::P_YEAR);
    a.set_r_group(2 + retail_store::cuts::ItemCut::Name.index(&[]));
    a.set_r_tops(false);
    a.set_r_outcomes(false);
    crate::admin::show_all(&a);
    crate::ctx::go(ctx, "reports");
}

/// One category budget in words: "₹20,000, at most 8% of sales · 45% used this year".
fn category_line(c: &retail_store::cat_budget::CategoryBudget) -> String {
    let st = &c.status;
    let b = &st.budget;
    let mut parts = Vec::new();
    if b.amount > Paise::ZERO {
        parts.push(money(b.amount));
    }
    if b.pct_bps > 0 {
        parts.push(format!("at most {}% of sales", pct(b.pct_bps)));
    }
    let used = match st.used_bps() {
        Some(bps) => format!("{}% used this year ({})", whole(bps), money(st.used())),
        None => String::new(),
    };
    let carried = st.carried_from.as_ref().map(|y| format!("carried over from {y}")).unwrap_or_default();
    [parts.join(", "), used, carried].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")
}

/// The line Discount Watch by item name adds under a category with a budget.
pub fn category_note(store: &Store, label: &str) -> Option<String> {
    let key = retail_store::cuts::detail_key(label);
    let c = store.category_budgets(today()).ok()?.into_iter().find(|c| c.key == key)?;
    Some(format!("Budget {}", category_line(&c)))
}

/// Settings → Discounts → Category budgets: the categories to choose from and the budgets set.
pub fn refresh_categories(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let store = ctx.store.borrow();
    let names: Vec<String> = store.detail_values(retail_store::details::Detail::Item).map(|v| v.into_iter().map(|x| x.name).collect()).unwrap_or_default();
    a.set_cb_categories(crate::fmt::strings(names));
    let cats = store.category_budgets(today()).unwrap_or_default();
    a.set_cb_rows(crate::fmt::model(
        cats.iter()
            .enumerate()
            .map(|(i, c)| crate::ListRow { id: i as i32, title: c.category.clone().into(), sub: category_line(c).into(), ..Default::default() })
            .collect(),
    ));
}

/// Saves the chosen category's budget from Settings (owner only); `clear` removes it.
pub fn save_category(ctx: &Shared, row: Option<i32>) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let Some(owner) = ctx.user().filter(|u| u.is_owner()) else {
        return crate::admin::settings_message(ctx, "Only the owner can change this", "danger");
    };
    let (category, amount, pct_bps) = match row {
        Some(i) => {
            let cats = ctx.store.borrow().category_budgets(today()).unwrap_or_default();
            let Some(c) = cats.get(i.max(0) as usize) else { return };
            (c.category.clone(), Paise::ZERO, 0)
        }
        None => {
            let names = a.get_cb_categories();
            let Some(name) = slint::Model::row_data(&names, a.get_cb_category().max(0) as usize) else {
                return crate::admin::settings_message(ctx, "Add items to your list first (Products → Lists)", "danger");
            };
            let amount = a.get_cb_amount();
            let amount = amount.trim().replace(',', "");
            let amount = if amount.is_empty() {
                Paise::ZERO
            } else {
                match Paise::parse(&amount) {
                    Ok(p) => p,
                    Err(_) => return crate::admin::settings_message(ctx, &format!("'{amount}' is not an amount. Type rupees, for example 20000"), "danger"),
                }
            };
            let share = a.get_cb_pct();
            let share = share.trim().trim_end_matches('%').trim();
            let pct_bps = if share.is_empty() {
                0
            } else {
                match Paise::parse(share) {
                    Ok(p) => p.0,
                    Err(_) => return crate::admin::settings_message(ctx, &format!("'{share}' is not a percentage. Type it like 5 or 4.5"), "danger"),
                }
            };
            if amount.is_zero() && pct_bps == 0 {
                return crate::admin::settings_message(ctx, "Type an amount, a share of sales, or both", "danger");
            }
            (name.to_string(), amount, pct_bps)
        }
    };
    let result = ctx.store.borrow_mut().set_category_budget(&owner, &category, amount, pct_bps);
    match result {
        Ok(name) => {
            let msg = if row.is_some() { format!("No discount budget for {name} this year.") } else { format!("Saved the discount budget for {name}. Discount Watch by item name shows how much is used.") };
            crate::admin::settings_message(ctx, &msg, "success");
            a.set_cb_amount("".into());
            a.set_cb_pct("".into());
        }
        Err(e) => crate::admin::settings_message(ctx, &e.to_string(), "danger"),
    }
    drop(a);
    refresh_categories(ctx);
}

/// Settings → Discounts: this year's budget in its fields.
pub fn refresh_settings(ctx: &Shared) {
    refresh_categories(ctx);
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let store = ctx.store.borrow();
    let Ok(st) = store.discount_budget_status(today()) else { return };
    let b = &st.budget;
    a.set_db_title(format!("Yearly discount budget, {} ({} to {})", st.label, display_date(st.year_start), display_date(st.year_end)).into());
    a.set_db_amount(if b.amount > Paise::ZERO { b.amount.to_plain().trim_end_matches(".00").to_string() } else { String::new() }.into());
    a.set_db_pct(if b.pct_bps > 0 { pct(b.pct_bps) } else { String::new() }.into());
    a.set_db_warn_75(b.warn_at.contains(&75));
    a.set_db_warn_90(b.warn_at.contains(&90));
    a.set_db_warn_100(b.warn_at.contains(&100));
    a.set_db_note(match &st.carried_from {
        Some(y) => format!("Carried over from {y}. Save to keep it for {}, or change it.", st.label),
        None => String::new(),
    }
    .into());
}

/// The budget the Settings fields hold, or what to correct.
fn entered(a: &Admin) -> Result<DiscountBudget, String> {
    let amount = a.get_db_amount();
    let amount = amount.trim();
    let amount = if amount.is_empty() { Paise::ZERO } else { Paise::parse(amount).map_err(|_| format!("'{amount}' is not an amount. Type rupees, for example 150000"))? };
    let share = a.get_db_pct();
    let share = share.trim().trim_end_matches('%').trim();
    let pct_bps = if share.is_empty() { 0 } else { Paise::parse(share).map(|p| p.0).map_err(|_| format!("'{share}' is not a percentage. Type it like 5 or 4.5"))? };
    let warn_at: Vec<u8> = [(75, a.get_db_warn_75()), (90, a.get_db_warn_90()), (100, a.get_db_warn_100())].into_iter().filter(|(_, on)| *on).map(|(m, _)| m).collect();
    debug_assert!(warn_at.iter().all(|m| MARKS.contains(m)));
    Ok(DiscountBudget { amount, pct_bps, warn_at })
}

/// Saves this year's budget from Settings (owner only).
pub fn save(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let Some(owner) = ctx.user().filter(|u| u.is_owner()) else {
        return crate::admin::settings_message(ctx, "Only the owner can change this", "danger");
    };
    let budget = match entered(&a) {
        Ok(b) => b,
        Err(e) => return crate::admin::settings_message(ctx, &e, "danger"),
    };
    let result = ctx.store.borrow_mut().set_discount_budget(&owner, &budget);
    match result {
        Ok(label) => {
            let msg = if budget.is_set() {
                let marks = budget.warn_at.iter().map(|m| format!("{m}%")).collect::<Vec<_>>();
                let warn = if marks.is_empty() { "Home will not warn about it.".to_string() } else { format!("Home warns at {} of it.", list(&marks)) };
                format!("Saved the discount budget for {label}. {warn} Discounts are never stopped.")
            } else {
                format!("No discount budget for {label}.")
            };
            crate::admin::settings_message(ctx, &msg, "success");
            refresh_settings(ctx);
        }
        Err(e) => crate::admin::settings_message(ctx, &e.to_string(), "danger"),
    }
}

/// "75%, 90%, and 100%".
fn list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retail_store::budget::DiscountBudget;
    use time::macros::date;

    fn status(amount: i64, pct_bps: i64, given: i64, returned: i64, gross: i64, season_bps: i64, last_year: bool) -> BudgetStatus {
        BudgetStatus {
            label: "2026-27".into(),
            year_start: date!(2026 - 04 - 01),
            year_end: date!(2027 - 03 - 31),
            on: date!(2026 - 11 - 20),
            budget: DiscountBudget { amount: Paise::from_rupees(amount), pct_bps, warn_at: vec![75, 90, 100] },
            carried_from: None,
            given: Paise::from_rupees(given),
            returned: Paise::from_rupees(returned),
            gross: Paise::from_rupees(gross),
            season_bps,
            season_from_last_year: last_year,
        }
    }

    #[test]
    fn the_band_says_used_left_pace_and_where_the_year_ends() {
        let b = status_band(&status(150_000, 0, 43_500, 1_200, 1_000_000, 4_100, true));
        assert_eq!(b.title, "Discount budget 2026-27: ₹42,300 used of ₹1,50,000 (28%), ₹1,07,700 left");
        assert_eq!(
            b.text,
            "Expected by today ₹61,500: last year, 41% of the year's sales were made by this date. At this pace the year ends near ₹1,03,171, within the budget. ₹43,500 given on this year's bills, less ₹1,200 on goods returned."
        );
        assert_eq!((b.kind, b.set), ("info", true));
        assert!((b.used - 0.282).abs() < 0.001 && (b.pace - 0.41).abs() < 0.001);
    }

    #[test]
    fn the_band_warns_when_the_year_heads_over_or_is_over() {
        let b = status_band(&status(50_000, 0, 30_000, 0, 600_000, 4_000, false));
        assert_eq!(b.text, "Expected by today ₹20,000: 40% of the year has passed. At this pace the year ends near ₹75,000, ₹25,000 over the budget.");
        assert_eq!(b.kind, "warning");
        let b = status_band(&status(50_000, 0, 54_000, 0, 900_000, 9_000, false));
        assert_eq!(b.title, "Discount budget 2026-27: ₹54,000 used of ₹50,000, ₹4,000 over (108%)");
        assert_eq!(b.used, 1.0);
        let b = status_band(&status(50_000, 0, 2_000, 0, 50_000, 500, false));
        assert!(b.text.ends_with("Too early in the year to say where it ends."));
        let mut ended = status(50_000, 0, 41_000, 0, 900_000, 10_000, false);
        ended.on = ended.year_end;
        assert_eq!(status_band(&ended).text, "", "a year that has ended shows no pace");
    }

    #[test]
    fn a_share_of_sales_budget_has_no_pace_and_both_show_together() {
        let b = status_band(&status(0, 500, 42_300, 0, 1_007_000, 4_100, false));
        assert_eq!(b.title, "Discount budget 2026-27: discount is 4.2% of sales, against at most 5% (84% used)");
        assert_eq!(b.text, "₹42,300 given on sales of ₹10,07,000 at listed price, which allow ₹50,350.");
        assert!(b.pace < 0.0);
        let b = status_band(&status(150_000, 500, 42_300, 0, 1_007_000, 4_100, false));
        assert!(b.text.ends_with("Against the 5% of sales limit: discount is 4.2% of sales (84% used)."), "{}", b.text);
    }

    #[test]
    fn time_left_reads_in_months_then_days() {
        assert_eq!(time_left(date!(2026 - 11 - 20), date!(2027 - 03 - 31)), "4 months");
        assert_eq!(time_left(date!(2027 - 03 - 01), date!(2027 - 03 - 31)), "30 days");
        assert_eq!(list(&["75%".into(), "90%".into(), "100%".into()]), "75%, 90%, and 100%");
    }
}
