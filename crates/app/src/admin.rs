//! Money, reports, backup (automatic + restore), settings, and own use.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use retail_docs::tspl::Feed;
use retail_domain::accounting::{AccountKind, PaymentMode};
use retail_domain::gst::{RateSlab, pct};
use retail_domain::numbering::financial_year;
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::backup::verify_backup;
use retail_store::cuts::{ItemCut, Only};
use retail_store::reports::DiscountGroup;
use retail_store::clock::{display_date, fmt_date, now_string, today};
use retail_store::money::EXPENSE_HEADS;
use retail_store::ownuse::OwnUseReason;
use slint::{ComponentHandle, Model};
use time::Month;

use crate::ctx::go;
use crate::{Admin, App, KeptFilter, Kpi, ListRow, SearchRow, Shared, Theme, fmt, paths};

fn row(id: i64, title: impl Into<String>, sub: impl Into<String>, a: impl Into<String>, b: impl Into<String>, c: impl Into<String>, tag: &str, kind: &str) -> ListRow {
    ListRow {
        id: id as i32,
        title: title.into().into(),
        sub: sub.into().into(),
        a: a.into().into(),
        b: b.into().into(),
        c: c.into().into(),
        tag: tag.into(),
        kind: kind.into(),
        bar: 0.0,
        ..Default::default()
    }
}

// ---------- Money ----------

/// Today's bills under the Sales figure. A bill whose items all came back today is not
/// counted (the user, 2026-11-27); what came back is said beside it.
fn bills_note(s: &retail_store::reports::DaySummary) -> String {
    let mut bills = fmt::plural(s.bills_kept(), "bill", "bills");
    if s.bills_returned_in_full > 0 {
        bills.push_str(&format!(" ({} returned in full)", s.bills_returned_in_full));
    }
    if !s.returns_total.is_zero() {
        bills.push_str(&format!(" · {} came back", fmt::money_short(s.returns_total)));
    }
    bills
}

fn refresh_money(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let store = ctx.store.borrow();
    let s = store.today_summary().unwrap_or_default();
    let d = fmt_date(today());
    let pays = store.payments_between(&d, &d).unwrap_or_default();
    let name_banks = store.bank_accounts().map(|b| b.len() > 1 || b.iter().any(|x| !x.upi_ids.is_empty())).unwrap_or(false);
    let out: Paise = pays.iter().filter(|p| p.direction == "out").map(|p| p.amount).sum();
    // Sales less what came back today on credit notes (returns and exchanges): a returned
    // bill is not a sale (the owner, 2026-11-26), and an exchange's item is not sold twice.
    a.set_m_sales(fmt::money_short(s.net_sales()));
    a.set_m_bills(bills_note(&s).into());
    a.set_m_cash(fmt::money_short(s.cash));
    a.set_m_upi(fmt::money_short(s.upi));
    a.set_m_card(fmt::money_short(s.card));
    a.set_m_collected(fmt::money_short(s.due_collected));
    a.set_m_spent(fmt::money_short(out));
    a.set_payments(fmt::model(
        pays.into_iter()
            .map(|p| {
                let label = PaymentMode::parse(&p.mode).map(|m| m.label()).unwrap_or("");
                let mode = if name_banks && !p.bank.is_empty() { format!("{label} · {}", p.bank) } else { label.to_string() };
                let who = if p.party.is_empty() { "Walk-in / shop".to_string() } else { p.party.clone() };
                let (tag, kind) = if p.direction == "in" { ("Money in", "success") } else { ("Money out", "warning") };
                row(p.id, who, p.note.clone(), mode, "", p.amount.format_inr(), tag, kind)
            })
            .collect(),
    ));
    a.set_expense_heads(fmt::strings(EXPENSE_HEADS.iter().map(|(_, n)| n.to_string())));
    let closed = store.day_closing(today()).ok().flatten();
    a.set_cl_closed(closed.is_some());
    if let Some(c) = &closed {
        a.set_cl_done(closing_text(c).into());
    }
    // UPI today by bank account, and bills still waiting for UPI, which block the closing.
    let modes = store.payments_by_mode(today(), today()).unwrap_or_default();
    let upi: Vec<String> = modes
        .iter()
        .filter(|m| m.mode == "upi" && !m.account.is_empty())
        .map(|m| format!("{} to {}", (m.money_in - m.money_out).format_inr(), m.account))
        .collect();
    a.set_cl_upi(if upi.is_empty() { "".into() } else { format!("UPI today: {}.", upi.join(", ")).into() });
    let waiting = store.upi_waiting().unwrap_or_default();
    a.set_cl_waiting(
        if waiting.is_empty() {
            "".into()
        } else {
            format!(
                "{} still waiting for UPI ({}). Mark each received, paid another way, or dues before closing the day.",
                fmt::plural(waiting.len() as i64, "bill is", "bills are"),
                waiting.iter().map(|w| w.number.clone()).collect::<Vec<_>>().join(", ")
            )
            .into()
        },
    );
    let expected = store.expected_cash().unwrap_or_default();
    // Counts made at the counter today (Users and Access PRD §6.1), against what the app
    // expected when each was made.
    let counts: Vec<String> = store
        .drawer_counts(today())
        .unwrap_or_default()
        .iter()
        .map(|d| {
            let diff = d.difference();
            let how = match diff.0 {
                0 => "it matched".to_string(),
                x if x < 0 => format!("{} short", (-diff).format_inr()),
                _ => format!("{} extra", diff.format_inr()),
            };
            format!("{} counted {} at {} ({how} against the {} expected then).", d.user, d.counted.format_inr(), d.at.get(11..16).unwrap_or(""), d.expected.format_inr())
        })
        .collect();
    a.set_cl_expected(
        format!(
            "The app expects {} in the drawer: what was kept at the last closing, plus cash from bills, dues, and advances, less cash paid out and refunds. Count the drawer and enter what is there.{}",
            expected.format_inr(),
            if counts.is_empty() { String::new() } else { format!(" {}", counts.join(" ")) }
        )
        .into(),
    );
    drop(store);
    closing_preview(ctx);
}

/// One line describing a finished closing.
fn closing_text(c: &retail_store::closing::DayClosing) -> String {
    let diff = c.difference();
    let diff_text = match diff.0 {
        0 => "it matched".to_string(),
        d if d < 0 => format!("{} short", (-diff).format_inr()),
        _ => format!("{} extra", diff.format_inr()),
    };
    let mut parts = vec![format!(
        "Day closed at {} by {}: counted {} against {} expected ({diff_text}).",
        c.created_at.get(11..16).unwrap_or(""),
        if c.user.is_empty() { "the owner" } else { c.user.as_str() },
        c.counted.format_inr(),
        c.expected.format_inr()
    )];
    parts.push(format!("{} kept for tomorrow.", c.kept.format_inr()));
    if !c.to_owner.is_zero() {
        parts.push(format!("{} taken home.", c.to_owner.format_inr()));
    }
    if !c.to_bank.is_zero() {
        parts.push(format!("{} put in the bank.", c.to_bank.format_inr()));
    }
    parts.join(" ")
}

/// Reads the closing form. Returns (counted, keep) or a message to show.
fn closing_amounts(a: &Admin) -> Result<(Paise, Paise), String> {
    let counted = Paise::parse(&a.get_cl_counted()).map_err(|_| "Enter the cash counted in the drawer".to_string())?;
    let keep = if a.get_cl_keep().trim().is_empty() { Paise::ZERO } else { Paise::parse(&a.get_cl_keep()).map_err(|_| "Enter the cash to keep for tomorrow, or 0".to_string())? };
    if keep > counted {
        return Err(format!("You can keep at most the {} counted", counted.format_inr()));
    }
    Ok((counted, keep))
}

/// What closing will do with the amounts entered so far, one line per effect.
fn closing_effects(ctx: &Shared, counted: Paise, keep: Paise, to_bank: bool) -> Vec<String> {
    let expected = ctx.store.borrow().expected_cash().unwrap_or_default();
    let diff = counted - expected;
    let mut out = vec![match diff.0 {
        0 => format!("The drawer matches the {} the app expects.", expected.format_inr()),
        d if d < 0 => format!("{} short of the {} expected. It is booked as cash short, a cost in profit and loss.", (-diff).format_inr(), expected.format_inr()),
        _ => format!("{} more than the {} expected. It is booked as cash over.", diff.format_inr(), expected.format_inr()),
    }];
    let rest = counted - keep;
    if !rest.is_zero() {
        out.push(if to_bank { format!("{} goes to the bank account.", rest.format_inr()) } else { format!("{} is recorded as taken home by the owner.", rest.format_inr()) });
    }
    out.push(format!("{} stays in the drawer for tomorrow.", keep.format_inr()));
    out
}

fn closing_preview(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    if a.get_cl_counted().trim().is_empty() {
        a.set_cl_preview("".into());
        return;
    }
    match closing_amounts(&a) {
        Ok((counted, keep)) => {
            a.set_cl_preview(closing_effects(ctx, counted, keep, a.get_cl_rest() == 1).join(" ").into());
            a.set_cl_error("".into());
        }
        Err(e) => a.set_cl_preview(e.into()),
    }
}

// ---------- Reports ----------

// Report periods, in the order of the Period menu on Reports (PRD §19.4 one-tap periods).
pub const P_TODAY: i32 = 0;
pub const P_YESTERDAY: i32 = 1;
pub const P_MONTH: i32 = 2;
pub const P_LAST_MONTH: i32 = 3;
pub const P_YEAR: i32 = 4;
/// Everything the shop has recorded, the old program's records included (PRD §19.5 lifetime
/// insights).
pub const P_ALL: i32 = 5;
/// The two days typed in the From and to fields under the switches.
pub const P_DATES: i32 = 6;

/// First and last day of a report period on the day `t`, and how summaries name it. All time
/// and Choose dates need the store and the typed days: see [`all_time`] and [`chosen_dates`].
pub fn period_range(idx: i32, t: time::Date, fy_start: Month) -> (time::Date, time::Date, String) {
    let month_start = time::Date::from_calendar_date(t.year(), t.month(), 1).unwrap_or(t);
    match idx {
        P_TODAY => (t, t, "today".into()),
        P_YESTERDAY => {
            let y = t.previous_day().unwrap_or(t);
            (y, y, format!("yesterday ({})", retail_store::clock::display_date(y)))
        }
        P_MONTH => (month_start, t, "this month".into()),
        P_LAST_MONTH => {
            let last = month_start.previous_day().unwrap_or(month_start);
            let (from, to) = retail_store::gst_export::month_range(last.year(), last.month());
            (from, to, format!("last month ({} {})", from.month(), from.year()))
        }
        _ => {
            let (label, start) = financial_year(t, fy_start);
            (start, t, format!("financial year {label}"))
        }
    }
}

/// All time on the day `t`: from the first day anything was recorded (`first`) to `t`.
pub fn all_time(first: Option<time::Date>, t: time::Date) -> (time::Date, time::Date, String) {
    let from = first.unwrap_or(t).min(t);
    (from, t, if from == t { "today".into() } else { format!("since {}", display_date(from)) })
}

/// How summaries name the days from `from` to `to`.
pub fn dates_words(from: time::Date, to: time::Date) -> String {
    if from == to { format!("on {}", display_date(from)) } else { format!("from {} to {}", display_date(from), display_date(to)) }
}

/// The days typed in From and to on the day `t`, or what is wrong with them. A last day
/// still to come is taken as `t`, as nothing has happened after today.
pub fn chosen_dates(from: &str, to: &str, t: time::Date) -> Result<(time::Date, time::Date, String), String> {
    let day = |text: &str, which: &str| match text.trim() {
        "" => Err(format!("Type the {which} day, like 01-04-2026, and press Enter.")),
        s => retail_store::clock::parse_date(s).map_err(|_| format!("'{s}' is not a date. Type it like 01-04-2026 and press Enter.")),
    };
    let (from, to) = (day(from, "first")?, day(to, "last")?.min(t));
    if from > t {
        return Err(format!("{} has not come yet. Pick today or an earlier day.", display_date(from)));
    }
    if from > to {
        return Err(format!("The first day, {}, is after the last day, {}. Swap them and press Enter.", display_date(from), display_date(to)));
    }
    Ok((from, to, dates_words(from, to)))
}

/// The tabs on Reports in their order, by report number: the daily reports first, then the
/// accountant's (2026-12-03). Mirrors `tab-reports` in admin.slint.
pub const TAB_REPORTS: [i32; 11] = [0, R_PURCHASES, 1, 4, 5, 6, 7, 8, 2, 3, 9];
/// Reports → Purchases (2026-12-03): by vendor, what was bought, and every vendor bill.
pub const R_PURCHASES: i32 = 10;
/// A detail kept by clicking a row of Discount Watch → Highest discounts: going back shows
/// Highest discounts again ([`KeptFilter`]'s `back`).
pub const BACK_TOPS: i32 = -2;

/// The days to set beside a report's days in its first headline figure, and how the figure
/// names them: the day before one day, the same days of last month for this month, the
/// month before last month, the same days last year for this year, and as many days just
/// before chosen dates. None for all time.
pub fn before_span(period: i32, from: time::Date, to: time::Date) -> Option<(time::Date, time::Date, String)> {
    let days = (to - from).whole_days();
    match period {
        P_ALL => None,
        P_TODAY | P_YESTERDAY if from == to => {
            let d = from.previous_day()?;
            Some((d, d, if period == P_TODAY { "yesterday".into() } else { "the day before".into() }))
        }
        P_MONTH => {
            let last = from.previous_day()?;
            let start = time::Date::from_calendar_date(last.year(), last.month(), 1).ok()?;
            let end = time::Date::from_calendar_date(last.year(), last.month(), to.day().min(last.day())).ok()?;
            Some((start, end, "same days last month".into()))
        }
        P_LAST_MONTH => {
            let last = from.previous_day()?;
            let start = time::Date::from_calendar_date(last.year(), last.month(), 1).ok()?;
            Some((start, last, format!("{} {}", last.month(), last.year())))
        }
        P_YEAR => Some((year_before(from), year_before(to), "same days last year".into())),
        _ => {
            let end = from.previous_day()?;
            let start = end.checked_sub(time::Duration::days(days))?;
            Some((start, end, if days == 0 { "the day before".into() } else { format!("the {} days before", days + 1) }))
        }
    }
}

/// An amount for a headline figure: whole rupees from ₹1,000 up, where paise are noise.
pub fn headline(p: Paise) -> String {
    if p.0.abs() >= 100_000 { whole_rupees(p) } else { fmt::money_short(p).to_string() }
}

/// One headline figure above a report's table.
fn kpi(label: impl Into<String>, value: impl Into<String>, note: impl Into<String>) -> Kpi {
    Kpi { label: label.into().into(), value: value.into().into(), note: note.into().into(), ..Default::default() }
}

/// A headline figure that needs a look: shown with a warning sign, never by colour alone.
fn warning(k: Kpi) -> Kpi {
    Kpi { kind: "warning".into(), ..k }
}

/// Words joined with " · ", the empty ones left out.
fn dots(parts: &[String]) -> String {
    parts.iter().filter(|p| !p.trim().is_empty()).cloned().collect::<Vec<_>>().join(" · ")
}

/// `part` as a whole percent of `whole`: "43%".
fn share_of(part: i64, whole: i64) -> String {
    if whole <= 0 { "0%".into() } else { format!("{}%", retail_domain::money::div_round(part as i128 * 100, whole as i128)) }
}

/// One financial year's share of a report's days.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YearPart {
    /// e.g. "2025-26".
    pub label: String,
    pub from: time::Date,
    pub to: time::Date,
    /// Whether the report's days hold the whole year.
    pub whole: bool,
}

impl YearPart {
    /// A spreadsheet column for the year: `Sales before GST 2025-26`, with its days when the
    /// report holds only part of it.
    pub fn column(&self, what: &str) -> String {
        if self.whole { format!("{what} {}", self.label) } else { format!("{what} {} ({} to {})", self.label, fmt_date(self.from), fmt_date(self.to)) }
    }
}

/// The financial years `from` to `to` touches, oldest first, each cut to those days: the
/// yearly totals beside a report over several years (PRD §19.5 lifetime insights).
pub fn year_parts(from: time::Date, to: time::Date, fy_start: Month) -> Vec<YearPart> {
    let mut out = Vec::new();
    let mut day = from;
    while day <= to {
        let (label, start) = financial_year(day, fy_start);
        let next = time::Date::from_calendar_date(start.year() + 1, start.month(), 1).unwrap_or(to);
        let end = next.previous_day().unwrap_or(to);
        out.push(YearPart { label, from: day, to: end.min(to), whole: day == start && end <= to });
        if next <= day {
            break;
        }
        day = next;
    }
    out
}

/// The shop's first month of the financial year.
fn fy_start(store: &Store) -> Month {
    Month::try_from(store.company().map(|c| c.fy_start_month).unwrap_or(4)).unwrap_or(Month::April)
}

/// An amount to the nearest rupee, as `₹1,20,000`: short enough for the yearly line under a
/// row, whose exact amounts are in the spreadsheet.
pub fn whole_rupees(p: Paise) -> String {
    let r = retail_domain::money::div_round(p.0 as i128, 100);
    format!("{}₹{}", if r < 0 { "-" } else { "" }, retail_domain::money::group_indian(r.unsigned_abs()))
}

/// Each year's amount, oldest first, for the line under a row: `2024-25 ₹1,200 · 2025-26
/// ₹3,400`. Years with nothing are left out.
fn years_text(parts: &[YearPart], amounts: &[Paise]) -> String {
    parts.iter().zip(amounts).filter(|(_, a)| !a.is_zero()).map(|(p, a)| format!("{} {}", p.label, whole_rupees(*a))).collect::<Vec<_>>().join(" · ")
}

/// The Period menu's choice on the screen: its days and how summaries name them, or what is
/// wrong with the typed days. From and to start at this financial year so far.
fn period(ctx: &Shared, idx: i32) -> Result<(time::Date, time::Date, String), String> {
    let m = ctx.store.borrow().company().map(|c| c.fy_start_month).unwrap_or(4);
    let fy_start = Month::try_from(m).unwrap_or(Month::April);
    let t = today();
    match idx {
        P_ALL => Ok(all_time(ctx.store.borrow().first_record_date().ok().flatten(), t)),
        P_DATES => {
            let ui = ctx.ui();
            let a = ui.global::<Admin>();
            if a.get_r_from().trim().is_empty() && a.get_r_to().trim().is_empty() {
                let (from, to, _) = period_range(P_YEAR, t, fy_start);
                a.set_r_from(display_date(from).into());
                a.set_r_to(display_date(to).into());
            }
            chosen_dates(&a.get_r_from(), &a.get_r_to(), t)
        }
        _ => Ok(period_range(idx, t, fy_start)),
    }
}

/// The Sales switch: by day (or by month), by item, returns and cancellations, and bought
/// against sold.
pub const S_DAYS: i32 = 0;
pub const S_ITEMS: i32 = 1;
pub const S_RETURNS: i32 = 2;
pub const S_BOUGHT: i32 = 3;
/// Customer reports (Customers PRD §10), with their own menu ([`ReportSpec::cust`]).
pub const S_CUSTOMERS: i32 = 4;

/// Sales → By day → Show: each day, each month of a financial year, or each financial year.
pub const SPAN_DAY: i32 = 0;
pub const SPAN_MONTH: i32 = 1;
pub const SPAN_YEAR: i32 = 2;

/// Sales → Returns → Show (Returns PRD §16): every return, then the insights, in the menu's
/// order in admin.slint. "Held now" is as of today; the others cover the period.
const RETURN_TITLES: [&str; 7] = ["Returns and cancellations", "Returns by reason", "Returns by item", "Vendor claims", "Held items", "Refunds and credits", "Returns outside the usual rules"];
const RETURN_FILES: [&str; 7] = ["returns-and-cancellations", "returns-by-reason", "returns-by-item", "vendor-claims", "held-items", "refunds-and-credits", "returns-outside-the-usual-rules"];
/// The Show menu's held-now view, which is as of today.
pub const RET_HELD: i32 = 4;

/// One detail a report cut by product details keeps (PRD §19.5): brand Biba, size M. A
/// report keeps any mix of them (the user, 2026-11-27).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub cut: ItemCut,
    /// The store's key for the group ([`retail_store::cuts::Only`]).
    pub key: String,
    /// The group as the report names it: "Biba", "M", "Under ₹500".
    pub name: String,
}

/// Group by positions in [`ItemCut::ALL`]: where the stock menus start.
pub const CUT_VARIANT: i32 = 1;
/// Value on a date starts by item name (Saree, Vest); it started by section until section
/// and category were dropped on 2026-11-21.
pub const CUT_ITEM_NAME: i32 = 3;

/// How the Period menu's choices are named on a printed report.
const PERIOD_NAMES: [&str; 7] = ["Today", "Yesterday", "This month", "Last month", "This financial year", "All time", "Chosen dates"];

/// Which report to build and for when: the Reports screen's switches, or one report of a
/// year-end pack. The switch fields follow the screen's switch order.
#[derive(Debug, Clone)]
pub struct ReportSpec {
    pub report: i32,
    pub sales: i32,
    /// Discount Watch's Group by menu: Reason, Cashier, then each cut in [`ItemCut::ALL`]'s
    /// order ([`DiscountGroup::from_index`]).
    pub group: i32,
    pub gst: i32,
    pub stock: i32,
    pub low_only: bool,
    /// Sales → By item and Bought against sold: the Group by menu's choice (PRD §19.5), as
    /// an index into [`ItemCut::ALL`].
    pub cut: i32,
    /// Stock → On hand and Slow stock: their Group by choice, each size and colour at first.
    pub stock_cut: i32,
    /// Stock → Value on a date: its Group by choice, by section at first.
    pub val_cut: i32,
    /// Books → Expenses: the head whose expenses are shown; empty for every head.
    pub within: String,
    /// The details a report cut by product details keeps, in the order they were added
    /// ([`ReportSpec::kept`]).
    pub kept: Vec<Kept>,
    /// Sales → By day → Show: [`SPAN_DAY`], [`SPAN_MONTH`] (each month of a financial year,
    /// the year being `from` to `to`), or [`SPAN_YEAR`] (every financial year side by side).
    pub span: i32,
    /// Sales by year: each year counts only the days the running year has had.
    pub same_days: bool,
    /// Whether Reports → Sales and Purchases by vendor take in the old program's records
    /// (switch-over module §4): on the screen, but not in the year-end pack, which follows
    /// the books.
    pub old: bool,
    pub acct: i32,
    pub ledger: i32,
    pub book: i32,
    pub slow: i32,
    /// Sales → Customers: new and returning, top customers, or reminders sent.
    pub cust: i32,
    /// Sales → Returns: its Show menu, every return at first.
    pub ret: i32,
    /// Discount Watch: how each discount turned out instead of where they went.
    pub outcomes: bool,
    /// Discount Watch → Highest discounts (2026-12-03): the top groups of each main detail.
    pub tops: bool,
    /// Discount Watch's Sort: highest share off first instead of most rupees off.
    pub pct_sort: bool,
    /// Reports → Purchases: by vendor (0), what you bought (1), or every vendor bill (2).
    pub purch: i32,
    /// Purchases → What you bought: its Group by choice, as an index into [`ItemCut::ALL`].
    pub purch_cut: i32,
    /// The Period menu's choice the days came from, to set the days before beside them
    /// ([`before_span`]); -1 when they did not come from the menu (the year-end pack).
    pub period: i32,
    /// The period of a report over time, how its summary names it ("financial year
    /// 2025-26"), and how the printed page names it ("This financial year").
    pub from: time::Date,
    pub to: time::Date,
    pub label: String,
    pub period_name: String,
    /// The day of a report "as of" a day: balance sheet, trial balance, dues by age, and
    /// the stock valuation.
    pub as_of: time::Date,
    pub owner: bool,
    /// Whether Discount Watch carries the yearly discount budget (PRD §12): for the owner
    /// and the accountant, not cashiers.
    pub budget: bool,
    /// The details the owner added for products (Fabric, Weave…), which follow the fixed
    /// cuts on every Group by menu ([`ItemCut::menu`]).
    pub kinds: Vec<String>,
    /// Activity (Users and Access PRD §11): what happened (0) or By person (1); whose (a
    /// person's id, None for everyone) and what kind (None for everything).
    pub act_view: i32,
    pub act_who: Option<i64>,
    pub act_kind: Option<retail_store::oversight::ActivityKind>,
}

impl ReportSpec {
    /// One report for the period `from` to `to`, with "as of" reports at the end of `to`.
    pub fn new(report: i32, from: time::Date, to: time::Date, label: &str, period_name: &str) -> Self {
        ReportSpec {
            report,
            sales: 0,
            group: 0,
            gst: 0,
            stock: 0,
            low_only: false,
            cut: 0,
            stock_cut: CUT_VARIANT,
            val_cut: CUT_ITEM_NAME,
            within: String::new(),
            kept: Vec::new(),
            span: SPAN_DAY,
            same_days: false,
            old: false,
            acct: 0,
            ledger: 0,
            book: 0,
            slow: 1,
            cust: 0,
            ret: 0,
            outcomes: false,
            tops: false,
            pct_sort: false,
            purch: 0,
            purch_cut: 0,
            period: -1,
            from,
            to,
            label: label.into(),
            period_name: period_name.into(),
            as_of: to,
            owner: true,
            budget: true,
            kinds: Vec::new(),
            act_view: 0,
            act_who: None,
            act_kind: None,
        }
    }

    /// Whether the report is cut by a product detail (PRD §19.5): Sales → By item, Bought
    /// against sold, Discount Watch grouped by anything but reason or cashier, and Stock on
    /// hand, Value on a date, and Slow stock.
    pub fn has_cut(&self) -> bool {
        match self.report {
            0 => self.sales == S_ITEMS || self.sales == S_BOUGHT,
            1 => !self.outcomes && (self.tops || self.group >= 2),
            4 => self.stock != 1,
            R_PURCHASES => self.purch == 1,
            _ => false,
        }
    }

    /// The Group by choice of the report, by a product detail.
    pub fn item_cut(&self) -> ItemCut {
        ItemCut::at(self.cut_choice(), &self.kinds)
    }

    /// The Group by choice as a place in [`ItemCut::ALL`].
    pub fn cut_choice(&self) -> i32 {
        match self.report {
            1 => self.group - 2,
            4 if self.stock == 2 => self.val_cut,
            4 => self.stock_cut,
            R_PURCHASES => self.purch_cut,
            _ => self.cut,
        }
    }

    /// Whether this is Discount Watch → Highest discounts.
    pub fn is_tops(&self) -> bool {
        self.report == 1 && self.tops && !self.outcomes
    }

    /// Whether the Group by choice is the one the report starts with, whose name and file
    /// name stay as they were before Group by: each item on Sales and Bought against sold,
    /// each size and colour on Stock on hand and Slow stock, by item name on Value on a date.
    /// Discount Watch starts by reason.
    fn first_cut(&self) -> bool {
        let first = match self.report {
            1 => return false,
            4 if self.stock == 2 => CUT_ITEM_NAME,
            4 => CUT_VARIANT,
            _ => 0,
        };
        self.cut_choice() == first
    }

    /// Books → Expenses opened to one head's expenses (its name in `within`).
    pub fn is_expense_head(&self) -> bool {
        self.report == 8 && self.book == 3 && !self.within.is_empty()
    }

    /// The details kept, on a report cut by product details; none on any other.
    pub fn kept(&self) -> &[Kept] {
        if self.has_cut() { &self.kept } else { &[] }
    }

    /// The details kept, as the store takes them.
    pub fn only(&self) -> Only {
        Only(self.kept().iter().map(|k| (k.cut.clone(), k.key.clone())).collect())
    }

    /// The details kept as a title names them, "Brand Biba, size M"; None when none are.
    pub fn kept_title(&self) -> Option<String> {
        let parts: Vec<String> = self.kept().iter().enumerate().map(|(i, k)| {
            let t = group_title(&k.cut, &k.name);
            if i == 0 { t } else { lower_first(&t) }
        }).collect();
        (!parts.is_empty()).then(|| parts.join(", "))
    }

    /// Sets the Group by choice, as a place on the cut menu ([`ReportSpec::item_cut`]).
    pub fn set_cut_choice(&mut self, i: i32) {
        match self.report {
            1 => (self.group, self.tops) = (i + 2, false),
            4 if self.stock == 2 => self.val_cut = i,
            4 => self.stock_cut = i,
            R_PURCHASES => self.purch_cut = i,
            _ => self.cut = i,
        }
    }

    /// Whether the rows are groups that open to their items.
    pub fn shows_groups(&self) -> bool {
        self.has_cut() && !self.is_tops() && self.item_cut().is_group()
    }

    /// Whether the report covers a period (the Period menu is shown) rather than a day.
    /// Mirrors the condition in admin.slint.
    pub fn has_period(&self) -> bool {
        match self.report {
            0 => !(self.sales == S_RETURNS && self.ret == RET_HELD) && !self.is_by_year(),
            1..=3 | 5 | 8 | 9 | R_PURCHASES => true,
            4 => self.stock == 1,
            7 => self.acct == 3,
            _ => false,
        }
    }

    /// Whether the Period menu is on screen for the report: a period of its own, not Sales by
    /// month, whose Financial year menu takes its place. Mirrors `period-shown` in admin.slint.
    pub fn uses_period_menu(&self) -> bool {
        self.has_period() && !self.is_by_month()
    }

    /// Whether this is Reports → Stock → Value on a date.
    pub fn is_valuation(&self) -> bool {
        self.report == 4 && self.stock == 2
    }

    /// Whether this is Reports → Sales → By day showing each month of a financial year.
    pub fn is_by_month(&self) -> bool {
        self.report == 0 && self.sales == S_DAYS && self.span == SPAN_MONTH
    }

    /// Whether this is Reports → Sales → By day showing each financial year (Sales by year).
    pub fn is_by_year(&self) -> bool {
        self.report == 0 && self.sales == S_DAYS && self.span == SPAN_YEAR
    }
}

/// A built report: the summary, column headings, and rows the Reports screen shows, which
/// are also what prints and what the spreadsheet holds.
#[derive(Debug, Clone, Default)]
pub struct ReportView {
    pub summary: String,
    pub h_title: String,
    pub h_a: String,
    pub h_b: String,
    pub h_c: String,
    /// Wide reports only: a column before h_c and one after it (Sales by item: Discount and
    /// Margin).
    pub h_d: String,
    pub h_e: String,
    pub rows: Vec<ListRow>,
    /// A report whose details each deserve a column in the spreadsheet makes its own;
    /// otherwise the spreadsheet is the screen's columns (see [`report_csv`]).
    pub csv: Option<String>,
    /// Whether the rows' `bar` is drawn (Sales by month).
    pub bars: bool,
    /// Account ledger only: the accounts to choose from, and the one shown.
    pub ledger_options: Vec<String>,
    pub ledger: i32,
    /// Rows worth a look, found by the rules in [`crate::explain`] while the rows are built.
    pub looks: Vec<crate::explain::Look>,
    /// Rows that are groups of items (PRD §19.5): each group's key and name, the row's id
    /// being its place here.
    pub groups: Vec<(String, String)>,
    /// Discount Watch → Highest discounts: each group's place on the Group by menu, beside
    /// `groups`; a heading row has an empty key and opens the whole detail.
    pub group_cuts: Vec<i32>,
    /// Rows with an id open something of their own (Every vendor bill opens the bill).
    pub opens: bool,
    /// The headline figures over the table (2026-12-03), most important first.
    pub kpis: Vec<Kpi>,
}

impl ReportView {
    fn set_summary(&mut self, s: String) {
        self.summary = s;
    }
    fn set_h_title(&mut self, s: String) {
        self.h_title = s;
    }
    fn set_h_a(&mut self, s: String) {
        self.h_a = s;
    }
    fn set_h_b(&mut self, s: String) {
        self.h_b = s;
    }
    fn set_h_c(&mut self, s: String) {
        self.h_c = s;
    }
    fn set_h_d(&mut self, s: String) {
        self.h_d = s;
    }
    fn set_h_e(&mut self, s: String) {
        self.h_e = s;
    }
    fn set_rows(&mut self, rows: Vec<ListRow>) {
        self.rows = rows;
    }
}

/// The Group by menus' choices: the fixed cuts, then each detail the owner added for
/// products (PRD §19.5). Set only when the owner's details changed, so an open menu is not
/// rebuilt.
fn show_cut_names(a: &Admin, kinds: &[String]) {
    let names = ItemCut::labels(kinds);
    let now = a.get_r_cut_names();
    use slint::Model;
    if now.row_count() == names.len() && (0..names.len()).all(|i| now.row_data(i).is_some_and(|n| n.as_str() == names[i])) {
        return;
    }
    a.set_r_cut_names(fmt::strings(names));
}

/// Settings → Price lists (PRD §12): each list with its share off, how many customers are
/// on it, and whether it is started.
pub fn refresh_price_lists(ctx: &Shared) {
    let lists = ctx.store.borrow().price_lists().unwrap_or_default();
    ctx.ui().global::<Admin>().set_pl_rows(fmt::model(
        lists
            .into_iter()
            .map(|l| row(l.id, l.name, "", format!("{}% off", pct(l.off_bps)), fmt::plural(l.customers, "customer", "customers"), "", if l.active { "On" } else { "Stopped" }, if l.active { "success" } else { "" }))
            .collect(),
    ));
}

/// Saves the name and share typed: a new list, or a new share for the list of that name.
fn save_price_list(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let off = match Paise::parse(a.get_pl_off().trim().trim_end_matches('%')) {
        Ok(p) => p.0,
        Err(_) => return a.set_pl_error("Type the share off as a number, like 10".into()),
    };
    let name = a.get_pl_name().to_string();
    let user = ctx.actor();
    let same = ctx.store.borrow().price_lists().unwrap_or_default().into_iter().find(|l| retail_store::cuts::detail_key(&l.name) == retail_store::cuts::detail_key(&name));
    let r = match &same {
        Some(l) => ctx.store.borrow_mut().edit_price_list(&user, l.id, &l.name, off, l.active).map(|_| l.id),
        None => ctx.store.borrow_mut().add_price_list(&user, &name, off),
    };
    match r {
        Ok(_) => {
            a.set_pl_name("".into());
            a.set_pl_off("".into());
            a.set_pl_error("".into());
            ctx.toast(if same.is_some() { "Price list changed" } else { "Price list made. Put customers on it with Edit details on their page." }, "success");
        }
        Err(e) => a.set_pl_error(e.to_string().into()),
    }
    refresh_price_lists(ctx);
}

/// Shows everything again: no expense head opened, and no product details kept.
pub fn show_all(a: &Admin) {
    a.set_r_within("".into());
    a.set_r_kept(fmt::model(Vec::new()));
}

/// Keeps one more detail on the Reports screen, as Show only does: the group `key` named
/// `name` of `cut` (demo scenes and the self-test).
pub fn show_only(ctx: &Shared, cut: &ItemCut, key: &str, name: &str) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let spec = screen_spec(ctx);
    keep(&a, &spec, cut.index(&spec.kinds), key, name, -1);
}

/// The groups of `cut` the report on screen has with the other details kept, best first:
/// each group's key and name (demo scenes and the self-test).
pub fn groups_on_screen(ctx: &Shared, cut: &ItemCut) -> Vec<(String, String)> {
    let kinds = screen_spec(ctx).kinds;
    filter_values(ctx, cut.index(&kinds))
}

/// Where the product details start on the Group by menu, after Each item and Each size &
/// colour: what Show only offers.
const FIRST_DETAIL: i32 = 2;

/// Keeps one more detail on the Reports screen: the group `key` named `name` of the cut at
/// `cut` on the Group by menu, in place of any detail of that cut kept before. `back` is the
/// Group by choice to go back to (clicking a row of groups), or -1 (Show only).
fn keep(a: &Admin, spec: &ReportSpec, cut: i32, key: &str, name: &str, back: i32) {
    // "Brand: Biba", but "No brand" alone.
    let label = if name.starts_with("No ") || name == retail_store::cuts::SERVICES_NAME { name.to_string() } else { format!("{}: {name}", ItemCut::at(cut, &spec.kinds).label()) };
    let mut kept: Vec<KeptFilter> = a.get_r_kept().iter().filter(|k| k.cut != cut).collect();
    kept.push(KeptFilter { cut, key: key.into(), name: name.into(), label: label.into(), back });
    a.set_r_kept(fmt::model(kept));
}

/// Sets the Group by choice of the report on screen, as a place on the cut menu.
fn set_screen_cut(a: &Admin, i: i32) {
    match a.get_report() {
        1 => {
            a.set_r_group(i + 2);
            a.set_r_tops(false);
        }
        4 if a.get_r_stock() == 2 => a.set_r_val_cut(i),
        4 => a.set_r_stock_cut(i),
        R_PURCHASES => a.set_r_purch_cut(i),
        _ => a.set_r_cut(i),
    }
}

/// The groups of the cut at `cut` on the Group by menu that the report on screen has, with
/// the other details kept, in the report's order (best sellers or biggest value first): each
/// group's key and name, for Show only.
fn filter_values(ctx: &Shared, cut: i32) -> Vec<(String, String)> {
    let mut spec = screen_spec(ctx);
    spec.kept.retain(|k| k.cut != ItemCut::at(cut, &spec.kinds));
    spec.set_cut_choice(cut);
    screen_view(ctx, &spec).groups
}

/// Show only's values for the detail chosen, and a line on what they are.
fn show_filter_values(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let spec = screen_spec(ctx);
    let cut = a.get_rf_cut() + FIRST_DETAIL;
    let what = ItemCut::at(cut, &spec.kinds);
    let values = filter_values(ctx, cut);
    let others = spec.kept().iter().any(|k| k.cut != what);
    let with = if others { " with the other details kept" } else { "" };
    a.set_rf_note(
        match values.len() {
            0 => format!("This report has no {}{with}.", what.plural()),
            n => format!("{} in this report{with}.", fmt::plural(n as i64, &what.name(), &what.plural())),
        }
        .into(),
    );
    // On the one already kept, when there is one.
    let at = spec.kept().iter().find(|k| k.cut == what).and_then(|k| values.iter().position(|(key, _)| *key == k.key)).unwrap_or(0);
    a.set_rf_values(fmt::model(values.into_iter().map(|(_, name)| slint::SharedString::from(name)).collect()));
    a.set_rf_value(at as i32);
}

/// The report the Reports screen's switches choose. The stock valuation's day comes from
/// its date field, or today while the field does not hold a usable day.
pub(crate) fn screen_spec(ctx: &Shared) -> ReportSpec {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    // Days typed wrongly show their problem in place of the report (screen_date_problem).
    let (from, to, label) = period(ctx, a.get_period()).unwrap_or_else(|_| (today(), today(), "today".into()));
    let kinds = ctx.store.borrow().detail_kinds().unwrap_or_default();
    let mut spec = ReportSpec {
        report: a.get_report(),
        sales: a.get_r_sales(),
        group: a.get_r_group(),
        // Purchases by vendor moved to Reports → Purchases; GST shows sales GST.
        gst: 0,
        stock: a.get_r_stock(),
        low_only: a.get_r_low_only(),
        cut: a.get_r_cut(),
        stock_cut: a.get_r_stock_cut(),
        val_cut: a.get_r_val_cut(),
        within: a.get_r_within().into(),
        kept: a.get_r_kept().iter().map(|k| Kept { cut: ItemCut::at(k.cut, &kinds), key: k.key.into(), name: k.name.into() }).collect(),
        span: a.get_r_span(),
        same_days: a.get_r_same_days(),
        old: true,
        acct: a.get_r_acct(),
        ledger: a.get_r_ledger(),
        book: a.get_r_book(),
        slow: a.get_r_slow(),
        cust: a.get_r_cust(),
        ret: a.get_r_ret(),
        outcomes: a.get_r_outcomes(),
        tops: a.get_r_tops(),
        pct_sort: a.get_r_sort() == 1,
        purch: a.get_r_purch(),
        purch_cut: a.get_r_purch_cut(),
        period: a.get_period(),
        from,
        to,
        label,
        period_name: PERIOD_NAMES[a.get_period().clamp(0, PERIOD_NAMES.len() as i32 - 1) as usize].into(),
        as_of: today(),
        owner: ctx.is_owner(),
        budget: ctx.user().is_some_and(|u| u.is_owner() || u.is_accountant()),
        kinds: kinds.clone(),
        act_view: a.get_r_act_view(),
        act_who: activity_people(ctx).get((a.get_r_act_who() - 1).max(-1) as usize).filter(|_| a.get_r_act_who() > 0).map(|(id, _)| *id),
        act_kind: retail_store::oversight::ActivityKind::ALL.get((a.get_r_act_kind() - 1).max(-1) as usize).filter(|_| a.get_r_act_kind() > 0).copied(),
    };
    if spec.is_valuation() {
        spec.as_of = valuation_date(ctx).unwrap_or_else(|_| today());
    }
    if spec.is_by_year() {
        // Every year up to today; no Period menu.
        let years = crate::year_pack::sales_years(&ctx.store.borrow());
        spec.from = years.last().map(|y| y.from).unwrap_or(spec.from);
        (spec.to, spec.as_of) = (today(), today());
        (spec.label, spec.period_name) = ("every financial year".into(), "Every financial year".into());
    }
    if spec.is_by_month() {
        // The Financial year menu takes the Period menu's place, with the old program's
        // years.
        let years = crate::year_pack::sales_years(&ctx.store.borrow());
        let y = &years[(a.get_r_year().max(0) as usize).min(years.len() - 1)];
        (spec.from, spec.to, spec.label, spec.period_name) = (y.from, y.to, y.words(), y.name());
        spec.as_of = y.to;
    }
    spec
}

/// A logged action in plain words.
fn activity_label(action: &str) -> String {
    match action {
        "sale.finalize" => "Bill made".into(),
        "sale.negative_stock_override" => "Owner allowed selling without stock".into(),
        "sale.below_floor_override" => "Owner allowed a price below the safe price".into(),
        "sale.credit_limit_override" => "Owner allowed dues over the customer's limit".into(),
        "sale.discount_override" => "Owner allowed a discount over the person's share".into(),
        "sale.cancel" => "Bill cancelled".into(),
        "sale.return" => "Items returned".into(),
        "sale.return_outside_window" => "Owner accepted a late return".into(),
        "bill.line_removed" => "Taken off a bill before finishing".into(),
        "bill.held_at_lock" => "Bill held when the app locked".into(),
        "purchase.post" => "Vendor bill added to stock".into(),
        "purchase.return" => "Goods sent back to vendor".into(),
        "payment.receive_due" => "Dues collected".into(),
        "payment.vendor" => "Vendor paid".into(),
        "day.close" => "Day closed".into(),
        "payment.worker" => "Tailor or cutter paid".into(),
        "expense.record" => "Expense recorded".into(),
        "stock.own_use" => "Own use / gift recorded".into(),
        "stock.adjust" => "Stock corrected".into(),
        "stock.count.start" => "Stock count started".into(),
        "stock.count" => "Stock count finished".into(),
        "stock.count.discard" => "Stock count discarded".into(),
        "stock.opening" => "Opening stock added".into(),
        "tailoring.create" => "Stitching order booked".into(),
        "tailoring.deliver" => "Stitching order handed over".into(),
        "tailoring.cancel" => "Stitching order cancelled".into(),
        "variant.price" => "Price changed".into(),
        "discount_budget.set" => "Discount budget set".into(),
        "user.sign_in" => "Signed in".into(),
        "user.wrong_pin" => "Wrong PIN at the sign-in screen".into(),
        "user.wrong_owner_pin" => "Wrong owner's PIN typed to approve".into(),
        "user.owner_pin_right" => "Owner's PIN right again after wrong ones".into(),
        "user.allowances" => "What a person may do changed".into(),
        "settings.auto_lock" => "Lock times changed".into(),
        "settings.update_checks" => "Looking for updates switched".into(),
        "app.update" => "Update installed".into(),
        "add_festival" => "Festival date added".into(),
        "add_item_pair" => "Items that go together added".into(),
        "backup.second_folder" => "Second backup folder chosen".into(),
        "bank.add" => "Bank account added".into(),
        "bank.default" => "Main bank account changed".into(),
        "bank.edit" => "Bank account changed".into(),
        "barcode.attach" => "Barcode added to an item".into(),
        "books.opening_balances" => "Opening balances entered".into(),
        "claim_sale_funding" => "Sale support claimed from a vendor".into(),
        "company.create" => "Shop set up".into(),
        "company.update" => "Shop details changed".into(),
        "credit.usual_limit" => "Usual dues limit changed".into(),
        "customer.credit_limit" => "Customer's dues limit changed".into(),
        "customer.details" => "Customer details changed".into(),
        "customer.export" => "Customer list saved".into(),
        "customer.merge" => "Customers merged".into(),
        "customer.offers" => "Customer's offers choice changed".into(),
        "customer.price_list" => "Customer put on a price list".into(),
        "customer.remove" => "Customer removed".into(),
        "customer.save" => "Customer saved".into(),
        "customers.export" => "Customer list saved".into(),
        "detail.add_kind" => "New detail added to the lists".into(),
        "detail.remove_kind" => "Detail removed from the lists".into(),
        "discount_budget.category" => "Item discount budget set".into(),
        "drawer.count" => "Drawer counted".into(),
        "expense" => "Expense recorded".into(),
        "expense.file_add" => "Receipt photo added to an expense".into(),
        "expense.file_remove" => "Receipt photo removed from an expense".into(),
        "import.lists" => "List values added from a spreadsheet".into(),
        "job_type.save" => "Stitching work type saved".into(),
        "offers.list" => "Offer reminders made".into(),
        "old_records.import" => "Old program's records brought in".into(),
        "opening_balance.add" => "Old dues added".into(),
        "policy.no_bill" => "Returns without a bill changed".into(),
        "policy.returns" => "Returns policy changed".into(),
        "price_list.add" => "Price list added".into(),
        "price_list.edit" => "Price list changed".into(),
        "product.create" => "Product added".into(),
        "product.stop_reorder" => "Reordering stopped".into(),
        "product.reorder_again" => "Reordering started again".into(),
        "product.update" => "Product details changed".into(),
        "purchase.delete_draft" => "Vendor bill draft deleted".into(),
        "purchase.draft" => "Vendor bill draft saved".into(),
        "purchase.file_add" => "Bill photo added to a vendor bill".into(),
        "purchase.file_remove" => "Bill photo removed from a vendor bill".into(),
        "reminder.skip" => "Reminder skipped".into(),
        "reminders.days" => "Reminder days changed".into(),
        "reminders.message" => "Reminder message changed".into(),
        "remove_festival" => "Festival date removed".into(),
        "remove_item_pair" => "Items that go together removed".into(),
        "remove_sale_template" => "Sale template removed".into(),
        "reorder.draft" => "Order draft made from What should I order?".into(),
        "sale.exchange_refund" => "Exchange difference paid back".into(),
        "sale.review" => "Sale reviewed".into(),
        "sale_campaign.approve" => "Sale approved".into(),
        "sale_campaign.change" => "Sale changed".into(),
        "sale_campaign.end" => "Sale ended".into(),
        "sale_campaign.keep" => "Sale kept after review".into(),
        "sale_campaign.pause" => "Sale paused".into(),
        "sale_campaign.resume" => "Sale restarted".into(),
        "save_sale_template" => "Sale template saved".into(),
        "settings.shop_hours" => "Shop hours changed".into(),
        "stock.held_move" => "Held item moved".into(),
        "stock.held_resolve" => "Held item sorted out".into(),
        "stock.shelf" => "Pieces already in the shop added".into(),
        "tag_layout.save" => "Tag design changed".into(),
        "tags.printed" => "Price tags printed".into(),
        "tailoring.assign" => "Stitching work given to a tailor or cutter".into(),
        "tailoring.status" => "Stitching order moved along".into(),
        "tax_rule.save" => "GST rate changed".into(),
        "upi.add" => "UPI ID added".into(),
        "upi.cashier" => "UPI ID's counter use changed".into(),
        "upi.default" => "Counter UPI ID changed".into(),
        "upi.move_old" => "Old UPI money moved to the bank".into(),
        "upi.remove" => "UPI ID removed".into(),
        "upi.settle" => "UPI payment marked received".into(),
        "upi.settlement" => "UPI payment settled".into(),
        "upi.tested" => "UPI ID tested".into(),
        "user.change_pin" => "PIN changed".into(),
        "user.create" => "Person added".into(),
        "user.recovered_pin" => "PIN chosen again with the recovery code".into(),
        "user.recovery_code" => "Recovery code made".into(),
        "user.reset_pin" => "PIN reset by the owner".into(),
        "user.sign_in_outside_hours" => "Signed in outside shop hours".into(),
        "user.switch_on" => "Person switched on".into(),
        "user.phone_paired" => "Phone paired".into(),
        "user.phone_removed" => "Phone removed".into(),
        "user.switch_off" => "Person switched off".into(),
        "variant.create" => "Size or colour added".into(),
        "variant.resume" => "Item back on sale".into(),
        "variant.stop" => "Item stopped".into(),
        "vendor.save" => "Vendor saved".into(),
        "vendor.terms" => "Vendor terms changed".into(),
        "vendor_claim.debit_note" => "Claim settled by a debit note".into(),
        "vendor_claim.open" => "Claim opened with a vendor".into(),
        "vendor_claim.refused" => "Vendor refused a claim".into(),
        "vendor_claim.replaced" => "Vendor replaced a claimed piece".into(),
        "worker.save" => "Tailor or cutter saved".into(),
        other => {
            let t = other.replace(['.', '_'], " ");
            let mut c = t.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

/// The people on the activity log's Who menu, after Everyone: each person who uses the app.
fn activity_people(ctx: &Shared) -> Vec<(i64, String)> {
    ctx.store.borrow().people().unwrap_or_default().into_iter().map(|p| (p.user.id, p.user.name)).collect()
}

/// The Who and What menus of Reports → Activity.
fn show_activity_menus(ctx: &Shared, a: &Admin) {
    let who: Vec<String> = std::iter::once("Everyone".to_string()).chain(activity_people(ctx).into_iter().map(|(_, n)| n)).collect();
    use slint::Model;
    let now = a.get_r_act_who_names();
    if now.row_count() != who.len() || (0..who.len()).any(|i| now.row_data(i).is_none_or(|n| n.as_str() != who[i])) {
        a.set_r_act_who_names(fmt::strings(who));
    }
    if a.get_r_act_kind_names().row_count() == 0 {
        a.set_r_act_kind_names(fmt::strings(std::iter::once("Everything".to_string()).chain(retail_store::oversight::ActivityKind::ALL.iter().map(|k| k.label().to_string()))));
    }
}

/// What is wrong with the screen's stock valuation date, or with the days typed for Choose
/// dates; Ok for any other report.
fn screen_date_problem(ctx: &Shared, spec: &ReportSpec) -> Result<(), String> {
    if spec.is_valuation() {
        return valuation_date(ctx).map(|_| ());
    }
    let a = ctx.ui().global::<Admin>().get_period();
    if spec.uses_period_menu() && a == P_DATES { period(ctx, a).map(|_| ()) } else { Ok(()) }
}

/// The report the screen's switches choose, as built, or what is wrong with its date: the
/// report's own headings with no rows.
fn screen_view(ctx: &Shared, spec: &ReportSpec) -> ReportView {
    match screen_date_problem(ctx, spec) {
        Ok(()) => build_report(&ctx.store.borrow(), spec),
        Err(e) if spec.is_valuation() => ReportView { summary: e, h_title: "Item".into(), h_a: "Quantity".into(), h_b: "Average cost".into(), h_c: "Value at cost".into(), ..Default::default() },
        Err(e) => {
            let v = build_report(&ctx.store.borrow(), spec);
            ReportView { summary: e, h_title: v.h_title, h_a: v.h_a, h_b: v.h_b, h_c: v.h_c, ..Default::default() }
        }
    }
}

/// Opens "What do these numbers mean?" for the report on screen (PRD §19.4 Explain this
/// report).
pub fn show_explain(ctx: &Shared) {
    let spec = screen_spec(ctx);
    let view = screen_view(ctx, &spec);
    let ex = crate::explain::explain(&ctx.store.borrow(), &spec, &view);
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    a.set_ex_title(ex.title.into());
    a.set_ex_about(ex.about.into());
    a.set_ex_terms(fmt::model(ex.terms.into_iter().map(|(term, meaning)| row(0, term, meaning, "", "", "", "", "")).collect()));
    a.set_ex_looks(fmt::model(ex.looks.into_iter().map(|l| row(0, l.text, "", "", "", "", "", if l.advice { "advice" } else { "" })).collect()));
    a.set_ex_more(ex.more.into());
    a.set_ex_checked(ex.checked.into());
    a.set_ex_open(true);
}

pub fn refresh_report(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let spec = screen_spec(ctx);
    let view = screen_view(ctx, &spec);
    a.set_r_summary(view.summary.into());
    a.set_r_h_title(view.h_title.into());
    a.set_r_h_a(view.h_a.into());
    a.set_r_h_b(view.h_b.into());
    a.set_r_h_c(view.h_c.into());
    a.set_r_h_d(view.h_d.into());
    a.set_r_h_e(view.h_e.into());
    a.set_r_rows(fmt::model(view.rows));
    a.set_r_kpis(fmt::model(view.kpis));
    a.set_r_bars(view.bars);
    a.set_r_drill(!view.groups.is_empty() || view.opens);
    let bad_date = screen_date_problem(ctx, &spec).is_err();
    a.set_r_bad_date(bad_date);
    a.set_r_can_keep(spec.has_cut());
    a.set_r_tab(TAB_REPORTS.iter().position(|&r| r == spec.report).unwrap_or(0) as i32);
    // The days are always on screen, so the owner sees what the report covers and can
    // change them; typing one makes the menu Chosen dates (r_dates_edited).
    if spec.uses_period_menu() && a.get_period() != P_DATES && !bad_date {
        a.set_r_from(display_date(spec.from).into());
        a.set_r_to(display_date(spec.to).into());
    }
    a.set_r_as_of_words(
        if spec.is_by_year() { format!("Every financial year, up to today, {}", display_date(today())) } else { format!("As of today, {}", display_date(spec.as_of)) }.into(),
    );
    // Discount Watch's Show and Group by follow the report, however it was chosen.
    if spec.report == 1 {
        a.set_r_dw_view(if spec.outcomes { 3 } else if spec.tops { 0 } else if spec.group < 2 { 2 } else { 1 });
        if spec.group >= 2 {
            a.set_r_dw_cut(spec.group - 2);
        } else {
            a.set_r_dw_who(spec.group);
        }
    }
    let opened = a.get_r_kept().iter().last().filter(|k| (k.back >= 0 || k.back == BACK_TOPS) && spec.has_cut());
    a.set_r_back(if let Some(k) = opened {
        if k.back == BACK_TOPS { "Highest discounts".into() } else { format!("All {}", ItemCut::at(k.cut, &spec.kinds).plural()).into() }
    } else if spec.is_expense_head() {
        "All expenses".into()
    } else {
        "".into()
    });
    show_cut_names(&a, &spec.kinds);
    show_activity_menus(ctx, &a);
    if spec.is_by_year() {
        let (start, t) = same_days_span(ctx);
        a.set_r_same_text(format!("Only {} to {}", day_month(start), day_month(t)).into());
    }
    if spec.is_by_month() {
        let years = crate::year_pack::sales_years(&ctx.store.borrow());
        let at = a.get_r_year().clamp(0, years.len() as i32 - 1);
        a.set_r_years(fmt::strings(years.iter().map(|y| y.short_choice())));
        a.set_r_year(at);
    }
    if spec.report == 7 && spec.acct == 3 {
        a.set_r_ledger_options(fmt::strings(view.ledger_options));
        a.set_r_ledger(view.ledger);
    }
}

/// The last day of the previous financial year: 31 March for a year starting in April.
pub fn last_year_end(t: time::Date, fy_start: Month) -> time::Date {
    let (_, start) = financial_year(t, fy_start);
    start.previous_day().unwrap_or(start)
}

/// The choices on Reports → Stock → Slow stock: no sale in this many days.
pub const SLOW_DAYS: [i64; 3] = [60, 90, 180];

pub(crate) fn slow_days(choice: i32) -> i64 {
    SLOW_DAYS[choice.clamp(0, SLOW_DAYS.len() as i32 - 1) as usize]
}

/// The day the stock valuation is for, from its date field. The field starts at the last
/// financial year end (PRD §19.2), the date the accountant asks for.
pub fn valuation_date(ctx: &Shared) -> Result<time::Date, String> {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let text = a.get_r_as_of();
    if text.trim().is_empty() {
        let m = ctx.store.borrow().company().map(|c| c.fy_start_month).unwrap_or(4);
        let d = last_year_end(today(), Month::try_from(m).unwrap_or(Month::April));
        a.set_r_as_of(display_date(d).into());
        return Ok(d);
    }
    let d = retail_store::clock::parse_date(&text).map_err(|_| format!("'{}' is not a date. Type it like 31-03-2026 and press Enter.", text.trim()))?;
    if d > today() {
        return Err(format!("{} has not come yet. Pick today or an earlier day.", display_date(d)));
    }
    Ok(d)
}

fn pieces_and_metres(pieces: Qty, metres: Qty) -> String {
    let p = format!("{pieces} {}", if pieces == Qty::ONE { "piece" } else { "pieces" });
    let m = format!("{metres} {}", if metres == Qty::ONE { "metre" } else { "metres" });
    match (pieces.is_zero(), metres.is_zero()) {
        (false, true) | (true, true) => p,
        (true, false) => m,
        (false, false) => format!("{p} and {m}"),
    }
}

/// The summary line of the stock valuation, on screen and on the PDF.
/// `items` is how many the rows on screen count: sizes and colours when they list each size
/// and colour, products otherwise.
pub fn valuation_summary(v: &retail_store::reports::StockValuation, day: time::Date, items: usize) -> String {
    let when = display_date(day);
    if v.rows.is_empty() && v.books.is_zero() {
        return format!("Nothing was in stock at the end of {when}. Type another date to see the stock on that day.");
    }
    let (pieces, metres) = v.groups().iter().fold((Qty::ZERO, Qty::ZERO), |(p, m), g| (p + g.pieces, m + g.metres));
    let check = if v.matches_books() {
        "Matches the stock value in the books on that day.".to_string()
    } else {
        format!("Does not match the stock value in the books on that day ({}). Tell whoever supports the app before giving this to your accountant.", v.books.format_inr())
    };
    let held = if v.held.is_zero() { String::new() } else { format!(" Customer returns held for checking ({} at cost) are not included.", v.held.format_inr()) };
    format!(
        "Stock at the end of {when}: {} in {}, worth {} at cost (weighted average, before GST). {check}{held}",
        pieces_and_metres(pieces, metres),
        fmt::plural(items as i64, "item", "items"),
        v.total.format_inr()
    )
}

/// Whether the stock valuation prints and saves every size and colour under its group: when
/// grouped by a product detail, or when one group is opened.
fn valuation_grouped(spec: &ReportSpec) -> bool {
    !spec.kept().is_empty() || spec.item_cut().is_group()
}

/// The stock valuation as an A4 document for the accountant (PRD §19.2): grouped by a
/// product detail, each group's sizes and colours under its heading with the group's total;
/// otherwise each item, or each size and colour, as on screen; then the total.
pub fn valuation_doc(store: &Store, spec: &ReportSpec) -> retail_docs::ReportDoc {
    use retail_docs::{ReportColumn, ReportDoc, ReportRow};
    let day = spec.as_of;
    let company = store.company().ok();
    let v = store.stock_valuation_by(day, spec.item_cut(), spec.only()).unwrap_or_default();
    let col = |label: &str, right: bool, wide: bool| ReportColumn { label: label.into(), right, wide };
    let line = |cells: Vec<String>, style: &str| ReportRow { cells, style: style.into(), sub: String::new() };
    let qty = |q: Qty, metres: bool| if metres { format!("{q} m") } else { q.to_string() };
    let mut rows = Vec::with_capacity(v.rows.len() + 12);
    if valuation_grouped(spec) {
        let mut rest = v.rows.as_slice();
        for g in v.groups() {
            let (items, after) = rest.split_at(g.items);
            rest = after;
            rows.push(line(vec![g.name.clone()], "group"));
            rows.extend(items.iter().map(|r| {
                let detail = [r.size.as_str(), r.color.as_str()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                line(vec![fmt::item_name(&r.name, &r.brand), detail, r.sku.clone(), qty(r.qty, r.metres), r.average_cost().format_inr(), r.value.format_inr()], "")
            }));
            let total = match (g.pieces.is_zero(), g.metres.is_zero()) {
                (_, true) => g.pieces.to_string(),
                (true, false) => format!("{} m", g.metres),
                _ => String::new(),
            };
            rows.push(line(vec![format!("{} total", g.name), fmt::plural(g.products as i64, "item", "items"), String::new(), total, String::new(), g.value.format_inr()], "total"));
        }
    } else {
        rows.extend(v.lines.iter().map(|l| {
            let detail = [l.size.as_str(), l.colour.as_str()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
            line(vec![fmt::item_name(&l.name, &l.brand), detail, l.sku.clone(), qty(l.qty, l.metres), l.average_cost().format_inr(), l.value.format_inr()], "")
        }));
    }
    if !v.rows.is_empty() {
        let (name, value) = valuation_total(spec, &v);
        rows.push(line(vec![name, fmt::plural(valuation_items(spec, &v) as i64, "item", "items"), String::new(), String::new(), String::new(), value.format_inr()], "total"));
    }
    ReportDoc {
        shop_name: company.as_ref().map(|c| c.name.clone()).unwrap_or_default(),
        shop_gstin: company.as_ref().map(|c| c.gstin.clone()).unwrap_or_default(),
        title: cut_title(spec),
        period: format!("At the end of {}", display_date(day)),
        generated: format!("Made by Local Retail on {} at {}", display_date(today()), now_string().get(11..16).unwrap_or("")),
        summary: valuation_lead(spec, &v),
        figures: vec![],
        columns: vec![col("Item", false, true), col("Size and colour", false, false), col("Code", false, false), col("Quantity", true, false), col("Average cost", true, false), col("Value at cost", true, false)],
        rows,
        note: "Valued at weighted-average cost, before GST, from every stock movement up to the end of the day. Vendor bills count on the vendor's bill date. Quantities are pieces; fabric sold by the metre is marked m.".into(),
    }
}

/// The last line of the stock valuation: all stock, or the opened group's.
fn valuation_total(spec: &ReportSpec, v: &retail_store::reports::StockValuation) -> (String, Paise) {
    match spec.kept_title() {
        Some(t) => (format!("{t} total"), v.rows.iter().map(|r| r.value).sum()),
        None => ("Total stock value".into(), v.total),
    }
}

/// How many items the stock valuation counts: each size and colour when the screen lists
/// them, products otherwise, so the count matches the rows and their "2 items".
fn valuation_items(spec: &ReportSpec, v: &retail_store::reports::StockValuation) -> usize {
    if spec.item_cut() == ItemCut::Variant { v.rows.len() } else { v.products() }
}

/// The summary of the stock valuation on screen and on paper: all stock, checked against the
/// books, or the opened group's share of it.
fn valuation_lead(spec: &ReportSpec, v: &retail_store::reports::StockValuation) -> String {
    let Some(kept) = spec.kept_title() else { return valuation_summary(v, spec.as_of, valuation_items(spec, v)) };
    let of = |metres: bool| v.rows.iter().filter(|r| r.metres == metres).map(|r| r.qty).sum::<Qty>();
    let value: Paise = v.rows.iter().map(|r| r.value).sum();
    format!(
        "{} at the end of {}: {} in {}, worth {} at cost (weighted average, before GST), of {} in all stock.",
        kept,
        display_date(spec.as_of),
        pieces_and_metres(of(false), of(true)),
        fmt::plural(valuation_items(spec, v) as i64, "item", "items"),
        value.format_inr(),
        v.total.format_inr()
    )
}

/// Whether `from` to `to` is one whole calendar month.
fn whole_month(from: time::Date, to: time::Date) -> bool {
    from.day() == 1 && to.month() == from.month() && to.year() == from.year() && to.day() == time::util::days_in_month(to.month(), to.year())
}

/// The dates a saved report covers, for its file name: one day as `2026-11-18`, a whole
/// month as `2026-10`, anything else as `2026-04-01-to-2026-11-19`.
pub fn period_slug(from: time::Date, to: time::Date) -> String {
    if from == to {
        fmt_date(from)
    } else if whole_month(from, to) {
        format!("{:04}-{:02}", from.year(), from.month() as u8)
    } else {
        format!("{}-to-{}", fmt_date(from), fmt_date(to))
    }
}

/// File name for the report on screen as a spreadsheet, saying which period it covers.
pub fn report_file_name(ctx: &Shared) -> String {
    format!("{}.csv", report_file_stem(&screen_spec(ctx)))
}

/// File name for the report on screen as an A4 PDF: the spreadsheet's name with `.pdf`.
pub fn report_pdf_name(ctx: &Shared) -> String {
    format!("{}.pdf", report_file_stem(&screen_spec(ctx)))
}

/// The name for switch position `i` on a report, from a list in the switch's order.
fn pick<'a>(names: &[&'a str], i: i32) -> &'a str {
    names[i.clamp(0, names.len() as i32 - 1) as usize]
}

/// A report's file name without the extension: what it is and the dates it covers.
fn report_file_stem(spec: &ReportSpec) -> String {
    let cut_name;
    let name = match spec.report {
        1 if spec.is_tops() && spec.kept().is_empty() => "discount-watch-highest-discounts",
        1 if spec.is_tops() => {
            cut_name = slug(&format!("highest discounts {}", spec.kept_title().unwrap_or_default()));
            &cut_name
        }
        R_PURCHASES if spec.purch == 0 => "purchases-by-vendor",
        R_PURCHASES if spec.purch == 2 => "vendor-bills",
        _ if spec.has_cut() => {
            cut_name = cut_file_name(spec);
            &cut_name
        }
        0 if spec.is_by_month() => "sales-by-month",
        0 if spec.is_by_year() && spec.same_days => "sales-by-year-same-days",
        0 if spec.is_by_year() => "sales-by-year",
        0 if spec.sales == S_CUSTOMERS => pick(&["customers-new-and-returning", "top-customers", "reminders-sent"], spec.cust),
        0 if spec.sales == S_RETURNS => pick(&RETURN_FILES, spec.ret),
        0 => pick(&["sales", "sales-by-item", "returns-and-cancellations", "bought-against-sold"], spec.sales),
        1 if spec.outcomes => "discount-outcomes",
        1 => pick(&["discount-watch-by-reason", "discount-watch-by-cashier"], spec.group),
        2 => pick(&["gst", "purchases-by-vendor"], spec.gst),
        3 => "hsn-summary",
        4 => "stock-corrections-and-own-use",
        5 => "profit-and-loss",
        6 => "balance-sheet",
        7 => pick(&["trial-balance", "customer-dues-by-age", "vendor-dues-by-age", "account-ledger"], spec.acct),
        8 => pick(&["day-book", "cash-book", "bank-book", "expenses", "payments-by-mode", "day-closings"], spec.book),
        _ => "activity",
    };
    if spec.report == 4 && spec.stock == 3 {
        return format!("{name}-{}", fmt_date(today()));
    }
    let when = if spec.has_period() { period_slug(spec.from, spec.to) } else { fmt_date(spec.as_of) };
    format!("{name}-{when}")
}

/// The file name of a report cut by a product detail, without its dates: what it is first,
/// then the cut ("stock-by-brand") or the group opened ("sales-by-item-brand-biba"). Each
/// report's first choice keeps the name it had before Group by ("stock", "stock-valuation").
fn cut_file_name(spec: &ReportSpec) -> String {
    let cut = spec.item_cut();
    let base = match spec.report {
        0 if spec.sales == S_BOUGHT => "bought against sold".to_string(),
        0 => "sales by item".to_string(),
        1 => "discount watch".to_string(),
        R_PURCHASES => "what you bought".to_string(),
        4 if spec.stock == 2 => "stock valuation".to_string(),
        4 if spec.stock == 3 => format!("slow stock {} days", slow_days(spec.slow)),
        _ if spec.low_only => "stock running low".to_string(),
        _ => "stock".to_string(),
    };
    match spec.kept_title() {
        Some(kept) => slug(&format!("{} {kept}", inner_words(spec, &base))),
        None if spec.report == 0 => slug(&cut_title(spec)),
        None if spec.first_cut() => slug(&base),
        None => slug(&format!("{base} by {}", cut.name())),
    }
}

/// The name printed at the top of a report.
pub fn report_title(spec: &ReportSpec, view: &ReportView) -> String {
    match spec.report {
        1 if spec.is_tops() => match spec.kept_title() {
            Some(kept) => format!("{kept}: highest discounts"),
            None => "Highest discounts".into(),
        },
        R_PURCHASES if spec.purch == 0 => "Purchases by vendor".into(),
        R_PURCHASES if spec.purch == 2 => "Every vendor bill".into(),
        _ if spec.has_cut() => cut_title(spec),
        0 if spec.is_by_month() => "Sales by month".into(),
        0 if spec.is_by_year() => "Sales by year".into(),
        0 if spec.sales == S_CUSTOMERS => pick(&["New and returning customers", "Top customers", "Reminders sent"], spec.cust).into(),
        0 if spec.sales == S_RETURNS => pick(&RETURN_TITLES, spec.ret).into(),
        0 => pick(&["Sales by day", "Sales by item", "Returns and cancellations", "Bought against sold"], spec.sales).into(),
        1 if spec.outcomes => "How discounts turned out".into(),
        1 => pick(&["Discount Watch by reason", "Discount Watch by cashier"], spec.group).into(),
        2 => pick(&["GST on sales and purchases", "Purchases by vendor"], spec.gst).into(),
        3 => "HSN summary".into(),
        4 => "Stock corrections and own use".into(),
        5 => "Profit and loss".into(),
        6 => "Balance sheet".into(),
        7 if spec.acct == 3 => match view.ledger_options.get(view.ledger.max(0) as usize) {
            Some(account) => format!("Account ledger: {account}"),
            None => "Account ledger".into(),
        },
        7 => pick(&["Trial balance", "Customer dues by age", "Vendor dues by age"], spec.acct).into(),
        8 => pick(&["Day book", "Cash book", "Bank book", "Expenses by head", "Money in and out by payment mode", "Day closings"], spec.book).into(),
        _ => "Activity log".into(),
    }
}

/// A share in hundredths of a percent as a percent, below zero too: "28.1", "-4.25".
pub(crate) fn signed_pct(bps: i64) -> String {
    if bps < 0 { format!("-{}", pct(-bps)) } else { pct(bps) }
}

/// Words with their first letter small, for a title after a comma: "size M".
fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_lowercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// A group as a title names it: "Brand Biba", "Size M", "Priced under ₹500", "Sarees", or
/// "No brand" (PRD §19.5).
pub fn group_title(cut: &ItemCut, name: &str) -> String {
    if name.starts_with("No ") || name == retail_store::cuts::SERVICES_NAME {
        return name.into();
    }
    let mut lower = name.chars();
    match cut {
        ItemCut::Type => name.into(),
        ItemCut::PriceRange => format!("Priced {}{}", lower.next().map(|c| c.to_lowercase().to_string()).unwrap_or_default(), lower.as_str()),
        _ => {
            let what = cut.name();
            let mut what = what.chars();
            format!("{}{} {name}", what.next().map(|c| c.to_uppercase().to_string()).unwrap_or_default(), what.as_str())
        }
    }
}

/// The name of a report cut by a product detail: "Sales by brand", "Bought against sold by
/// size and colour", "Stock on hand by brand", or one group's items, "Brand Biba: sales by
/// item". Each report's first choice keeps its name ("Stock on hand", "Stock valuation").
fn cut_title(spec: &ReportSpec) -> String {
    let cut = spec.item_cut();
    let slow = format!("no sale in {} days", slow_days(spec.slow));
    let (name, of_group) = match spec.report {
        0 if spec.sales == S_BOUGHT => ("Bought against sold".to_string(), "bought against sold".to_string()),
        0 => (String::new(), "sales by item".to_string()),
        1 => ("Discount Watch".to_string(), "Discount Watch".to_string()),
        R_PURCHASES => ("What you bought".to_string(), "what you bought".to_string()),
        4 if spec.stock == 2 => ("Stock valuation".to_string(), "stock valuation".to_string()),
        4 if spec.stock == 3 => ("Slow stock".to_string(), format!("slow stock, {slow}")),
        _ if spec.low_only => ("Stock running low".to_string(), "stock running low".to_string()),
        _ => ("Stock on hand".to_string(), "stock on hand".to_string()),
    };
    if let Some(kept) = spec.kept_title() {
        return format!("{kept}: {}", inner_words(spec, &of_group));
    }
    let title = match spec.report {
        0 if spec.sales != S_BOUGHT => format!("Sales by {}", cut.name()),
        _ if spec.first_cut() => name,
        _ => format!("{name} by {}", cut.name()),
    };
    if spec.report == 4 && spec.stock == 3 { format!("{title}: {slow}") } else { title }
}

/// A report's words inside an opened group: "sales by item", or "sales by size" and
/// "stock on hand by colour" when the group shows its sizes or colours.
fn inner_words(spec: &ReportSpec, words: &str) -> String {
    match spec.item_cut() {
        ItemCut::Item => words.to_string(),
        cut => format!("{} by {}", words.strip_suffix(" by item").unwrap_or(words), cut.name()),
    }
}

/// Words for a file name: lower case, letters and digits joined by dashes ("brand-biba").
fn slug(s: &str) -> String {
    let words: Vec<String> = s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
    words.join("-")
}

/// The period line printed under the title: the period's name with its dates, or the day a
/// report "as of" a day is for.
fn report_period_text(spec: &ReportSpec) -> String {
    if !spec.has_period() {
        return format!("As of {}", display_date(spec.as_of));
    }
    let name = &spec.period_name;
    if spec.from == spec.to { format!("{name}, {}", display_date(spec.from)) } else { format!("{name}, {} to {}", display_date(spec.from), display_date(spec.to)) }
}

/// The report on screen as an A4 document (PRD §19.4 Print and Save PDF).
pub fn report_doc(ctx: &Shared) -> Result<retail_docs::ReportDoc, String> {
    let spec = screen_spec(ctx);
    screen_date_problem(ctx, &spec)?;
    if spec.report == 9 && !spec.budget {
        return Err("Only the owner and the accountant can print the activity log.".into());
    }
    Ok(doc_for(&ctx.store.borrow(), &spec))
}

/// A report as an A4 document, exactly as the screen shows it: its title, period, summary,
/// column headings, and rows, each row's details under its name. Shaded "group" rows print
/// as headings when they carry no amounts and as bold totals when they do. The stock
/// valuation has its own layout with a column per detail.
pub fn doc_for(store: &Store, spec: &ReportSpec) -> retail_docs::ReportDoc {
    doc_from(store, spec, &build_report(store, spec))
}

/// [`doc_for`] from a report already built.
pub fn doc_from(store: &Store, spec: &ReportSpec, view: &ReportView) -> retail_docs::ReportDoc {
    use retail_docs::{ReportColumn, ReportDoc, ReportRow};
    if spec.is_valuation() {
        return valuation_doc(store, spec);
    }
    // In the screen's order: a, b, d, c, e.
    let heads = [&view.h_a, &view.h_b, &view.h_d, &view.h_c, &view.h_e];
    let shown: Vec<usize> = (0..heads.len()).filter(|&i| !heads[i].is_empty()).collect();
    let mut columns = vec![ReportColumn { label: view.h_title.clone(), right: false, wide: true }];
    columns.extend(shown.iter().map(|&i| ReportColumn { label: heads[i].clone(), right: true, wide: false }));
    let rows = view
        .rows
        .iter()
        .map(|r| {
            let values = [r.a.to_string(), r.b.to_string(), r.d.to_string(), r.c.to_string(), r.e.to_string()];
            let mut cells = vec![r.title.to_string()];
            cells.extend(shown.iter().map(|&i| values[i].clone()));
            let style = match r.kind.as_str() {
                "group" if cells[1..].iter().all(|c| c.is_empty()) => "group",
                "group" => "total",
                _ => "",
            };
            ReportRow { cells, style: style.into(), sub: r.sub.to_string() }
        })
        .collect();
    let company = store.company().ok();
    ReportDoc {
        shop_name: company.as_ref().map(|c| c.name.clone()).unwrap_or_default(),
        shop_gstin: company.as_ref().map(|c| c.gstin.clone()).unwrap_or_default(),
        title: report_title(spec, view),
        period: report_period_text(spec),
        generated: format!("Made by Local Retail on {} at {}", display_date(today()), now_string().get(11..16).unwrap_or("")),
        // Paper cannot be clicked.
        summary: view.summary.split(" Click ").next().unwrap_or_default().to_string(),
        figures: view.kpis.iter().map(|k| retail_docs::ReportFigure { label: k.label.to_string(), value: k.value.to_string(), note: k.note.to_string() }).collect(),
        columns,
        rows,
        note: if spec.report == 1 && spec.budget { crate::budget::report_note(store, spec.to) } else { String::new() },
    }
}

/// A report as a spreadsheet: the screen's columns with the details in their own column,
/// and plain numbers so spreadsheets can add them up.
pub fn report_csv(view: &ReportView) -> String {
    if let Some(csv) = &view.csv {
        return csv.clone();
    }
    let num = |s: &str| s.replace(['₹', ','], "");
    // The screen's numbers in its order, leaving out the columns this report does not have.
    let heads = [&view.h_a, &view.h_b, &view.h_d, &view.h_c, &view.h_e];
    let shown: Vec<usize> = (0..heads.len()).filter(|&i| !heads[i].is_empty() || i < 2 || (i == 3 && view.h_d.is_empty())).collect();
    let mut head: Vec<&str> = vec![&view.h_title, "Details"];
    head.extend(shown.iter().map(|&i| heads[i].as_str()));
    let mut csv = csv_line(&head);
    for r in &view.rows {
        let values = [&r.a, &r.b, &r.d, &r.c, &r.e];
        let mut cells = vec![r.title.to_string(), r.sub.to_string()];
        cells.extend(shown.iter().map(|&i| num(values[i])));
        csv.push_str(&csv_line(&cells.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    csv
}

/// One spreadsheet line: the cells, quoted where they hold a comma, quote, or line break.
pub fn csv_line(cells: &[&str]) -> String {
    let esc = |s: &str| if s.contains([',', '"', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() };
    let mut line = cells.iter().map(|c| esc(c)).collect::<Vec<_>>().join(",");
    line.push('\n');
    line
}

/// For GST and HSN over a whole calendar month (Last month, usually): whether the GST return
/// files for the month hold the same amounts as the report.
fn gst_files_note(store: &Store, from: time::Date, to: time::Date) -> String {
    if !whole_month(from, to) {
        return String::new();
    }
    match store.gst_return(from, to) {
        Ok(g) if !g.gst_registered => String::new(),
        Ok(g) if g.matches_reports => format!(" The GST return files for {} hold these same amounts.", g.month_label()),
        Ok(g) => format!(" The GST return files for {} do not add up to this. Do not send them; tell whoever looks after the app.", g.month_label()),
        Err(_) => String::new(),
    }
}

/// Plain words for the kind of document behind a journal.
fn doc(t: &str) -> &'static str {
    match t {
        "sale" => "Bill",
        "sale_cancel" => "Bill cancelled",
        "sales_return" => "Customer return",
        "exchange_refund" => "Exchange refund",
        "due_receipt" => "Dues collected",
        "purchase_bill" => "Vendor bill",
        "purchase_return" => "Return to vendor",
        "vendor_payment" => "Vendor paid",
        "worker_payment" => "Tailor or cutter paid",
        "expense" => "Expense",
        "own_use" => "Own use or gift",
        "stock_adjustment" => "Stock corrected",
        "opening_stock" => "Opening stock",
        "opening_balance" => "Old dues from before the app",
        "opening_voucher" => "Opening balances",
        "held_stock" => "Checked return",
        "upi_wait" => "UPI waiting settled",
        "upi_move" => "Old UPI money moved to the bank",
        "upi_settlement" => "UPI app settlement",
        "day_closing" => "Day closed",
        t if t.starts_with("tailoring") => "Stitching order",
        _ => "Entry",
    }
}

/// Sales → Customers (Customers PRD §10): new and returning customers by month, top
/// customers, or reminders sent with the dues paid after them.
fn customer_report(store: &Store, spec: &ReportSpec) -> ReportView {
    let mut v = ReportView::default();
    let (from, to, label) = (spec.from, spec.to, spec.label.as_str());
    let pct = |bps: Option<i64>| bps.map(|b| format!("{}%", retail_domain::gst::pct(b))).unwrap_or_else(|| "–".into());
    match spec.cust {
        1 => {
            let top = store.top_customers(from, to, 50).unwrap_or_default();
            let spent: Paise = top.iter().map(|t| t.spent).sum();
            // Over more than one financial year, what each spent in each year (PRD §19.5).
            let parts = year_parts(from, to, fy_start(store));
            let parts = if parts.len() > 1 { parts } else { vec![] };
            let by_year: Vec<std::collections::HashMap<i64, Paise>> = parts.iter().map(|p| store.spent_by_customer(p.from, p.to).unwrap_or_default().into_iter().collect()).collect();
            let years = if parts.is_empty() { "" } else { " Under each name, what they spent in each financial year." };
            v.set_summary(format!("Top customers {label}, who spent most first: {} spent {} in all, after returns.{years} Walk-in bills have no name and are not here.", fmt::plural(top.len() as i64, "customer", "customers"), spent.format_inr()).into());
            v.set_h_title("Customer".into());
            v.set_h_a("Bills".into());
            v.set_h_b("Visits".into());
            v.set_h_c("Spent".into());
            v.set_rows(
                top.into_iter()
                    .map(|t| {
                        let each: Vec<Paise> = by_year.iter().map(|m| m.get(&t.id).copied().unwrap_or_default()).collect();
                        let sub = [t.phone, years_text(&parts, &each)].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                        row(t.id, t.name, sub, t.bills.to_string(), t.visits.to_string(), t.spent.format_inr(), "", "")
                    })
                    .collect(),
            );
        }
        2 => {
            let stats = store.reminders_sent(from, to).unwrap_or_default();
            let sent: i64 = stats.iter().map(|s| s.sent).sum();
            let called: i64 = stats.iter().map(|s| s.called).sum();
            let collected: Paise = stats.iter().map(|s| s.collected).sum();
            v.set_summary(
                format!(
                    "Reminders {label}: {} on WhatsApp and {}. {} of dues was paid within 7 days of a dues reminder.",
                    fmt::plural(sent, "sent", "sent"),
                    fmt::plural(called, "call", "calls"),
                    collected.format_inr()
                )
                .into(),
            );
            v.set_h_title("Reminder".into());
            v.set_h_a("Sent".into());
            v.set_h_b("Called".into());
            v.set_h_c("Dues paid in 7 days".into());
            v.set_rows(
                stats
                    .into_iter()
                    .map(|s| {
                        let mut sub = vec![fmt::plural(s.customers, "customer", "customers")];
                        if s.skipped > 0 {
                            sub.push(format!("{} skipped", s.skipped));
                        }
                        let collected = if s.kind == "dues" { s.collected.format_inr() } else { String::new() };
                        row(0, retail_store::reminders::kind_title(&s.kind), sub.join(" · "), s.sent.to_string(), s.called.to_string(), collected, "", "")
                    })
                    .collect(),
            );
        }
        _ => {
            let months = store.customers_by_month(from, to).unwrap_or_default();
            let new: i64 = months.iter().map(|m| m.new).sum();
            let back: i64 = months.iter().map(|m| m.returning).sum();
            let all: Paise = months.iter().map(|m| m.sales()).sum();
            let returning: Paise = months.iter().map(|m| m.returning_sales).sum();
            let share = (all.0 > 0).then(|| retail_domain::money::div_round(returning.0 as i128 * 10_000, all.0 as i128));
            v.set_summary(
                format!(
                    "Customers {label}: {} and {} (a customer who came in two months counts in each); returning customers brought {} of all sales. Walk-in bills have no name and count as neither.",
                    fmt::plural(new, "new customer", "new customers"),
                    fmt::plural(back, "returning customer", "returning customers"),
                    pct(share)
                )
                .into(),
            );
            v.set_h_title("Month".into());
            v.set_h_a("New".into());
            v.set_h_b("Returning".into());
            v.set_h_c("From returning".into());
            v.set_rows(
                months
                    .into_iter()
                    .map(|m| {
                        let title = time::Date::from_calendar_date(m.month[..4].parse().unwrap_or(2000), Month::try_from(m.month[5..7].parse::<u8>().unwrap_or(1)).unwrap_or(Month::January), 1)
                            .map(|d| format!("{} {}", d.month(), d.year()))
                            .unwrap_or_else(|_| m.month.clone());
                        let sub = format!(
                            "Sales {}: new {}, returning {}, walk-ins {}",
                            m.sales().format_inr(),
                            m.new_sales.format_inr(),
                            m.returning_sales.format_inr(),
                            m.walkin_sales.format_inr()
                        );
                        row(0, title, sub, m.new.to_string(), m.returning.to_string(), pct(m.returning_share_bps()), "", "")
                    })
                    .collect(),
            );
        }
    }
    v
}

/// "3 of 40 pieces (7.5%)" style percentage of basis points.
fn pct_text(bps: i64) -> String {
    let whole = bps / 100;
    let frac = (bps % 100).abs();
    if frac == 0 { format!("{whole}%") } else { format!("{whole}.{:02}%", frac).trim_end_matches('0').to_string() }
}

/// Sales → Returns → Show (Returns PRD §16): why things come back, the items that come
/// back most, vendor claims, held items, refunds and credits, and what was done outside
/// the usual rules.
fn returns_insight(store: &Store, spec: &ReportSpec) -> ReportView {
    let mut v = ReportView::default();
    let (from, to, label) = (spec.from, spec.to, spec.label.as_str());
    match spec.ret {
        1 => {
            let r = store.return_reasons(from, to).unwrap_or_default();
            let rate = if r.sold.milli() > 0 { format!(", {} of the {} sold", pct_text(retail_domain::money::div_round(r.pieces.milli() as i128 * 10_000, r.sold.milli() as i128)), r.sold) } else { String::new() };
            v.set_summary(if r.returns == 0 {
                format!("Returns {label}: nothing came back.")
            } else {
                format!("Returns {label}: {} on {}, worth {}{rate}. By the customer's reason, the item's condition, and who is responsible.", fmt::plural(r.pieces.milli() / 1000, "piece", "pieces"), fmt::plural(r.returns, "credit note", "credit notes"), r.value.format_inr())
            });
            v.set_h_title("Reason".into());
            v.set_h_a("Pieces".into());
            v.set_h_b("Returns".into());
            v.set_h_c("Value".into());
            let mut rows = Vec::new();
            for (head, lines) in [("Why they came back", &r.by_reason), ("Condition when checked", &r.by_condition), ("Who is responsible", &r.by_responsibility)] {
                if lines.is_empty() {
                    continue;
                }
                rows.push(row(0, head, "", "", "", "", "", "total"));
                for l in lines {
                    let share = if r.value.0 > 0 { format!("{} of the value", pct_text(retail_domain::money::div_round(l.value.0 as i128 * 10_000, r.value.0 as i128))) } else { String::new() };
                    rows.push(row(0, l.name.clone(), share, l.pieces.to_string(), l.returns.to_string(), l.value.format_inr(), "", ""));
                }
            }
            v.set_rows(rows);
        }
        2 => {
            let items = store.returns_by_item(from, to).unwrap_or_default();
            let back: Qty = items.iter().map(|i| i.returned).fold(Qty::ZERO, |a, b| a + b);
            v.set_summary(if items.is_empty() {
                format!("Returns by item {label}: nothing came back.")
            } else {
                format!(
                    "Returns by item {label}: {} of {}, most first. Fewer than 5 sold is too few to judge an item by its return rate.",
                    if back.is_whole() { fmt::plural(back.milli() / 1000, "piece", "pieces") } else { format!("{back} m") },
                    fmt::plural(items.len() as i64, "item", "items")
                )
            });
            v.set_h_title("Item".into());
            v.set_h_a("Sold".into());
            v.set_h_b("Came back".into());
            v.set_h_c("Return rate".into());
            v.set_rows(
                items
                    .iter()
                    .map(|i| {
                        let few = i.sold < Qty::units(5);
                        let mut reasons = i.reasons.iter().map(|(r, q)| format!("{r} {q}")).collect::<Vec<_>>().join(" · ");
                        if few {
                            reasons.push_str(" · Too few sold to judge");
                        }
                        let rate = i.rate_bps().map(pct_text).unwrap_or_else(|| "Not sold in this period".into());
                        row(0, fmt::item_name(&i.name, &i.brand), reasons, i.sold.to_string(), i.returned.to_string(), rate, if few { "Too few to judge" } else { "" }, if few { "info" } else { "" })
                    })
                    .collect(),
            );
        }
        3 => {
            let claims: Vec<_> = store
                .vendor_claims(false)
                .unwrap_or_default()
                .into_iter()
                .filter(|c| c.status == "open" || (c.opened_at.get(..10).unwrap_or("") >= fmt_date(from).as_str() && c.opened_at.get(..10).unwrap_or("") <= fmt_date(to).as_str()))
                .collect();
            let open: Vec<_> = claims.iter().filter(|c| c.status == "open").collect();
            let open_value: Paise = open.iter().map(|c| c.value).sum();
            let count = |st: &str| claims.iter().filter(|c| c.status == st).count() as i64;
            v.set_summary(format!(
                "Vendor claims {label}, and any still waiting: {} waiting ({} at cost), {} taken back on a debit note, {} replaced, {} refused.",
                open.len(),
                open_value.format_inr(),
                count("debit_note"),
                count("replaced"),
                count("rejected")
            ));
            v.set_h_title("Claim".into());
            v.set_h_a("Opened".into());
            v.set_h_b("Vendor's answer".into());
            v.set_h_c("Value at cost".into());
            v.set_rows(
                claims
                    .iter()
                    .map(|c| {
                        let bill = if c.bill.is_empty() { "bill not known".to_string() } else { format!("bill {}", c.bill) };
                        let answer = match c.status.as_str() {
                            "open" => format!("Waiting {}", if c.days == 0 { "since today".to_string() } else { fmt::plural(c.days, "day", "days") }),
                            "debit_note" => format!("Took back, {}", c.debit_note),
                            "replaced" => "Sent a new piece".into(),
                            _ => "Refused".into(),
                        };
                        let (tag, kind) = match c.status.as_str() {
                            "open" if c.days > 30 => ("Waiting long", "warning"),
                            "open" => ("Waiting", "info"),
                            "rejected" => ("Refused", "danger"),
                            _ => ("Settled", "success"),
                        };
                        row(0, format!("{} · {}", c.item, c.vendor), format!("{} · {} · {} · {}", c.number, c.qty, bill, c.problem), fmt::date_text(c.opened_at.get(..10).unwrap_or("")), answer, c.value.format_inr(), tag, kind)
                    })
                    .collect(),
            );
        }
        RET_HELD => {
            let held = store.held_items().unwrap_or_default();
            let value: Paise = held.iter().map(|h| h.value).sum();
            let t = today();
            v.set_summary(if held.is_empty() {
                "Nothing is held: every returned piece has been decided.".into()
            } else {
                format!("{} held out of sale as of today, worth {} at cost, oldest first. Decide each on Returns → Held items.", fmt::plural(held.len() as i64, "returned item is", "returned items are"), value.format_inr())
            });
            v.set_h_title("Item".into());
            v.set_h_a("Pieces".into());
            v.set_h_b("Held for".into());
            v.set_h_c("Value at cost".into());
            let mut rows: Vec<(i64, ListRow)> = held
                .into_iter()
                .map(|h| {
                    let days = retail_store::clock::parse_date(h.at.get(..10).unwrap_or("")).map(|d| (t - d).whole_days()).unwrap_or(0);
                    let sub = [h.state.label(), h.return_number.as_str(), h.reason.as_str(), h.condition.as_str(), h.note.as_str()].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
                    let kind = if days > 30 { "warning" } else { "info" };
                    (days, row(0, h.name, sub, h.qty.to_string(), if days == 0 { "Since today".to_string() } else { fmt::plural(days, "day", "days") }, h.value.format_inr(), h.state.label(), kind))
                })
                .collect();
            rows.sort_by(|a, b| b.0.cmp(&a.0));
            v.set_rows(rows.into_iter().map(|(_, r)| r).collect());
        }
        5 => {
            let lines = store.return_settlements(from, to).unwrap_or_default();
            let total: Paise = lines.iter().map(|l| l.amount).sum();
            v.set_summary(if lines.is_empty() { format!("Refunds and credits {label}: nothing came back.") } else { format!("Refunds and credits {label}, biggest first: {} in all.", total.format_inr()) });
            v.set_h_title("Settled by".into());
            v.set_h_b("Returns".into());
            v.set_h_c("Amount".into());
            v.set_rows(
                lines
                    .iter()
                    .map(|l| {
                        let (name, sub) = match l.how.as_str() {
                            "refund cash" => ("Refund in cash", "Money given back from the drawer."),
                            "refund upi" => ("Refund by UPI", "Sent back from the shop's UPI."),
                            "refund card" => ("Refund to the card", "Reversed on the card machine."),
                            "refund bank" => ("Refund by bank transfer", "Sent from the shop's bank account."),
                            "reduce_dues" => ("Taken off dues", "No money moved; the customer owes less."),
                            "exchange_credit" => ("Exchange credit", "Used on a new bill."),
                            "no_bill" => ("Credit without a bill", "Exchanges without a bill, for goods only; no GST taken back."),
                            other => (other, ""),
                        };
                        row(0, name, sub, "", l.returns.to_string(), l.amount.format_inr(), "", "")
                    })
                    .collect(),
            );
        }
        _ => {
            let ex = store.return_exceptions(from, to).unwrap_or_default();
            let count = |k: &str| ex.iter().filter(|e| e.kind == k).count() as i64;
            v.set_summary(if ex.is_empty() {
                format!("Outside the usual rules {label}: nothing.")
            } else {
                format!(
                    "Outside the usual rules {label}: {} after the return window, {} without a bill, {} written off, {} back on sale as seconds, newest first, with who approved each.",
                    fmt::plural(count("claim"), "claim", "claims"),
                    fmt::plural(count("no_bill"), "return", "returns"),
                    fmt::plural(count("written_off"), "held piece", "held pieces"),
                    count("seconds")
                )
            });
            v.set_h_title("What was done".into());
            v.set_h_a("Date".into());
            v.set_h_b("Approved by".into());
            v.set_h_c("Amount".into());
            v.set_rows(
                ex.into_iter()
                    .map(|e| {
                        let (what, tag, kind) = match e.kind.as_str() {
                            "claim" => ("Claim after the return window", "Claim", "warning"),
                            "no_bill" => ("Returned without a bill", "No bill", "warning"),
                            "written_off" => ("Held piece written off", "Loss", "danger"),
                            _ => ("Back on sale as seconds", "Written down", "info"),
                        };
                        let sub = [e.number, e.what, e.detail].into_iter().filter(|x| !x.trim().is_empty()).collect::<Vec<_>>().join(" · ");
                        row(0, what, sub, fmt::date_text(&e.date), e.by, e.amount.format_inr(), tag, kind)
                    })
                    .collect(),
            );
        }
    }
    v
}

/// Builds a report's summary, headings, and rows from the books, for the screen or for a
/// year-end pack. Never touches the screen.
pub fn build_report(store: &Store, spec: &ReportSpec) -> ReportView {
    // A saved or programmatic report must never promote a read-only session.
    let restricted;
    let spec = if spec.owner && (store.is_read_only() || store.is_counter_only()) {
        restricted = ReportSpec { owner: false, ..spec.clone() };
        &restricted
    } else {
        spec
    };
    let mut v = ReportView::default();
    let (from, to, label) = (spec.from, spec.to, spec.label.as_str());
    // How "as of" reports name their day: today, or the end of a past day such as a year end.
    let at = if spec.as_of == today() { "as of today".to_string() } else { format!("at the end of {}", display_date(spec.as_of)) };
    match spec.report {
        0 if spec.sales == S_CUSTOMERS && !spec.owner => {
            v.set_summary("Only the owner can see customer reports.".into());
            v.set_rows(vec![]);
        }
        0 if spec.sales == S_CUSTOMERS => v = customer_report(store, spec),
        0 if spec.sales == S_RETURNS && spec.ret > 0 => v = returns_insight(store, spec),
        0 if spec.sales == S_RETURNS => {
            let ev = store.returns_and_cancellations(from, to).unwrap_or_default();
            let sum = |k: &str| -> Paise { ev.iter().filter(|e| e.kind == k).map(|e| e.amount).sum() };
            let count = |k: &str| ev.iter().filter(|e| e.kind == k).count() as i64;
            v.set_summary(
                format!(
                    "Returns and cancellations {label}: {} from customers ({}), {} ({}), {} sent back to vendors ({}). These are separate from discounts.",
                    fmt::plural(count("return") + count("exchange"), "return", "returns"),
                    (sum("return") + sum("exchange")).format_inr(),
                    fmt::plural(count("cancel"), "bill cancelled", "bills cancelled"),
                    sum("cancel").format_inr(),
                    fmt::plural(count("vendor_return"), "lot", "lots"),
                    sum("vendor_return").format_inr()
                )
                .into(),
            );
            v.set_h_title("What happened".into());
            v.set_h_a("Date".into());
            v.set_h_b("By".into());
            v.set_h_c("Amount".into());
            v.set_rows(
                ev.into_iter()
                    .map(|e| {
                        let what = match e.kind.as_str() {
                            "return" => "Customer return",
                            "exchange" => "Exchange",
                            "cancel" => "Bill cancelled",
                            _ => "Sent back to vendor",
                        };
                        let settled = match e.settlement.as_str() {
                            "refund" => "money given back".to_string(),
                            "reduce_dues" => "taken off dues".to_string(),
                            "exchange_credit" => "credit for other items".to_string(),
                            "reduce_payable" => "taken off what we owe".to_string(),
                            "" => String::new(),
                            m => format!("refund by {m}"),
                        };
                        let against = if e.against.is_empty() { String::new() } else { format!("against {}", e.against) };
                        let sub = [e.number, against, e.party, e.reason, settled].into_iter().filter(|x| !x.trim().is_empty()).collect::<Vec<_>>().join(" · ");
                        let (tag, kind) = match e.kind.as_str() {
                            "cancel" => ("Cancelled", "warning"),
                            "vendor_return" => ("To vendor", "info"),
                            _ => ("", ""),
                        };
                        row(0, what, sub, fmt::date_text(&e.date), e.user, e.amount.format_inr(), tag, kind)
                    })
                    .collect()
            );
        }
        0 if spec.sales == S_BOUGHT => v = bought_against_sold(store, spec),
        0 if spec.is_by_month() => v = sales_by_month(store, spec),
        0 if spec.is_by_year() => v = sales_by_year(store, spec),
        0 if spec.sales == S_ITEMS => v = sales_by_item(store, spec),
        0 => {
            let days = if spec.old { store.sales_by_day_with_old(from, to) } else { store.sales_by_day(from, to) }.unwrap_or_default();
            let total: Paise = days.iter().map(|d| d.total).sum();
            let taxable: Paise = days.iter().map(|d| d.taxable - d.old_taxable).sum();
            let cost: Paise = days.iter().map(|d| d.cost).sum();
            let disc: Paise = days.iter().map(|d| d.discount).sum();
            let bills: i64 = days.iter().map(|d| d.bills).sum();
            let old: i64 = days.iter().map(|d| d.old_bills).sum();
            // The old program kept no cost: profit is this app's bills' only.
            let profit = if old == 0 {
                format!(" Gross profit before expenses about {} (sales before GST {} minus cost of goods {}).", (taxable - cost).format_inr(), taxable.format_inr(), cost.format_inr())
            } else if old == bills {
                " All of them are from the old program's records, which kept no cost, so no profit is shown.".to_string()
            } else {
                format!(
                    " Gross profit before expenses about {} on this app's bills (sales before GST {} minus cost of goods {}); {} from the old program's records, which kept no cost.",
                    (taxable - cost).format_inr(),
                    taxable.format_inr(),
                    cost.format_inr(),
                    fmt::plural(old, "bill is", "bills are")
                )
            };
            // What came back is already off every day's figures; say so (the user, 2026-11-27).
            let back = store.returns_between(Some(from), Some(to)).unwrap_or_default();
            let after = if back.0 > 0 { format!(", after {} that came back on returns and exchanges (a bill returned in full is not counted)", back.format_inr()) } else { String::new() };
            v.set_summary(format!("Sales {label}: {} from {}{after}. Discount given {}.{profit}", total.format_inr(), fmt::plural(bills, "bill", "bills"), disc.format_inr()).into());
            let before = before_span(spec.period, from, to).map(|(f, t, words)| {
                let days = if spec.old { store.sales_by_day_with_old(f, t) } else { store.sales_by_day(f, t) }.unwrap_or_default();
                format!("{words} {}", headline(days.iter().map(|d| d.total).sum()))
            });
            v.kpis = sales_kpis(spec.owner, total, bills, taxable - cost, taxable, old, disc, back, before);
            v.set_h_title("Day".into());
            v.set_h_a("Bills".into());
            v.set_h_b("Discount".into());
            v.set_h_c("Sales".into());
            v.looks = days.iter().filter_map(crate::explain::day_sale).collect();
            v.set_rows(
                days.into_iter()
                    .map(|d| {
                        let sub = if d.old_bills == d.bills {
                            format!("Old program · tax inside {}", d.tax.format_inr())
                        } else if d.old_bills > 0 {
                            format!("GST {} · profit {} on this app's bills · {} from the old program", d.tax.format_inr(), d.profit().format_inr(), d.old_bills)
                        } else {
                            format!("GST {} · profit {}", d.tax.format_inr(), d.profit().format_inr())
                        };
                        // A bill returned in full that day is taken off its bills, as its money is.
                        let sub = if d.bills_back > 0 { format!("{} · {} returned in full", sub, fmt::plural(d.bills_back, "bill", "bills")) } else { sub };
                        let bills = if d.bills < 0 { format!("−{}", -d.bills) } else { d.bills.to_string() };
                        row(0, fmt::date_text(&d.date), sub, bills, d.discount.format_inr(), d.total.format_inr(), "", "")
                    })
                    .collect(),
            );
        }
        1 if spec.outcomes => v = discount_outcomes(store, spec),
        1 if spec.is_tops() => v = discount_tops(store, spec),
        1 if spec.has_cut() => v = discount_by_cut(store, spec),
        1 => {
            let group = DiscountGroup::at(spec.group, &spec.kinds);
            let all = store.discount_totals(from, to).unwrap_or_default();
            let rows = store.discount_watch(from, to, group.clone(), None).unwrap_or_default();
            v.set_summary(discount_summary(spec.owner, &format!("Discount Watch {label}"), &all, ""));
            v.set_h_title(if group == DiscountGroup::Cashier { "Cashier" } else { "Reason" }.into());
            v.set_h_a("At listed price".into());
            v.set_h_b("Discount".into());
            v.set_h_d("% off".into());
            v.set_h_c("Profit after discount".into());
            v.looks = rows.iter().flat_map(crate::explain::discount_row).collect();
            v.set_rows(
                rows.into_iter()
                    .map(|r| {
                        let rate = r.rate_bps();
                        let (tag, kind) = if rate >= 1000 { ("10%+", "warning") } else { ("", "") };
                        let sub = format!("{} · sold for {} before GST", fmt::plural(r.bills, "bill", "bills"), r.taxable.format_inr());
                        ListRow { d: format!("{}%", pct(rate)).into(), ..row(0, r.label.clone(), sub, r.gross.format_inr(), r.discount.format_inr(), r.profit().format_inr(), tag, kind) }
                    })
                    .collect()
            );
        }
        2 if spec.gst == 1 => v = purchases_by_vendor(store, spec),
        R_PURCHASES => v = purchases_report(store, spec),
        2 => {
            let rows = store.gst_summary(from, to).unwrap_or_default();
            let out: Paise = rows.iter().map(|r| r.cgst + r.sgst + r.igst).sum();
            let (_, input) = store.purchase_gst(from, to).unwrap_or_default();
            let files = gst_files_note(store, from, to);
            v.set_summary(
                format!(
                    "GST {label}: collected on sales {}, paid on vendor bills {} (input credit). Roughly {} to pay before adjustments. Your accountant files the returns; give them the GST return files for the month.{files}",
                    out.format_inr(),
                    input.format_inr(),
                    (out - input).max(Paise::ZERO).format_inr()
                )
                .into(),
            );
            v.set_h_title("GST rate".into());
            v.set_h_a("Value before GST".into());
            v.set_h_b("CGST + SGST".into());
            v.set_h_c("IGST".into());
            v.set_rows(rows.into_iter().map(|r| row(0, format!("{}%", pct(r.rate_bps)), "", r.taxable.format_inr(), (r.cgst + r.sgst).format_inr(), r.igst.format_inr(), "", "")).collect());
        }
        3 => {
            let rows = store.hsn_summary(from, to).unwrap_or_default();
            let b2b = store.b2b_bills(from, to).unwrap_or_default();
            let docs = store.documents_issued(from, to).unwrap_or_default();
            let taxable: Paise = rows.iter().map(|r| r.taxable).sum();
            let files = gst_files_note(store, from, to);
            v.set_summary(
                format!(
                    "HSN-wise sales {label}, after returns: value before GST {}. {} to GST-registered customers (B2B). For the GST return, give your accountant the GST return files for the month.{files}",
                    taxable.format_inr(),
                    fmt::plural(b2b.len() as i64, "bill", "bills")
                )
                .into(),
            );
            v.set_h_title("HSN / SAC".into());
            v.set_h_a("Quantity".into());
            v.set_h_b("Value before GST".into());
            v.set_h_c("Tax".into());
            let mut out: Vec<ListRow> = rows
                .into_iter()
                .map(|r| {
                    let detail = if r.igst.is_zero() { format!("GST {}% · CGST {} · SGST {}", pct(r.rate_bps), r.cgst.format_inr(), r.sgst.format_inr()) } else { format!("GST {}% · IGST {}", pct(r.rate_bps), r.igst.format_inr()) };
                    row(0, r.hsn, detail, r.qty.to_string(), r.taxable.format_inr(), (r.cgst + r.sgst + r.igst).format_inr(), "", "")
                })
                .collect();
            out.extend(b2b.into_iter().map(|(no, date, gstin, name, taxable, tax, total)| {
                row(0, format!("B2B {no}"), format!("{} · {name} · GSTIN {gstin} · total {}", fmt::date_text(&date), total.format_inr()), "", taxable.format_inr(), tax.format_inr(), "", "")
            }));
            // Documents issued (GSTR-1 table 13): number range, count, and cancelled bills.
            out.extend(docs.into_iter().map(|d| {
                let cancelled = if d.cancelled > 0 { format!(" · {} cancelled", d.cancelled) } else { String::new() };
                row(0, format!("{} issued", d.kind), format!("{} to {}{cancelled}", d.first, d.last), d.issued.to_string(), String::new(), String::new(), "", "")
            }));
            v.set_rows(out);
        }
        4 if spec.stock == 3 => v = slow_stock(store, spec),
        4 if spec.stock == 2 => v = value_on_a_date(store, spec),
        4 if spec.stock == 1 => {
            let docs = store.stock_write_offs(from, to).unwrap_or_default();
            let (fixes, own): (Vec<_>, Vec<_>) = docs.iter().partition(|d| d.is_correction());
            let down = |v: &[&retail_store::reports::StockWriteOff]| -> Paise { v.iter().map(|d| d.value_down).sum() };
            let found: Paise = fixes.iter().map(|d| d.value_up).sum();
            let itc: Paise = docs.iter().map(|d| d.itc_to_reverse).sum();
            let found_text = if found.is_zero() { String::new() } else { format!(", {} found on shelf counts", found.format_inr()) };
            let itc_text = if itc.is_zero() { String::new() } else { format!(" Purchase GST to reverse on these: {}.", itc.format_inr()) };
            v.set_summary(
                format!(
                    "Stock taken out {label}: {} ({} at cost{found_text}), {} for own use, gifts, and samples ({} at cost).{itc_text}",
                    fmt::plural(fixes.len() as i64, "correction", "corrections"),
                    down(&fixes).format_inr(),
                    fmt::plural(own.len() as i64, "document", "documents"),
                    down(&own).format_inr()
                )
                .into(),
            );
            v.set_h_title("What happened".into());
            v.set_h_a("Date".into());
            v.set_h_b("By".into());
            v.set_h_c("Value at cost".into());
            v.set_rows(
                docs.into_iter()
                    .map(|d| {
                        let what = match d.kind.as_str() {
                            "count" => "Shelf count",
                            "lost" => "Lost or stolen",
                            "damaged" => "Damaged, thrown away",
                            "own_use" => "Own use (family)",
                            "gift" => "Gift",
                            _ => "Sample",
                        };
                        let items = d.items.iter().map(|(n, q)| if q.0 > 0 { format!("{n}: {q} found") } else { format!("{n}: {} out", Qty(-q.0)) }).collect::<Vec<_>>().join(", ");
                        let sub = [d.number.clone(), items, d.note.clone()].into_iter().filter(|x| !x.trim().is_empty()).collect::<Vec<_>>().join(" · ");
                        let value = if d.value_up.is_zero() {
                            d.value_down.format_inr()
                        } else if d.value_down.is_zero() {
                            format!("+{}", d.value_up.format_inr())
                        } else {
                            format!("{} out, {} found", d.value_down.format_inr(), d.value_up.format_inr())
                        };
                        let (tag, kind) = if d.is_correction() { ("Correction", "warning") } else { ("Own use", "info") };
                        row(0, what, sub, fmt::date_text(&d.date), d.user, value, tag, kind)
                    })
                    .collect()
            );
        }
        4 => v = stock_on_hand(store, spec),
        5 => {
            let pl = store.profit_and_loss(from, to).unwrap_or_default();
            let word = if pl.profit.0 < 0 { "Loss" } else { "Profit" };
            v.set_summary(
                format!(
                    "Profit and loss {label}: income {} less expenses {} (cost of goods sold, stitching, stock loss and running costs). {word} {}. Amounts are before GST; GST collected and paid is not income or expense.",
                    pl.total_income.format_inr(),
                    pl.total_expenses.format_inr(),
                    pl.profit.abs().format_inr()
                )
                .into(),
            );
            v.set_h_title("Account".into());
            v.set_h_a("".into());
            v.set_h_b("".into());
            v.set_h_c("Amount".into());
            let mut out: Vec<ListRow> = pl.income.iter().map(|l| row(0, l.name.clone(), format!("Income · account {}", l.code), "", "", l.amount.format_inr(), "", "")).collect();
            out.push(row(0, "Total income", "", "", "", pl.total_income.format_inr(), "Total", "group"));
            out.extend(pl.expenses.iter().map(|l| row(0, l.name.clone(), format!("Expense · account {}", l.code), "", "", l.amount.format_inr(), "", "")));
            out.push(row(0, "Total expenses", "", "", "", pl.total_expenses.format_inr(), "Total", "group"));
            out.push(row(0, format!("Net {}", word.to_lowercase()), format!("Income minus expenses, {label}"), "", "", pl.profit.format_inr(), word, "group"));
            v.set_rows(out);
        }
        6 => {
            // As of a day, not a period: the Period menu is hidden for the balance sheet.
            let bs = store.balance_sheet(spec.as_of).unwrap_or_default();
            v.set_summary(if bs.balances() {
                format!(
                    "Balance sheet {at}: the shop owns {}, owes {}, and the owner's share is {} (capital, own use, and profit not yet closed into capital). Both sides match.",
                    bs.total_assets.format_inr(),
                    bs.total_liabilities.format_inr(),
                    bs.total_equity.format_inr()
                )
                .into()
            } else {
                "The two sides do not match. Do not file anything; contact support.".into()
            });
            v.set_h_title("Account".into());
            v.set_h_a("".into());
            v.set_h_b("".into());
            v.set_h_c("Amount".into());
            let mut out: Vec<ListRow> = bs.assets.iter().map(|l| row(0, l.name.clone(), format!("What the shop owns · account {}", l.code), "", "", l.amount.format_inr(), "", "")).collect();
            out.push(row(0, "Total the shop owns", "Assets", "", "", bs.total_assets.format_inr(), "Total", "group"));
            out.extend(bs.liabilities.iter().map(|l| row(0, l.name.clone(), format!("What the shop owes · account {}", l.code), "", "", l.amount.format_inr(), "", "")));
            out.push(row(0, "Total the shop owes", "Liabilities", "", "", bs.total_liabilities.format_inr(), "Total", "group"));
            out.extend(bs.equity.iter().map(|l| row(0, l.name.clone(), format!("Owner's share · account {}", l.code), "", "", l.amount.format_inr(), "", "")));
            if !bs.profit_to_date.is_zero() {
                out.push(row(0, if bs.profit_to_date.0 < 0 { "Loss to date" } else { "Profit to date" }, "Owner's share · not yet closed into capital", "", "", bs.profit_to_date.format_inr(), "", ""));
            }
            out.push(row(0, "Total owner's share", "Equity", "", "", bs.total_equity.format_inr(), "Total", "group"));
            out.push(row(0, "Owes plus owner's share", "Equals what the shop owns", "", "", (bs.total_liabilities + bs.total_equity).format_inr(), if bs.balances() { "Matches" } else { "Check" }, "group"));
            v.set_rows(out);
        }
        8 => {
            if spec.book == 3 && !spec.within.is_empty() {
                // One head's expenses (PRD §15), each opening to its receipts.
                let list = store.expenses(from, to, Some(&spec.within)).unwrap_or_default();
                let total: Paise = list.iter().map(|e| e.amount).sum();
                let kept = list.iter().filter(|e| e.files > 0).count() as i64;
                v.set_summary(format!("{} {label}: {}, {} in all, newest first; {} a receipt. Click one to see its receipt.", spec.within, fmt::plural(list.len() as i64, "expense", "expenses"), total.format_inr(), if kept == 1 { "1 keeps".to_string() } else { format!("{kept} keep") }).into());
                v.set_h_title("Note".into());
                v.set_h_a("Date".into());
                v.set_h_b("Paid by".into());
                v.set_h_c("Amount".into());
                v.set_rows(
                    list.into_iter()
                        .map(|e| {
                            let mode = PaymentMode::parse(&e.mode).map(|m| m.label()).unwrap_or("");
                            let kept = match e.files {
                                0 => String::new(),
                                1 => "Receipt kept".to_string(),
                                n => format!("{n} receipts kept"),
                            };
                            row(e.id, if e.note.is_empty() { e.head.clone() } else { e.note.clone() }, kept, fmt::date_text(&e.date), mode, e.amount.format_inr(), "", "")
                        })
                        .collect(),
                );
            } else if spec.book == 3 {
                let ex = store.expenses_by_head(from, to).unwrap_or_default();
                let total: Paise = ex.iter().map(|e| e.2).sum();
                v.set_summary(format!("Expenses {label}: {} in all, by head, biggest first. Stock bought, vendor payments, and tailor payments are not expenses here.", total.format_inr()).into());
                v.set_h_title("Spent on".into());
                v.set_h_a("Entries".into());
                v.set_h_b("Share".into());
                v.set_h_c("Amount".into());
                let rows: Vec<ListRow> = ex
                    .into_iter()
                        .enumerate()
                        .map(|(i, (name, n, amount))| {
                            let share = if total.0 > 0 { format!("{}%", pct((amount.0 as i128 * 10_000 / total.0 as i128) as i64)) } else { String::new() };
                            // Each head opens to its expenses and their receipts.
                            v.groups.push((name.clone(), name.clone()));
                            row(i as i64, name, "", n.to_string(), share, amount.format_inr(), "", "")
                        })
                        .collect();
                v.set_rows(rows);
            } else if spec.book == 4 {
                let modes = store.payments_by_mode(from, to).unwrap_or_default();
                let came: Paise = modes.iter().map(|m| m.money_in).sum();
                let went: Paise = modes.iter().map(|m| m.money_out).sum();
                v.set_summary(format!("Money in and out {label} by how it was paid: {} came in, {} went out. Returns set against dues are left out because no money moved.", came.format_inr(), went.format_inr()).into());
                v.set_h_title("Paid by".into());
                v.set_h_a("In".into());
                v.set_h_b("Out".into());
                v.set_h_c("Net".into());
                let purpose = |t: &str| -> &'static str {
                    match t {
                        "sale" => "bills",
                        "due_receipt" => "dues collected",
                        "tailoring_advance" => "stitching advances",
                        "tailoring_refund" => "advances refunded",
                        "purchase_bill" | "vendor_payment" => "vendors",
                        "purchase_return" => "vendor refunds",
                        "worker_payment" => "tailors and cutters",
                        "expense" => "expenses",
                        "sales_return" | "exchange_refund" => "customer refunds",
                        "sale_cancel" => "cancelled bills",
                        _ => "other",
                    }
                };
                v.set_rows(
                    modes
                        .into_iter()
                        .map(|m| {
                            let mode = match m.mode.as_str() {
                                "cash" => "Cash",
                                "upi" => "UPI",
                                "card" => "Card",
                                _ => "Bank",
                            };
                            // UPI and bank transfers by bank account (UPI QR PRD §8).
                            let name = if m.account.is_empty() { mode.to_string() } else { format!("{mode} · {}", m.account) };
                            let sub = m.parts.iter().map(|(t, dir, amt)| format!("{} {}{}", purpose(t), if dir == "in" { "+" } else { "−" }, amt.format_inr())).collect::<Vec<_>>().join(" · ");
                            row(0, name, sub, m.money_in.format_inr(), m.money_out.format_inr(), (m.money_in - m.money_out).format_inr(), "", "")
                        })
                        .collect()
                );
            } else if spec.book == 5 {
                let list = store.day_closings(from, to).unwrap_or_default();
                let net: Paise = list.iter().map(|c| c.difference()).sum();
                let home: Paise = list.iter().map(|c| c.to_owner).sum();
                let bank: Paise = list.iter().map(|c| c.to_bank).sum();
                let net_text = match net.0 {
                    0 => "no cash short or over".to_string(),
                    n if n < 0 => format!("{} short in all", (-net).format_inr()),
                    _ => format!("{} over in all", net.format_inr()),
                };
                v.set_summary(
                    format!("Day closings {label}: {}, {net_text}. {} taken home and {} put in the bank. Newest first.", fmt::plural(list.len() as i64, "closing", "closings"), home.format_inr(), bank.format_inr()).into(),
                );
                v.set_h_title("Closing".into());
                v.set_h_a("Expected".into());
                v.set_h_b("Counted".into());
                v.set_h_c("Short or over".into());
                v.set_rows(
                    list.into_iter()
                        .map(|c| {
                            let diff = c.difference();
                            let mut sub = vec![format!("by {} at {}", c.user, c.created_at.get(11..16).unwrap_or("")), format!("{} kept", c.kept.format_inr())];
                            if !c.to_owner.is_zero() {
                                sub.push(format!("{} taken home", c.to_owner.format_inr()));
                            }
                            if !c.to_bank.is_zero() {
                                sub.push(format!("{} to bank", c.to_bank.format_inr()));
                            }
                            if !c.note.is_empty() {
                                sub.push(c.note.clone());
                            }
                            let (tag, kind) = match diff.0 {
                                0 => ("", ""),
                                d if d < 0 => ("Short", "warning"),
                                _ => ("Over", "info"),
                            };
                            let diff_text = if diff.is_zero() { "Matched".to_string() } else if diff.0 < 0 { format!("−{}", (-diff).format_inr()) } else { format!("+{}", diff.format_inr()) };
                            row(c.id, format!("Closed {}", fmt::date_text(&c.date)), sub.join(" · "), c.expected.format_inr(), c.counted.format_inr(), diff_text, tag, kind)
                        })
                        .collect()
                );
            } else if spec.book == 0 {
                let book = store.day_book(from, to).unwrap_or_default();
                let total: Paise = book.iter().map(|e| e.amount).sum();
                v.set_summary(format!("Day book {label}: {} in the order they happened, {} in all. Each shows the accounts it moved money between.", fmt::plural(book.len() as i64, "entry", "entries"), total.format_inr()).into());
                v.set_h_title("Entry".into());
                v.set_h_a("Date".into());
                v.set_h_b("By".into());
                v.set_h_c("Amount".into());
                v.set_rows(
                    book.into_iter()
                        .map(|e| {
                            let moved = e.lines.iter().map(|(n, d, c)| if d.is_zero() { format!("{n} −{}", c.format_inr()) } else { format!("{n} +{}", d.format_inr()) }).collect::<Vec<_>>().join(" · ");
                            let title = if e.narration.trim().is_empty() { doc(&e.doc_type).to_string() } else { e.narration.clone() };
                            row(0, title, moved, fmt::date_text(&e.date), e.user, e.amount.format_inr(), "", "")
                        })
                        .collect()
                );
            } else {
                // The cash book, or one bank book per bank account, each with its own
                // balance at the start and running balance (UPI QR PRD §8).
                let books: Vec<(String, String)> = if spec.book == 1 {
                    vec![(retail_domain::accounting::acct::CASH.to_string(), "Cash in shop".to_string())]
                } else {
                    let banks = store.bank_accounts().unwrap_or_default();
                    if banks.is_empty() { vec![(retail_domain::accounting::acct::BANK.to_string(), "Bank account".to_string())] } else { banks.into_iter().map(|b| (b.account_code, b.name)).collect() }
                };
                let several = books.len() > 1;
                let upi_set_up = store.default_upi_id().ok().flatten().is_some();
                let mut out = Vec::new();
                let mut parts = Vec::new();
                for (code, what) in &books {
                    let (opening, lines) = store.cash_book(code, from, to).unwrap_or_default();
                    let closing = lines.last().map(|l| l.balance).unwrap_or(opening);
                    let came: Paise = lines.iter().map(|l| l.money_in).sum();
                    let went: Paise = lines.iter().map(|l| l.money_out).sum();
                    parts.push(format!("{what} started at {}, {} came in, {} went out, now {}", opening.format_inr(), came.format_inr(), went.format_inr(), closing.format_inr()));
                    v.looks.extend(crate::explain::balances(opening, &lines, spec.book == 2));
                    let start = if several { format!("{what}: balance at the start") } else { "Balance at the start".to_string() };
                    out.push(row(0, start, "", "", "", opening.format_inr(), "", "group"));
                    out.extend(lines.into_iter().map(|l| {
                        let title = if l.narration.trim().is_empty() { doc(&l.doc_type).to_string() } else { l.narration.clone() };
                        let money = |p: Paise| if p.is_zero() { String::new() } else { p.format_inr() };
                        let (tag, kind) = if l.balance.0 < 0 { ("Below zero", "danger") } else { ("", "") };
                        row(0, title, fmt::date_text(&l.date), money(l.money_in), money(l.money_out), l.balance.format_inr(), tag, kind)
                    }));
                }
                let note = match (spec.book, upi_set_up) {
                    (1, _) => "",
                    (_, true) => " UPI to the shop's UPI IDs shows in its bank account once received; card money once it is moved to the bank.",
                    _ => " UPI and card money shows here only once it is moved to the bank.",
                };
                v.set_summary(format!("{} {label}: {}.{note}", if spec.book == 1 { "Cash" } else if several { "Bank accounts" } else { "Bank account" }, parts.join("; ")).into());
                v.set_h_title("What".into());
                v.set_h_a("In".into());
                v.set_h_b("Out".into());
                v.set_h_c("Balance".into());
                v.set_rows(out);
            }
        }
        9 if !spec.budget => {
            v.set_summary("Only the owner and the accountant can see the activity log.".into());
            v.set_rows(vec![]);
        }
        9 if spec.act_view == 1 => {
            // By person (Users and Access PRD §11).
            let people = store.by_person(spec.from, spec.to).unwrap_or_default();
            let marked = people.iter().filter(|p| !p.note.is_empty()).count() as i64;
            v.set_summary(
                format!(
                    "Each person's bills {label}, the discounts they typed (sales and price lists not counted), owner approvals on their bills, returns, cancellations, and lines taken off a bill before it was finished.{}",
                    if marked > 0 { format!(" {} well above the others; the line says why.", fmt::plural(marked, "person stands", "people stand")) } else { String::new() }
                )
                .into(),
            );
            v.set_h_title("Person".into());
            v.set_h_a("Bills".into());
            v.set_h_b("Discounts typed".into());
            v.set_h_c("Taken off bills".into());
            v.set_rows(
                people
                    .into_iter()
                    .map(|p| {
                        let mut sub = vec![format!("Approvals: {} on their bills, {} given", p.approvals_asked, p.approvals_given), format!("{} · {}", fmt::plural(p.returns, "return", "returns"), fmt::plural(p.cancellations, "cancellation", "cancellations"))];
                        if p.drawer_counts > 0 {
                            let d = p.drawer_difference;
                            sub.push(format!(
                                "{}: {}",
                                fmt::plural(p.drawer_counts, "drawer count", "drawer counts"),
                                match d.0 {
                                    0 => "matched".to_string(),
                                    x if x < 0 => format!("{} short", (-d).format_inr()),
                                    _ => format!("{} extra", d.format_inr()),
                                }
                            ));
                        }
                        if p.small_expenses.0 > 0 {
                            sub.push(format!("small expenses {}", p.small_expenses.format_inr()));
                        }
                        if !p.note.is_empty() {
                            sub.insert(0, p.note.clone());
                        }
                        let disc = if p.discount.is_zero() { "–".to_string() } else { format!("{} ({}%)", p.discount.format_inr(), retail_store::people::share_words(p.discount_bps() / 10 * 10)) };
                        let removed = if p.removed == 0 { "–".to_string() } else { format!("{} · {}", fmt::plural(p.removed, "line", "lines"), p.removed_value.format_inr()) };
                        let (tag, kind) = if p.note.is_empty() { ("", "") } else { ("Look at this", "warning") };
                        row(p.user_id, p.name, sub.join(" · "), format!("{} · {}", p.bills, p.total.format_inr()), disc, removed, tag, kind)
                    })
                    .collect(),
            );
        }
        9 => {
            let rows = store.activity_between(spec.from, spec.to, spec.act_who, spec.act_kind, 2_000).unwrap_or_default();
            v.set_summary(
                format!(
                    "Everything important done in the app {label}, newest first: who did it and when. It cannot be edited.{}",
                    if rows.len() >= 2_000 { " The newest 2,000 are shown; choose fewer days or a person to see the rest." } else { "" }
                )
                .into(),
            );
            v.set_h_title("What happened".into());
            v.set_h_a("".into());
            v.set_h_b("".into());
            v.set_h_c("".into());
            v.set_rows(
                rows.into_iter()
                    .map(|r| {
                        // The audit record keeps the original pricing evidence. The accountant
                        // sees who decided and when, without the floor or the phone alerts.
                        let (title, detail) = match r.action.as_str() {
                            "sale.below_floor_override" if !spec.owner => ("Owner approved a discount".into(), String::new()),
                            action if !spec.owner && action.starts_with("sale.phone_") => (activity_label(action), String::new()),
                            _ => (activity_label(&r.action), r.detail),
                        };
                        let when = format!("{} {}", fmt::date_text(r.at.get(..10).unwrap_or("")), r.at.get(11..16).unwrap_or(""));
                        row(0, title, dots(&[when, if r.who.is_empty() { "—".into() } else { r.who }, detail]), "", "", "", "", "")
                    })
                    .collect(),
            );
        }
        7 if spec.acct == 3 => {
            let accounts = store.account_balances().unwrap_or_default();
            v.ledger_options = accounts.iter().map(|x| format!("{} {}", x.code, x.name)).collect();
            let idx = (spec.ledger.max(0) as usize).min(accounts.len().saturating_sub(1));
            v.ledger = idx as i32;
            let Some(acc) = accounts.get(idx) else {
                return v;
            };
            let (opening, lines) = store.account_ledger(&acc.code, from, to).unwrap_or_default();
            // Shown the usual way for the kind of account: what the shop has for assets and
            // expenses, what it owes or earned for liabilities, equity, and income.
            let usual = |p: Paise| if acc.kind.debit_normal() { p } else { -p };
            let closing = lines.last().map(|l| l.balance).unwrap_or(opening);
            let dr: Paise = lines.iter().map(|l| l.debit).sum();
            let cr: Paise = lines.iter().map(|l| l.credit).sum();
            let side = if acc.kind.debit_normal() { "debit" } else { "credit" };
            v.set_summary(
                format!(
                    "{} (account {}) {label}: started at {}, {} debited and {} credited in {}, now {}. Balances are shown as a {side} balance, the usual side for this account.",
                    acc.name,
                    acc.code,
                    usual(opening).format_inr(),
                    dr.format_inr(),
                    cr.format_inr(),
                    fmt::plural(lines.len() as i64, "entry", "entries"),
                    usual(closing).format_inr()
                )
                .into(),
            );
            v.set_h_title("Entry".into());
            v.set_h_a("Debit".into());
            v.set_h_b("Credit".into());
            v.set_h_c("Balance".into());
            let money = |p: Paise| if p.is_zero() { String::new() } else { p.format_inr() };
            let mut out = vec![row(-1, "Balance at the start", "", "", "", usual(opening).format_inr(), "", "group")];
            out.extend(lines.into_iter().map(|l| {
                let title = if l.narration.trim().is_empty() { doc(&l.doc_type).to_string() } else { l.narration.clone() };
                let number = if title.contains(&l.number) { String::new() } else { l.number };
                let sub = [fmt::date_text(&l.date), number, l.user].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                let (tag, kind) = if usual(l.balance).0 < 0 { ("Other side", "warning") } else { ("", "") };
                row(-1, title, sub, money(l.debit), money(l.credit), usual(l.balance).format_inr(), tag, kind)
            }));
            v.set_rows(out);
        }
        7 if spec.acct > 0 => {
            let vendors = spec.acct == 2;
            let rows = store.dues_ageing(vendors, spec.as_of).unwrap_or_default();
            let mut sums = [Paise::ZERO; 4];
            for r in &rows {
                for (i, b) in r.buckets.iter().enumerate() {
                    sums[i] += *b;
                }
            }
            let total: Paise = sums.iter().copied().sum();
            let who = if vendors { "Vendor dues (what the shop owes)" } else { "Customer dues (what customers owe)" };
            // Customers owing more than they may (PRD §14), against today's limits.
            let over_limit = |id: i64, owes: Paise| (!vendors && spec.as_of == today()).then(|| store.customer_credit_limit(id).ok()).flatten().and_then(|l| l.applies()).filter(|l| owes > *l);
            let over = rows.iter().filter(|r| over_limit(r.party_id, r.total).is_some()).count() as i64;
            let over_text = if over > 0 { format!(" {} more than the most they may owe.", fmt::plural(over, "customer owes", "customers owe")) } else { String::new() };
            v.set_summary(
                format!(
                    "{who} {at}: {} in all. Up to 30 days old {}, 31–60 days {}, 61–90 days {}, over 90 days {}. Oldest first; payments are set against the oldest bills.{over_text}",
                    total.format_inr(),
                    sums[0].format_inr(),
                    sums[1].format_inr(),
                    sums[2].format_inr(),
                    sums[3].format_inr()
                )
                .into(),
            );
            v.set_h_title(if vendors { "Vendor" } else { "Customer" }.into());
            v.set_h_a("Up to 60 days".into());
            v.set_h_b("Over 60 days".into());
            v.set_h_c("Total due".into());
            v.looks = rows.iter().filter_map(|r| crate::explain::dues(r, vendors)).collect();
            v.set_rows(
                rows.into_iter()
                    .map(|r| {
                        let parts = ["0–30", "31–60", "61–90", "90+"]
                            .iter()
                            .zip(r.buckets.iter())
                            .filter(|(_, b)| !b.is_zero())
                            .map(|(l, b)| format!("{l} days {}", b.format_inr()))
                            .collect::<Vec<_>>()
                            .join(" · ");
                        let limit = over_limit(r.party_id, r.total);
                        let limit_text = limit.map(|l| format!("over the {} they may owe", l.format_inr())).unwrap_or_default();
                        let sub = [r.phone.clone(), limit_text, format!("oldest unpaid {} ({} days)", fmt::date_text(&r.oldest), r.oldest_days), parts].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                        let (tag, kind) = if limit.is_some() {
                            ("Over limit", "danger")
                        } else if !r.buckets[3].is_zero() {
                            ("Over 90 days", "danger")
                        } else if !r.buckets[2].is_zero() {
                            ("Over 60 days", "warning")
                        } else {
                            ("", "")
                        };
                        row(r.party_id, r.name, sub, (r.buckets[0] + r.buckets[1]).format_inr(), (r.buckets[2] + r.buckets[3]).format_inr(), r.total.format_inr(), tag, kind)
                    })
                    .collect()
            );
        }
        _ => {
            // Trial balance (PRD §19.2) as of a day; click an account to open its ledger.
            let accounts = store.account_balances().unwrap_or_default();
            let lines = store.trial_balance(spec.as_of).unwrap_or_default();
            let dr: Paise = lines.iter().map(|l| l.debit).sum();
            let cr: Paise = lines.iter().map(|l| l.credit).sum();
            let check = if dr == cr && store.books_balance().unwrap_or(false) { "They match." } else { "They do not match. Do not file anything; contact support." };
            v.set_summary(
                format!("Trial balance as of {}: debits {}, credits {}. {check} Click an account to see its ledger.", display_date(spec.as_of), dr.format_inr(), cr.format_inr()).into(),
            );
            v.set_h_title("Account".into());
            v.set_h_a("Debit".into());
            v.set_h_b("Credit".into());
            v.set_h_c("".into());
            let money = |p: Paise| if p.is_zero() { String::new() } else { p.format_inr() };
            let mut out: Vec<ListRow> = lines
                .into_iter()
                .map(|l| {
                    let kind = match l.kind {
                        AccountKind::Asset => "Asset",
                        AccountKind::Liability => "Liability",
                        AccountKind::Equity => "Owner's equity",
                        AccountKind::Income => "Income",
                        AccountKind::Expense => "Expense",
                    };
                    let id = accounts.iter().position(|x| x.code == l.code).map(|i| i as i64).unwrap_or(-1);
                    row(id, l.name, format!("Account {} · {kind}", l.code), money(l.debit), money(l.credit), String::new(), "", "")
                })
                .collect();
            out.push(row(-1, "Total", "", dr.format_inr(), cr.format_inr(), String::new(), "", "group"));
            v.set_rows(out);
        }
    }
    // Discount Watch's headline figures follow the days and any detail kept, on every view.
    if spec.report == 1 {
        v.kpis = discount_kpis(store, spec);
        if !spec.owner && !spec.outcomes {
            // All discount groupings use column C for contribution in rupees.
            v.h_c.clear();
            for row in &mut v.rows {
                row.c = Default::default();
            }
            v.looks.retain(|l| l.rule != crate::explain::Rule::BelowCost);
        }
    }
    v
}

/// Purchases → By vendor (GST → Purchases by vendor until 2026-12-03): each vendor's bills,
/// less goods sent back, then the old program's vendor bills. The year-end pack prints it.
fn purchases_by_vendor(store: &Store, spec: &ReportSpec) -> ReportView {
    let mut v = ReportView::default();
    let label = spec.label.as_str();
    // Under Composition and unregistered, GST paid to vendors is part of the cost.
    let gst = if store.company().map(|c| c.scheme.charges_gst()).unwrap_or(true) { "input credit" } else { "part of the cost, no input credit" };
    let rows = store.purchases_by_vendor(spec.from, spec.to).unwrap_or_default();
    let taxable: Paise = rows.iter().map(|r| r.taxable).sum();
    let tax: Paise = rows.iter().map(|r| r.tax).sum();
    let paid: Paise = rows.iter().map(|r| r.paid).sum();
    v.set_summary(
        format!(
            "Purchases {label} from {}: value before GST {}, GST paid {} ({gst}), less goods sent back. Paid to vendors {}. Bills count by the vendor's bill date.",
            fmt::plural(rows.len() as i64, "vendor", "vendors"),
            taxable.format_inr(),
            tax.format_inr(),
            paid.format_inr()
        )
        .into(),
    );
    v.set_h_title("Vendor".into());
    v.set_h_a("Value before GST".into());
    v.set_h_b("GST paid".into());
    v.set_h_c("Bills total".into());
    v.set_rows(
        rows.into_iter()
            .map(|r| {
                let returned = if r.returned.is_zero() { String::new() } else { format!("sent back {}", r.returned.format_inr()) };
                let paid = if r.paid.is_zero() { String::new() } else { format!("paid {}", r.paid.format_inr()) };
                let gstin = if r.gstin.is_empty() { String::new() } else { format!("GSTIN {}", r.gstin) };
                let sub = [fmt::plural(r.bills, "bill", "bills"), gstin, returned, paid].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                row(r.vendor_id, r.name, sub, r.taxable.format_inr(), r.tax.format_inr(), r.total.format_inr(), "", "")
            })
            .collect()
    );
    // The old program's vendor bills follow, each vendor as one row, apart from the
    // GST figures above: their input credit was in the old books.
    let old = if spec.old { store.old_purchases_by_vendor(spec.from, spec.to).unwrap_or_default() } else { vec![] };
    if !old.is_empty() {
        let total: Paise = old.iter().map(|r| r.total).sum();
        let bills: i64 = old.iter().map(|r| r.bills).sum();
        v.summary.push_str(&format!(
            " Below them, {} from {} in the old program's records, {} in all; their GST was in the old books, not in the figures above.",
            fmt::plural(bills, "vendor bill", "vendor bills"),
            fmt::plural(old.len() as i64, "vendor", "vendors"),
            total.format_inr()
        ));
        v.rows.extend(old.into_iter().map(|r| {
            let returned = if r.returned.is_zero() { String::new() } else { format!("sent back {}", r.returned.format_inr()) };
            let gstin = if r.gstin.is_empty() { String::new() } else { format!("GSTIN {}", r.gstin) };
            let sub = ["Old program".to_string(), fmt::plural(r.bills, "bill", "bills"), gstin, returned].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
            row(-1, r.name, sub, r.taxable.format_inr(), r.tax.format_inr(), r.total.format_inr(), "", "")
        }));
    }
    v
}

/// The same day a year earlier; 29 February becomes 28 February.
pub fn year_before(d: time::Date) -> time::Date {
    d.replace_year(d.year() - 1).or_else(|_| time::Date::from_calendar_date(d.year() - 1, d.month(), 28)).unwrap_or(d)
}

/// The change from `before` to `now` in basis points, when there was something before.
fn change_bps(now: Paise, before: Paise) -> Option<i64> {
    (before.0 > 0).then(|| retail_domain::money::div_round((now.0 - before.0) as i128 * 10_000, before.0 as i128))
}

/// "up 23% on October 2025", "down 5% on …", or "same as …", to the whole percent.
fn change_words(bps: i64, on: &str) -> String {
    match retail_domain::money::div_round(bps as i128, 100) {
        0 => format!("same as {on}"),
        p if p > 0 => format!("up {p}% on {on}"),
        p => format!("down {}% on {on}", -p),
    }
}

/// Whether a month that sold `month` before GST is Busy: at least one and a half times the
/// average of the `months` months with bills, which sold `total` in all, once three months
/// have bills.
fn busy_month(month: Paise, total: Paise, months: i64) -> bool {
    months >= 3 && month.0 as i128 * 2 * months as i128 >= total.0 as i128 * 3
}

/// A month's name and year, as "October 2026".
pub fn month_name(year: i32, month: u8) -> String {
    format!("{} {year}", Month::try_from(month).unwrap_or(Month::January))
}

/// Sales → By day with By month (PRD §19.3 seasonal apparel trends): each month of a
/// financial year against the same days a year before, so festival and wedding months stand
/// out. A month is its days on By day added up; the month still running counts to `to`, and
/// is compared with the same days a year before. A month is Busy when it sold at least one
/// and a half times the average month with bills, once three months have bills.
fn sales_by_month(store: &Store, spec: &ReportSpec) -> ReportView {
    use retail_store::reports::MonthSales;
    let months = |from, to| if spec.old { store.sales_by_month_with_old(from, to) } else { store.sales_by_month(from, to) }.unwrap_or_default();
    let now = months(spec.from, spec.to);
    let before = months(year_before(spec.from), year_before(spec.to));
    let find = |list: &[MonthSales], y: i32, m: Month| list.iter().find(|x| x.year == y && x.month == m as u8).copied();
    let mut v = ReportView { bars: true, ..Default::default() };
    v.set_h_title("Month".into());
    v.set_h_a("Gross profit".into());
    v.set_h_b("A year before".into());
    v.set_h_c("Sales before GST".into());
    let sum = |list: &[MonthSales], f: fn(&MonthSales) -> Paise| list.iter().map(f).sum::<Paise>();
    let (bills, taxable, profit) = (now.iter().map(|m| m.bills).sum::<i64>(), sum(&now, |m| m.taxable), sum(&now, MonthSales::profit));
    let (bills_before, taxable_before) = (before.iter().map(|m| m.bills).sum::<i64>(), sum(&before, |m| m.taxable));
    if bills == 0 && bills_before == 0 {
        v.set_summary(format!("No bills in {}. Each month shows here once bills are made, with the same month a year before.", spec.label));
        return v;
    }
    let busiest = now.iter().filter(|m| m.taxable.0 > 0).max_by_key(|m| (m.taxable, -(m.year * 12 + m.month as i32))).copied();
    let with_bills = now.iter().filter(|m| m.bills > 0).count() as i64;
    let vs = match change_bps(taxable, taxable_before) {
        Some(bps) => format!(", {}", change_words(bps, "the same days a year before")),
        None => ", with no bills a year before to compare".into(),
    };
    let top = busiest.filter(|_| with_bills >= 2).map(|m| format!(" Busiest month: {}.", month_name(m.year, m.month))).unwrap_or_default();
    // The old program kept no cost: profit is this app's bills' only.
    let old: i64 = now.iter().map(|m| m.old_bills).sum();
    let profit_text = match old {
        0 => format!(", gross profit about {}", profit.format_inr()),
        _ if old == bills => String::new(),
        _ => format!(", gross profit about {} on this app's bills", profit.format_inr()),
    };
    let old_text = match old {
        0 => String::new(),
        _ if old == bills => " These bills are from the old program's records, which kept no cost, so no profit is shown.".to_string(),
        _ => format!(" {} from the old program's records, which kept no cost.", fmt::plural(old, "bill is", "bills are")),
    };
    v.set_summary(format!(
        "Sales by month in {}: {} before GST from {}{profit_text}{vs}.{top}{old_text} Customer returns are taken off in the month they came back.",
        spec.label,
        taxable.format_inr(),
        fmt::plural(bills, "bill", "bills"),
    ));
    let mut csv = csv_line(&["Month", "From", "To", "Bills", "Sales with GST", "Discount", "GST", "Sales before GST", "Cost of goods", "Gross profit", "Bills a year before", "Sales before GST a year before", "Gross profit a year before", "Change in sales before GST %", "Bills from the old program"]);
    let mut rows = Vec::with_capacity(14);
    let mut start = spec.from;
    while start <= spec.to {
        let last = time::Date::from_calendar_date(start.year(), start.month(), time::util::days_in_month(start.month(), start.year())).unwrap_or(start);
        let end = last.min(spec.to);
        let m = find(&now, start.year(), start.month()).unwrap_or(MonthSales { year: start.year(), month: start.month() as u8, ..Default::default() });
        let b = find(&before, start.year() - 1, start.month());
        let name = month_name(m.year, m.month);
        let on = if end < last { format!("{} to {} {} {}", start.day(), year_before(end).day(), start.month(), start.year() - 1) } else { month_name(start.year() - 1, m.month) };
        let change = b.and_then(|b| change_bps(m.taxable, b.taxable));
        let sub = [
            if m.bills == 0 { "No bills".to_string() } else { fmt::plural(m.bills, "bill", "bills") },
            match m.old_bills {
                0 => String::new(),
                n if n == m.bills => "old program".to_string(),
                n => format!("{n} from the old program"),
            },
            if end < last { format!("to {}", fmt::date_text(&fmt_date(end))) } else { String::new() },
            if busy_month(m.taxable, taxable, with_bills) { "Busy month".to_string() } else { String::new() },
            change.map(|bps| change_words(bps, &on)).unwrap_or_default(),
        ]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
        let before_text = b.map(|b| b.taxable.format_inr()).unwrap_or_else(|| "No bills".into());
        // The old program kept no cost, so a month of its bills has no profit to show.
        let profit_cell = if m.bills > 0 && m.old_bills == m.bills { "Not kept".to_string() } else { m.profit().format_inr() };
        let mut r = row(0, name.clone(), sub, profit_cell, before_text, m.taxable.format_inr(), "", "");
        r.bar = busiest.filter(|_| m.taxable.0 > 0).map(|top| (m.taxable.0 as f64 / top.taxable.0 as f64) as f32).unwrap_or(0.0);
        rows.push(r);
        let b = b.unwrap_or_default();
        csv.push_str(&csv_line(&[
            &name,
            &fmt_date(start),
            &fmt_date(end),
            &m.bills.to_string(),
            &m.total.to_plain(),
            &m.discount.to_plain(),
            &m.tax.to_plain(),
            &m.taxable.to_plain(),
            &m.cost.to_plain(),
            &m.profit().to_plain(),
            &b.bills.to_string(),
            &b.taxable.to_plain(),
            &b.profit().to_plain(),
            &change.map(|bps| if bps < 0 { format!("-{}", pct(-bps)) } else { pct(bps) }).unwrap_or_default(),
            &m.old_bills.to_string(),
        ]));
        let Some(next) = end.next_day() else { break };
        start = next;
    }
    let total_sub = [fmt::plural(bills, "bill", "bills"), change_bps(taxable, taxable_before).map(|bps| change_words(bps, "the same days a year before")).unwrap_or_default()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
    let before_total = if bills_before == 0 { "No bills".to_string() } else { taxable_before.format_inr() };
    let profit_total = if bills > 0 && old == bills { "Not kept".to_string() } else { profit.format_inr() };
    rows.push(row(0, "Total", total_sub, profit_total, before_total, taxable.format_inr(), "", "group"));
    v.looks = now.iter().filter_map(crate::explain::month_sale).collect();
    v.set_rows(rows);
    v.csv = Some(csv);
    v
}

/// The first day of the running financial year and today: the days Sales by year's Only
/// … to … counts in each year.
fn same_days_span(ctx: &Shared) -> (time::Date, time::Date) {
    let m = ctx.store.borrow().company().map(|c| c.fy_start_month).unwrap_or(4);
    let t = today();
    (financial_year(t, Month::try_from(m).unwrap_or(Month::April)).1, t)
}

/// "1 Apr", "20 Nov".
fn day_month(d: time::Date) -> String {
    format!("{} {}", d.day(), display_date(d).get(3..6).unwrap_or(""))
}

/// The day `years` financial years before `d`, the same day and month; 29 February becomes
/// 28 February.
fn years_before(d: time::Date, years: i32) -> time::Date {
    d.replace_year(d.year() - years).or_else(|_| time::Date::from_calendar_date(d.year() - years, d.month(), 28)).unwrap_or(d)
}

/// Sales → By day → Each year (switch-over module §4, asked for on 2026-11-20): every
/// financial year side by side, the old program's years and this app's, newest first, with
/// bills, the average bill, sales, and the change on the year before. The year still running
/// is compared with the same days a year before. With Only … to …, every year counts the
/// same days the running year has had, so each compares like for like.
fn sales_by_year(store: &Store, spec: &ReportSpec) -> ReportView {
    let mut v = ReportView { bars: true, ..Default::default() };
    v.set_h_title("Financial year".into());
    v.set_h_a("Bills".into());
    v.set_h_b("Average bill".into());
    v.set_h_c("Sales".into());
    let t = spec.to;
    let years = crate::year_pack::sales_years(store);
    let Some(running) = years.first().cloned() else { return v };
    let first_day = store.first_sale_date().ok().flatten();
    let counted = |p: &retail_store::old_records::PeriodSales| if spec.old { (p.all_bills(), p.all_total()) } else { (p.bills, p.total) };
    let sales = |from: time::Date, to: time::Date| store.sales_between(from, to).unwrap_or_default();
    // Each year's days: the whole year, or the same days as the running year so far.
    let span = |n: i32, y: &crate::year_pack::Year| -> (time::Date, time::Date) {
        let to = if spec.same_days { years_before(t, n).min(y.to) } else { y.to };
        (y.from, to)
    };
    struct Line {
        label: String,
        from: time::Date,
        to: time::Date,
        so_far: bool,
        p: retail_store::old_records::PeriodSales,
        bills: i64,
        total: Paise,
    }
    let lines: Vec<Line> = years
        .iter()
        .enumerate()
        .map(|(n, y)| {
            let (from, to) = span(n as i32, y);
            let p = sales(from, to);
            let (bills, total) = counted(&p);
            Line { label: y.label.clone(), from, to, so_far: y.so_far, p, bills, total }
        })
        .collect();
    let any_old = spec.old && lines.iter().any(|l| l.p.old_bills > 0);
    let best = lines.iter().filter(|l| l.total.0 > 0).max_by_key(|l| l.total).map(|l| (l.label.clone(), l.total));
    let average = |total: Paise, bills: i64| if bills > 0 { Paise(retail_domain::money::div_round(total.0 as i128, bills as i128)) } else { Paise::ZERO };
    let mut csv = csv_line(&["Financial year", "From", "To", "Bills", "Bills in this app", "Bills from the old program", "Sales", "Sales in this app", "Sales from the old program", "Average bill", "Change on the year before %"]);
    let mut rows = Vec::with_capacity(lines.len() + 1);
    let mut running_change = None;
    for (n, l) in lines.iter().enumerate() {
        // The year before: the next line down, or for the year still running, its same days.
        let before = match lines.get(n + 1) {
            Some(prev) if l.so_far && !spec.same_days => Some((prev.label.clone(), counted(&sales(prev.from, year_before(l.to))).1, true)),
            Some(prev) => Some((prev.label.clone(), prev.total, spec.same_days)),
            None => None,
        };
        let change = before.as_ref().and_then(|(_, b, _)| change_bps(l.total, *b));
        let change_text = match (&before, change) {
            (Some((label, _, true)), Some(bps)) => change_words(bps, &format!("the same days of {label}")),
            (Some((label, _, false)), Some(bps)) => change_words(bps, label),
            _ => String::new(),
        };
        if l.so_far {
            running_change = Some(change_text.clone());
        }
        let source = if !any_old {
            String::new()
        } else {
            match (l.p.bills > 0, l.p.old_bills > 0) {
                (true, true) => "Old program and this app".to_string(),
                (false, true) => "Old program".to_string(),
                (true, false) => "This app".to_string(),
                _ => String::new(),
            }
        };
        let started = first_day.filter(|d| n + 1 == lines.len() && *d > l.from).map(|d| format!("from {}", display_date(d))).unwrap_or_default();
        let until = if l.so_far { format!("to {}", display_date(l.to)) } else { String::new() };
        let sub = [source, started, until, if l.bills == 0 { "No bills".to_string() } else { change_text }].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
        let title = if l.so_far { format!("{} so far", l.label) } else { l.label.clone() };
        let mut r = row(0, title.clone(), sub, l.bills.to_string(), if l.bills > 0 { average(l.total, l.bills).format_inr() } else { "–".to_string() }, l.total.format_inr(), "", "");
        r.bar = best.as_ref().filter(|_| l.total.0 > 0).map(|(_, top)| (l.total.0 as f64 / top.0 as f64) as f32).unwrap_or(0.0);
        rows.push(r);
        csv.push_str(&csv_line(&[
            &title,
            &fmt_date(l.from),
            &fmt_date(l.to),
            &l.bills.to_string(),
            &l.p.bills.to_string(),
            &if spec.old { l.p.old_bills.to_string() } else { "0".to_string() },
            &l.total.to_plain(),
            &l.p.total.to_plain(),
            &if spec.old { l.p.old_total.to_plain() } else { "0.00".to_string() },
            &average(l.total, l.bills).to_plain(),
            &change.map(|bps| if bps < 0 { format!("-{}", pct(-bps)) } else { pct(bps) }).unwrap_or_default(),
        ]));
    }
    let (bills, total) = (lines.iter().map(|l| l.bills).sum::<i64>(), lines.iter().map(|l| l.total).sum::<Paise>());
    let with_bills = lines.iter().filter(|l| l.bills > 0).count() as i64;
    rows.push(row(0, "All years", fmt::plural(with_bills, "year with bills", "years with bills"), bills.to_string(), average(total, bills).format_inr(), total.format_inr(), "", "group"));
    let days = if spec.same_days { format!(", each from {} to {}", day_month(running.from), day_month(t)) } else { String::new() };
    let mut summary = if bills == 0 {
        format!("Sales by year{days}: no bills yet. Each financial year shows here side by side once bills are made.")
    } else {
        let span = match (lines.last(), lines.first()) {
            (Some(a), Some(b)) if a.label != b.label => format!("{} financial years, {} to {} so far", lines.len(), a.label, b.label),
            _ => format!("financial year {} so far", running.label),
        };
        let mut s = format!("Sales by year{days}: {span}, {} from {}, {} a bill on average.", total.format_inr(), fmt::plural(bills, "bill", "bills"), average(total, bills).format_inr());
        if let Some((label, top)) = best.filter(|_| with_bills >= 2) {
            s.push_str(&format!(" Best year: {label}, {}.", top.format_inr()));
        }
        let now = &lines[0];
        s.push_str(&format!(" This year so far: {}", now.total.format_inr()));
        match running_change.filter(|c| !c.is_empty()) {
            Some(c) => s.push_str(&format!(", {c}.")),
            None => s.push('.'),
        }
        s
    };
    summary.push_str(" Sales are what the bills came to, GST included; customer returns are not taken off.");
    if any_old && let Ok(Some(o)) = store.old_summary() {
        summary.push_str(&format!(" Bills up to {} come from the old program's records.", fmt::date_text(&o.last)));
    }
    v.set_summary(summary);
    v.set_rows(rows);
    v.csv = Some(csv);
    v
}

/// Sales → Bought against sold (PRD §19.3 purchase-versus-sale analysis and sell-through):
/// each item, or each size and colour, lowest sell-through first. The screen shows what was
/// kept and what sold, with the parts in the details; the spreadsheet has a column for each.
/// How a report names the rows of a cut: "Item", "Item, size and colour" (or "Item" on Sales
/// by item), or the detail, "Brand".
fn cut_heading(cut: &ItemCut, bought: bool) -> String {
    match cut {
        ItemCut::Item => "Item".into(),
        ItemCut::Variant if bought => "Item, size and colour".into(),
        ItemCut::Variant => "Item".into(),
        c => {
            let w = c.name();
            let mut w = w.chars();
            format!("{}{}", w.next().map(|x| x.to_uppercase().to_string()).unwrap_or_default(), w.as_str())
        }
    }
}

/// The start of a cut report's summary: "Sales by brand this month", or one group's,
/// "Brand Biba this month".
fn cut_lead(spec: &ReportSpec) -> String {
    match spec.kept_title() {
        Some(kept) => format!("{kept} {}", spec.label),
        None => format!("{} {}", cut_title(spec), spec.label),
    }
}

/// Whether a cut report's spreadsheet has a Brand column for its items: not for groups, and
/// not inside one brand, whose column already says it.
fn brand_column(spec: &ReportSpec) -> bool {
    !spec.item_cut().is_group() && !spec.kept().iter().any(|k| k.cut == ItemCut::Brand)
}

/// The spreadsheet columns that name a cut report's rows: the group opened, the row's name,
/// its brand, its size and colour, or how many items a group has.
fn cut_columns(spec: &ReportSpec) -> Vec<String> {
    let cut = spec.item_cut();
    let mut head = Vec::new();
    head.extend(spec.kept().iter().map(|k| cut_heading(&k.cut, false)));
    if cut.is_group() {
        head.extend([cut_heading(&cut, false), "Items".into()]);
    } else {
        head.push("Item".into());
        if brand_column(spec) {
            head.push("Brand".into());
        }
        if cut == ItemCut::Variant {
            head.push("Size and colour".into());
        }
    }
    head
}

/// The cells for [`cut_columns`] on one row.
fn cut_cells(spec: &ReportSpec, name: &str, brand: &str, detail: &str, items: i64) -> Vec<String> {
    let cut = spec.item_cut();
    let mut cells = Vec::new();
    cells.extend(spec.kept().iter().map(|k| k.name.clone()));
    if cut.is_group() {
        cells.extend([name.to_string(), items.to_string()]);
    } else {
        cells.push(name.to_string());
        if brand_column(spec) {
            cells.push(brand.to_string());
        }
        if cut == ItemCut::Variant {
            cells.push(detail.to_string());
        }
    }
    cells
}

/// A row's id: its place among the groups when it is a group that opens to its items (not
/// stitching and services, which are no items), otherwise -1.
fn group_id(spec: &ReportSpec, groups: &mut Vec<(String, String)>, key: &str, name: &str, items: i64) -> i64 {
    if !spec.shows_groups() || items == 0 {
        return -1;
    }
    groups.push((key.to_string(), name.to_string()));
    groups.len() as i64 - 1
}

/// Sales → By item, cut by each item, each size and colour, or a product detail, or one
/// group's items (PRD §19.1, §19.5).
fn sales_by_item(store: &Store, spec: &ReportSpec) -> ReportView {
    let cut = spec.item_cut();
    let rows = store.item_sales(spec.from, spec.to, cut.clone(), spec.only()).unwrap_or_default();
    let sales: Paise = rows.iter().map(|r| r.sales).sum();
    let profit: Paise = rows.iter().map(|r| r.profit()).sum();
    let discount: Paise = rows.iter().map(|r| r.discount).sum();
    let all = retail_store::reports::ItemSales { sales, cost: sales - profit, discount, gross: rows.iter().map(|r| r.gross).sum(), ..Default::default() };
    let before = before_span(spec.period, spec.from, spec.to)
        .map(|(f, t, words)| format!("{words} {}", headline(store.item_sales(f, t, ItemCut::Item, spec.only()).unwrap_or_default().iter().map(|r| r.sales).sum())));
    let kpis = {
        let many = fmt::plural(rows.len() as i64, &cut.name(), &cut.plural());
        let margin = all.margin_bps().map(|m| format!("{}% margin", signed_pct(m))).unwrap_or_default();
        let off = match all.discount_bps() {
            Some(d) if !discount.is_zero() => format!("{}% off the price on the tag", pct(d)),
            _ => "none given".into(),
        };
        let mut figures = vec![kpi("Sales before GST", headline(sales), dots(&[many, before.unwrap_or_default()]))];
        if spec.owner {
            let gp = kpi("Gross profit", headline(profit), margin);
            figures.push(if profit.0 < 0 { warning(gp) } else { gp });
        }
        figures.push(kpi("Discount", headline(discount), off));
        figures
    };
    let share = |bps: Option<i64>| bps.map(|b| format!("{}%", signed_pct(b))).unwrap_or_default();
    // Over more than one financial year, each row's sales in each year (PRD §19.5).
    let parts = year_parts(spec.from, spec.to, fy_start(store));
    let parts = if parts.len() > 1 { parts } else { vec![] };
    let by_year: Vec<std::collections::HashMap<String, Paise>> =
        parts.iter().map(|p| store.item_sales(p.from, p.to, cut.clone(), spec.only()).unwrap_or_default().into_iter().map(|r| (r.key, r.sales)).collect()).collect();
    let row_years = |key: &str| by_year.iter().map(|m| m.get(key).copied().unwrap_or_default()).collect::<Vec<Paise>>();
    let mut v = ReportView::default();
    let open = if spec.shows_groups() { format!(" Click {} to see its items.", crate::lists::a_or_an(&cut.name())) } else { String::new() };
    let years = if parts.is_empty() {
        String::new()
    } else {
        let totals: Vec<Paise> = by_year.iter().map(|m| m.values().copied().sum()).collect();
        match years_text(&parts, &totals) {
            t if t.is_empty() => String::new(),
            t => format!(" By financial year: {}.", t.replace(" · ", ", ")),
        }
    };
    // The old program's bills have item names typed by hand, with no brand, size, or section.
    let old = store.sales_between(spec.from, spec.to).map(|p| p.old_bills).unwrap_or(0);
    let old = match old {
        0 => String::new(),
        1 => " The old program's one bill is not here, as its items have no brand or size.".to_string(),
        n => format!(" The old program's {} bills are not here, as their items have no brand or size.", retail_domain::money::group_indian(n as u64)),
    };
    let earnings = if spec.owner {
        let margin = all.margin_bps().map(|m| format!(" ({}% margin)", signed_pct(m))).unwrap_or_default();
        format!(", gross profit {}{margin}", profit.format_inr())
    } else {
        String::new()
    };
    let off = match all.discount_bps() {
        Some(d) if !discount.is_zero() => format!(" ({}% off the price on the tag)", pct(d)),
        _ => String::new(),
    };
    let discount = if discount.is_zero() { "no discount".to_string() } else { format!("discount {}{off}", discount.format_inr()) };
    v.set_summary(format!(
        "{}, best sellers first: sales before GST {}, {discount}{earnings}.{years} Customer returns are taken off, with their discount; cancelled bills are left out.{old}{open}",
        cut_lead(spec),
        sales.format_inr()
    ));
    v.kpis = kpis;
    v.set_h_title(cut_heading(&cut, false));
    v.set_h_a("Sold".into());
    v.set_h_b("Sales before GST".into());
    v.set_h_d("Discount".into());
    if spec.owner {
        v.set_h_c("Gross profit".into());
        v.set_h_e("Margin".into());
        v.looks = rows.iter().filter_map(crate::explain::item_sale).collect();
    }
    let qty = |q: Qty, metres: bool| if metres { format!("{q} m") } else { q.to_string() };
    let mut groups = Vec::new();
    v.rows = rows
        .iter()
        .map(|r| {
            let returned = if r.returned.is_zero() { String::new() } else { format!("{} returned", qty(r.returned, r.metres)) };
            let items = if cut.is_group() && r.items > 0 { fmt::plural(r.items, "item", "items") } else { String::new() };
            // The years first: they are what a report over several years is for, and the
            // screen cuts a long line short (print shows it all).
            let years = years_text(&parts, &row_years(&r.key));
            let off = match r.discount_bps() {
                Some(d) if !r.discount.is_zero() => format!("{}% off", pct(d)),
                _ => String::new(),
            };
            let sub = [r.detail.clone(), items, years, returned, off].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
            let (tag, kind) = if spec.owner && r.profit().0 < 0 { ("Below cost", "danger") } else { ("", "") };
            let title = if cut.is_group() { r.name.clone() } else { fmt::item_name(&r.name, &r.brand) };
            let id = group_id(spec, &mut groups, &r.key, &r.name, r.items);
            let discount = if r.discount.is_zero() { "–".to_string() } else { r.discount.format_inr() };
            let mut item = row(id, title, sub, qty(r.net_qty(), r.metres), r.sales.format_inr(), "", tag, kind);
            item.d = discount.into();
            if spec.owner {
                item.c = r.profit().format_inr().into();
                item.e = share(r.margin_bps()).into();
            }
            item
        })
        .collect();
    v.groups = groups;
    let mut head = cut_columns(spec);
    head.extend(["Unit", "Sold on bills", "Returned by customers", "At the price on the tag", "Discount", "Discount %", "Sales before GST"].map(String::from));
    if spec.owner {
        head.extend(["Cost of goods", "Gross profit", "Margin %"].map(String::from));
    }
    head.extend(parts.iter().map(|p| p.column("Sales before GST")));
    let mut csv = csv_line(&head.iter().map(String::as_str).collect::<Vec<_>>());
    for r in &rows {
        let mut cells = cut_cells(spec, &r.name, &r.brand, &r.detail, r.items);
        let unit = if r.is_services() { "" } else if r.metres { "metres" } else { "pieces" };
        let num = |p: Paise| p.format_inr().replace(['₹', ','], "");
        let bps = |b: Option<i64>| b.map(signed_pct).unwrap_or_default();
        cells.extend([unit.to_string(), r.sold.to_string(), r.returned.to_string(), num(r.gross), num(r.discount), bps(r.discount_bps()), num(r.sales)]);
        if spec.owner {
            cells.extend([num(r.cost), num(r.profit()), bps(r.margin_bps())]);
        }
        cells.extend(row_years(&r.key).into_iter().map(num));
        csv.push_str(&csv_line(&cells.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    v.csv = Some(csv);
    v
}

fn bought_against_sold(store: &Store, spec: &ReportSpec) -> ReportView {
    use retail_domain::money::div_round;
    use retail_store::reports::BoughtSold;
    let cut = spec.item_cut();
    let list = store.bought_against_sold(spec.from, spec.to, cut.clone(), spec.only()).unwrap_or_default();
    let qty = |q: Qty, metres: bool| if metres { format!("{q} m") } else { q.to_string() };
    let through = |r: &BoughtSold| r.sell_through_bps().map(|b| format!("{}%", div_round(b as i128, 100)));
    let total = |f: fn(&BoughtSold) -> Qty| {
        let of = |metres: bool| list.iter().filter(|r| r.metres == metres).map(f).sum::<Qty>();
        pieces_and_metres(of(false), of(true))
    };
    let bought: Vec<&BoughtSold> = list.iter().filter(|r| r.sell_through_bps().is_some()).collect();
    let slow = bought.iter().filter(|r| r.sell_through_bps().unwrap_or(0) < 5_000).count() as i64;
    let what = match &cut {
        ItemCut::Item => ("item".to_string(), "items".to_string()),
        c => (c.name(), c.plural()),
    };
    let mut v = ReportView::default();
    let half = if bought.is_empty() { String::new() } else { format!(", and {slow} of {} bought sold less than half", fmt::plural(bought.len() as i64, &what.0, &what.1)) };
    let open = if spec.shows_groups() { format!(" Click {} to see its items.", crate::lists::a_or_an(&cut.name())) } else { String::new() };
    v.set_summary(if list.is_empty() {
        format!("Nothing was bought from vendors or sold {}.", spec.label)
    } else {
        format!(
            "{}, lowest sell-through first: {} bought, {} sold{half}. Sell-through is sold out of bought: bought less what went back to vendors, sold less what customers brought back. Not bought means it sold from older stock. On hand is today's stock.{open}",
            cut_lead(spec),
            total(BoughtSold::kept),
            total(BoughtSold::net_sold),
        )
    });
    v.set_h_title(cut_heading(&cut, true));
    v.set_h_a("Bought".into());
    v.set_h_b("Sold".into());
    v.set_h_c("Sell-through".into());
    let title = |r: &BoughtSold| if cut.is_group() { r.name.clone() } else { fmt::item_name(&r.name, &r.brand) };
    v.looks = list.iter().filter(|r| r.on_hand.0 < 0).filter_map(|r| crate::explain::stock_row(&crate::explain::named(&title(r), &[&r.detail]), r.on_hand, Paise::ZERO, r.metres)).collect();
    let mut groups = Vec::new();
    v.rows = list
        .iter()
        .map(|r| {
            let came = if r.sent_back.is_zero() { format!("{} on vendor bills", qty(r.bought, r.metres)) } else { format!("{} on vendor bills, {} sent back", qty(r.bought, r.metres), qty(r.sent_back, r.metres)) };
            let went = if r.returned.is_zero() { format!("{} on bills", qty(r.sold, r.metres)) } else { format!("{} on bills, {} returned", qty(r.sold, r.metres), qty(r.returned, r.metres)) };
            let items = if cut.is_group() { fmt::plural(r.items, "item", "items") } else { String::new() };
            let sub = [r.detail.clone(), items, came, went, format!("{} on hand now", qty(r.on_hand, r.metres))].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
            let shown = through(r).unwrap_or_else(|| "Not bought".into());
            let id = if spec.shows_groups() { group_id(spec, &mut groups, &r.key, &r.name, r.items) } else { r.id };
            row(id, title(r), sub, qty(r.kept(), r.metres), qty(r.net_sold(), r.metres), shown, "", "")
        })
        .collect();
    v.groups = groups;
    let mut head = cut_columns(spec);
    if !cut.is_group() && cut != ItemCut::Variant {
        // Each item: an empty size and colour column, as before groups existed.
        head.push("Size and colour".into());
    }
    head.extend(["Unit", "Bought on vendor bills", "Sent back to vendors", "Sold on bills", "Returned by customers", "On hand now", "Sell-through %"].map(String::from));
    let mut csv = csv_line(&head.iter().map(String::as_str).collect::<Vec<_>>());
    for r in &list {
        let mut cells = cut_cells(spec, &r.name, &r.brand, &r.detail, r.items);
        if !cut.is_group() && cut != ItemCut::Variant {
            cells.push(String::new());
        }
        let through_pct = r.sell_through_bps().map(pct).unwrap_or_default();
        let unit = if r.metres { "metres" } else { "pieces" };
        cells.extend([unit.to_string(), r.bought.to_string(), r.sent_back.to_string(), r.sold.to_string(), r.returned.to_string(), r.on_hand.to_string(), through_pct]);
        csv.push_str(&csv_line(&cells.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    v.csv = Some(csv);
    v
}

/// Discount Watch's summary: the totals of all bills, or of one group's, after `lead`
/// ("Discount Watch this month", "Brand Biba this month").
fn discount_summary(owner: bool, lead: &str, all: &retail_store::reports::DiscountRow, open: &str) -> String {
    let profit = if owner { format!(", gross profit after discount {} (sales before GST less cost)", all.profit().format_inr()) } else { String::new() };
    format!(
        "{lead}: sales at listed price {}, discount given {} ({}% of it){profit}. {}. Cancelled bills are left out; returns are not discounts and show in Sales.{open}",
        all.gross.format_inr(),
        all.discount.format_inr(),
        pct(all.rate_bps()),
        fmt::plural(all.bills, "bill", "bills"),
    )
}

/// How much of an item: "3 pieces", "4.5 metres".
fn amount_of(q: Qty, metres: bool) -> String {
    if metres { pieces_and_metres(Qty::ZERO, q) } else { pieces_and_metres(q, Qty::ZERO) }
}

/// Discount Watch → How they turned out (PRD §24 recommendation outcome data; Discount PRD
/// §9, §10 Stage B): each discounted line with what the app knew when it was given and
/// what happened since, newest first.
fn discount_outcomes(store: &Store, spec: &ReportSpec) -> ReportView {
    let label = spec.label.as_str();
    let rows = store.discount_outcomes(spec.from, spec.to).unwrap_or_default();
    let mut v = ReportView::default();
    let pricing = if spec.owner {
        let below = rows.iter().filter(|r| r.below_safe).count();
        let unknown = rows.iter().filter(|r| r.safe_price.is_zero()).count();
        let unpriced = if unknown > 0 { format!(", {unknown} with no cost to judge by") } else { String::new() };
        format!(", {below} below the safe price with the owner's approval{unpriced}")
    } else {
        String::new()
    };
    let back = rows.iter().filter(|r| r.returned.is_positive()).count() as i64;
    let out = rows.iter().filter(|r| !r.on_hand.is_positive()).count() as i64;
    v.set_summary(if rows.is_empty() {
        format!("How discounts turned out {label}: no discounted lines yet. Lines discounted from now on are recorded with what was known when the discount was given.")
    } else {
        format!(
            "How discounts turned out {label}: {}{pricing}. {} came back since; {} now sold out.",
            fmt::plural(rows.len() as i64, "discounted line", "discounted lines"),
            fmt::plural(back, "line", "lines"),
            fmt::plural(out, "item is", "items are")
        )
    });
    v.set_h_title("Item".into());
    v.set_h_a("Discount".into());
    v.set_h_b("Came back".into());
    v.set_h_c("Since then".into());
    v.rows = rows
        .iter()
        .map(|r| {
            let name = fmt::item_name(&r.name, &r.brand);
            let title = if r.detail.is_empty() { name } else { format!("{name} · {}", r.detail) };
            let safe = if !spec.owner {
                String::new()
            } else if r.safe_price.is_zero() {
                "no cost known".to_string()
            } else if r.below_safe {
                format!("below the safe price {}{}", r.safe_price.format_inr(), if r.approved_by.is_empty() { String::new() } else { format!(", approved by {}", r.approved_by) })
            } else {
                format!("safe price {}", r.safe_price.format_inr())
            };
            let then = format!(
                "then {} in stock{}, {} sold in 30 days",
                r.stock_before,
                r.age_days.map(|d| format!(", {} in the shop", fmt::plural(d, "day", "days"))).unwrap_or_default(),
                r.sold_30d
            );
            // What matters most first, as the screen cuts the line short; print shows it all.
            let sub = [safe, then, format!("{} each, listed {}", r.sold_each.format_inr(), r.listed.format_inr()), r.reason.clone(), r.bill.clone(), fmt::date_text(&r.date)].into_iter().filter(|x| !x.trim().is_empty()).collect::<Vec<_>>().join(" · ");
            let since = if r.on_hand.is_positive() { format!("{} sold, {} left", r.sold_since, r.on_hand) } else { format!("{} sold, sold out", r.sold_since) };
            let (tag, kind) = if spec.owner && r.below_safe { ("Below safe price", "warning") } else { ("", "") };
            row(0, title, sub, r.discount.format_inr(), if r.returned.is_positive() { r.returned.to_string() } else { "–".into() }, since, tag, kind)
        })
        .collect();
    v
}

/// Discount Watch by a product detail (PRD §12, §19.5): each item, each size and colour, or
/// each group, or one group's items, biggest discount first.
fn discount_by_cut(store: &Store, spec: &ReportSpec) -> ReportView {
    let (from, to) = (spec.from, spec.to);
    let cut = spec.item_cut();
    let mut rows = store.discount_watch(from, to, DiscountGroup::Cut(cut.clone()), spec.only()).unwrap_or_default();
    if spec.pct_sort {
        sort_by_share(&mut rows);
    }
    // The totals of every bill, or of the opened group, whose bills are counted once.
    let all = match spec.kept().split_last() {
        Some((last, rest)) => {
            let rest = Only(rest.iter().map(|k| (k.cut.clone(), k.key.clone())).collect());
            store.discount_watch(from, to, DiscountGroup::Cut(last.cut.clone()), rest).unwrap_or_default().into_iter().find(|g| g.key == last.key).unwrap_or_default()
        }
        None => store.discount_totals(from, to).unwrap_or_default(),
    };
    let mut v = ReportView::default();
    let open = if spec.shows_groups() { format!(" Click {} to see its items.", crate::lists::a_or_an(&cut.name())) } else { String::new() };
    v.set_summary(discount_summary(spec.owner, &cut_lead(spec), &all, &open));
    v.set_h_title(cut_heading(&cut, false));
    v.set_h_a("At listed price".into());
    v.set_h_b("Discount".into());
    v.set_h_d("% off".into());
    v.set_h_c("Profit after discount".into());
    v.looks = rows.iter().flat_map(crate::explain::discount_row).collect();
    let mut groups = Vec::new();
    v.rows = rows
        .iter()
        .map(|r| {
            let rate = r.rate_bps();
            let (tag, kind) = if rate >= 1000 { ("10%+", "warning") } else { ("", "") };
            let items = if cut.is_group() && r.items > 0 { fmt::plural(r.items, "item", "items") } else { String::new() };
            let bills = fmt::plural(r.bills, "bill", "bills");
            let sold = if r.is_services() { bills } else { format!("{} on {bills}", amount_of(r.qty, r.metres)) };
            let sub = [r.detail.clone(), items, sold, format!("sold for {} before GST", r.taxable.format_inr())].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
            let title = if cut.is_group() { r.label.clone() } else { fmt::item_name(&r.label, &r.brand) };
            let id = group_id(spec, &mut groups, &r.key, &r.label, r.items);
            // A category with its own discount budget says how much of it is used this year.
            let sub = match (cut == ItemCut::Name && spec.budget, crate::budget::category_note(store, &r.label)) {
                (true, Some(note)) => format!("{sub} · {note}"),
                _ => sub,
            };
            ListRow { d: format!("{}%", pct(rate)).into(), ..row(id, title, sub, r.gross.format_inr(), r.discount.format_inr(), r.profit().format_inr(), tag, kind) }
        })
        .collect();
    v.groups = groups;
    let mut head = cut_columns(spec);
    head.extend(["Unit", "Quantity", "Bills", "At listed price", "Discount", "Discount %", "Sales before GST"].map(String::from));
    if spec.owner {
        head.extend(["Cost of goods", "Profit after discount"].map(String::from));
    }
    let mut csv = csv_line(&head.iter().map(String::as_str).collect::<Vec<_>>());
    for r in &rows {
        let mut cells = cut_cells(spec, &r.label, &r.brand, &r.detail, r.items);
        let unit = if r.is_services() { "" } else if r.metres { "metres" } else { "pieces" };
        cells.extend([unit.to_string(), r.qty.to_string(), r.bills.to_string(), r.gross.to_plain(), r.discount.to_plain(), pct(r.rate_bps()), r.taxable.to_plain()]);
        if spec.owner {
            cells.extend([r.cost.to_plain(), r.profit().to_plain()]);
        }
        csv.push_str(&csv_line(&cells.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    v.csv = Some(csv);
    v
}

/// Sales by day's headline figures: sales with GST after returns and their bills (with the
/// days before), the average bill, gross profit on this app's bills, the discount, and what
/// came back.
#[allow(clippy::too_many_arguments)]
fn sales_kpis(owner: bool, total: Paise, bills: i64, profit: Paise, taxable: Paise, old_bills: i64, discount: Paise, back: Paise, before: Option<String>) -> Vec<Kpi> {
    let mut k = vec![kpi("Sales", headline(total), dots(&[fmt::plural(bills, "bill", "bills"), before.unwrap_or_default()]))];
    if bills > 0 {
        k.push(kpi("Average bill", headline(Paise(retail_domain::money::div_round(total.0 as i128, bills as i128))), "with GST"));
    }
    // The old program kept no cost.
    if owner && old_bills < bills && taxable.0 > 0 {
        let margin = format!("{}% of sales before GST", signed_pct(retail_domain::money::div_round(profit.0 as i128 * 10_000, taxable.0 as i128)));
        let mine = if old_bills > 0 { "on this app's bills".to_string() } else { String::new() };
        let gp = kpi("Gross profit", headline(profit), dots(&[margin, mine]));
        k.push(if profit.0 < 0 { warning(gp) } else { gp });
    }
    k.push(kpi("Discount", headline(discount), if discount.is_zero() { "none given" } else { "Discount Watch shows where it went" }));
    k.push(kpi("Came back", headline(back), if back.is_zero() { "nothing came back" } else { "on returns, already taken off" }));
    k
}

/// Discount Watch's headline figures (2026-12-03) for the days and the details kept: the
/// discount given (with the days before), the bills that had one, the part typed at the
/// counter, the profit left after it, and the year's discount budget.
fn discount_kpis(store: &Store, spec: &ReportSpec) -> Vec<Kpi> {
    use retail_domain::money::div_round;
    let only = spec.only();
    let f = store.discount_figures(spec.from, spec.to, only.clone()).unwrap_or_default();
    let before = before_span(spec.period, spec.from, spec.to)
        .map(|(b, e, words)| format!("{words} {}", headline(store.discount_figures(b, e, only.clone()).map(|x| x.discount).unwrap_or_default())))
        .unwrap_or_default();
    let given = if f.discount.is_zero() { "none given".to_string() } else { format!("{}% off {} at listed price", pct(f.rate_bps()), headline(f.gross)) };
    let mut k = vec![kpi("Discount given", headline(f.discount), dots(&[given, before]))];
    let each = if f.discounted_bills > 0 { format!("{} each on average", headline(Paise(div_round(f.discount.0 as i128, f.discounted_bills as i128)))) } else { String::new() };
    k.push(kpi("Bills with a discount", format!("{} of {}", f.discounted_bills, f.bills), dots(&[format!("{} of bills", share_of(f.discounted_bills, f.bills)), each])));
    let counter = if f.discount.is_zero() {
        "nothing typed".to_string()
    } else if (f.sale + f.price_list).is_zero() {
        "all of it; none from sales or price lists".to_string()
    } else {
        format!("{} of it; the rest from sales and price lists", share_of(f.counter.0, f.discount.0))
    };
    k.push(kpi("Typed at the counter", headline(f.counter), counter));
    if spec.owner {
        let profit = f.profit();
        let margin = if f.taxable.0 > 0 { format!("{}% of sales before GST", signed_pct(div_round(profit.0 as i128 * 10_000, f.taxable.0 as i128))) } else { String::new() };
        let p = kpi("Profit after discount", headline(profit), margin);
        k.push(if profit.0 < 0 { warning(p) } else { p });
    }
    if spec.budget {
        k.extend(crate::budget::kpi(store, spec.to.min(today()), spec.owner));
    }
    k
}

/// Discount rows with the highest share off first, then the most rupees off.
fn sort_by_share(rows: &mut [retail_store::reports::DiscountRow]) {
    rows.sort_by(|a, b| b.rate_bps().cmp(&a.rate_bps()).then(b.discount.cmp(&a.discount)));
}

/// The details Discount Watch → Highest discounts shows, in the shop's own words.
const TOP_CUTS: [ItemCut; 5] = [ItemCut::Brand, ItemCut::Name, ItemCut::SubItem, ItemCut::Model, ItemCut::Size];
/// How many of each detail Highest discounts shows.
pub const TOPS_EACH: usize = 3;

/// Discount Watch → Highest discounts (the user, 2026-12-03: "which brand, item, sub item,
/// model, size was highest discounted"): under a heading for each detail not kept, its
/// groups with the most discount (or the highest share off), each opening to its items.
fn discount_tops(store: &Store, spec: &ReportSpec) -> ReportView {
    let cuts: Vec<ItemCut> = TOP_CUTS.iter().filter(|c| !spec.kept().iter().any(|k| &k.cut == *c)).cloned().collect();
    let tops = store.discount_tops(spec.from, spec.to, &cuts, spec.only()).unwrap_or_default();
    let mut v = ReportView::default();
    let by = if spec.pct_sort { "the highest share off" } else { "the most rupees off" };
    let lead = match spec.kept_title() {
        Some(kept) => format!("Highest discounts in {kept} {}", spec.label),
        None => format!("Highest discounts {}", spec.label),
    };
    v.set_summary(format!(
        "{lead}: the {TOPS_EACH} of each detail with {by}. Click a detail to see all of them, or a row to see its items. Cancelled bills are left out; returns are not discounts and show in Sales."
    ));
    v.set_h_title("Most discounted".into());
    v.set_h_a("At listed price".into());
    v.set_h_b("Discount".into());
    v.set_h_d("% off".into());
    v.set_h_c("Profit after discount".into());
    let mut head = vec!["Detail", "Group", "Items", "Bills", "At listed price", "Discount", "Discount %", "Sales before GST"];
    if spec.owner {
        head.extend(["Cost of goods", "Profit after discount"]);
    }
    let mut csv = csv_line(&head);
    for (cut, rows) in tops {
        // Groups with no value for the detail ("No sub-item", keyed "p:") say nothing about
        // it, and stitching and services are no items.
        let mut rows: Vec<_> = rows.into_iter().filter(|r| r.discount.0 > 0 && r.items > 0 && !r.key.ends_with(':')).collect();
        // A detail the shop does not use, or with no discount, is left out.
        if rows.is_empty() {
            continue;
        }
        if spec.pct_sort {
            sort_by_share(&mut rows);
        }
        let at = cut.index(&spec.kinds);
        let many = fmt::plural(rows.len() as i64, &cut.name(), &cut.plural());
        let heading = match rows.len() {
            n if n <= TOPS_EACH => format!("{many} with a discount · click to see the whole list"),
            _ => format!("Top {TOPS_EACH} of {many} with a discount · click to see them all"),
        };
        v.groups.push((String::new(), String::new()));
        v.group_cuts.push(at);
        v.rows.push(row(v.groups.len() as i64 - 1, cut.label(), heading, "", "", "", "", "group"));
        for r in rows.iter().take(TOPS_EACH) {
            v.groups.push((r.key.clone(), r.label.clone()));
            v.group_cuts.push(at);
            let id = v.groups.len() as i64 - 1;
            let rate = r.rate_bps();
            let bills = fmt::plural(r.bills, "bill", "bills");
            let sold = if r.is_services() { bills } else { format!("{} on {bills}", amount_of(r.qty, r.metres)) };
            let sub = dots(&[fmt::plural(r.items, "item", "items"), sold, format!("sold for {} before GST", r.taxable.format_inr())]);
            let (tag, kind) = if rate >= 1000 { ("10%+", "warning") } else { ("", "") };
            v.rows.push(ListRow { d: format!("{}%", pct(rate)).into(), ..row(id, r.label.clone(), sub, r.gross.format_inr(), r.discount.format_inr(), r.profit().format_inr(), tag, kind) });
        }
        // The spreadsheet has every group of each detail, not only the top ones.
        for r in &rows {
            let mut cells = vec![cut.label(), r.label.clone(), r.items.to_string(), r.bills.to_string(), r.gross.to_plain(), r.discount.to_plain(), pct(r.rate_bps()), r.taxable.to_plain()];
            if spec.owner {
                cells.extend([r.cost.to_plain(), r.profit().to_plain()]);
            }
            csv.push_str(&csv_line(&cells.iter().map(String::as_str).collect::<Vec<_>>()));
        }
    }
    v.csv = Some(csv);
    v
}

/// Reports → Purchases (the user, 2026-12-03: purchase reports like the sales ones): by
/// vendor, what you bought, or every vendor bill, under the same headline figures.
fn purchases_report(store: &Store, spec: &ReportSpec) -> ReportView {
    let mut v = match spec.purch {
        1 => what_you_bought(store, spec),
        2 => every_vendor_bill(store, spec),
        _ => purchases_by_vendor(store, spec),
    };
    v.kpis = purchase_kpis(store, spec);
    v
}

/// Purchases' headline figures for the days and the details kept: what was bought before
/// GST (with the days before), with GST, and sent back; for the whole shop also what was
/// paid to vendors in these days and what the shop owes them today.
fn purchase_kpis(store: &Store, spec: &ReportSpec) -> Vec<Kpi> {
    let only = spec.only();
    let t = store.purchase_totals(spec.from, spec.to, only.clone()).unwrap_or_default();
    let before = before_span(spec.period, spec.from, spec.to)
        .map(|(b, e, words)| format!("{words} {}", headline(store.purchase_totals(b, e, only.clone()).map(|x| x.taxable).unwrap_or_default())))
        .unwrap_or_default();
    let goods = format!("{} on {}", pieces_and_metres(t.pieces, t.metres), fmt::plural(t.bills, "bill", "bills"));
    let mut k = vec![kpi("Bought, before GST", headline(t.taxable), dots(&[goods, before]))];
    let charges = store.company().map(|c| c.scheme.charges_gst()).unwrap_or(true);
    let gst = if t.tax.is_zero() {
        "no GST on these bills".to_string()
    } else if charges {
        format!("GST {} to claim back", headline(t.tax))
    } else {
        format!("GST {} is part of the cost", headline(t.tax))
    };
    k.push(kpi("With GST", headline(t.total), gst));
    let back = if t.returned.is_zero() { "nothing sent back".to_string() } else { format!("{}, already taken off", pieces_and_metres(t.pieces_back, t.metres_back)) };
    k.push(kpi("Sent back to vendors", headline(t.returned), back));
    if spec.kept().is_empty() {
        let paid: Paise = store.purchases_by_vendor(spec.from, spec.to).unwrap_or_default().iter().map(|r| r.paid).sum();
        k.push(kpi("Paid to vendors", headline(paid), "in these days"));
        let owe: Paise = store.dues_ageing(true, today()).unwrap_or_default().iter().map(|r| r.total).sum();
        k.push(kpi("You owe vendors", headline(owe), format!("today, {}", display_date(today()))));
    }
    k
}

/// Purchases → What you bought (PRD §19.1, §19.5): each item, each size and colour, or each
/// group of a product detail, or one group's items, biggest value first, less goods sent
/// back.
fn what_you_bought(store: &Store, spec: &ReportSpec) -> ReportView {
    let cut = spec.item_cut();
    let rows = store.purchases_by_detail(spec.from, spec.to, cut.clone(), spec.only()).unwrap_or_default();
    let taxable: Paise = rows.iter().map(|r| r.taxable).sum();
    let mut v = ReportView::default();
    let open = if spec.shows_groups() { format!(" Click {} to see its items.", crate::lists::a_or_an(&cut.name())) } else { String::new() };
    // The old program's vendor bills have no items.
    let old: i64 = store.old_purchases_by_vendor(spec.from, spec.to).map(|o| o.iter().map(|r| r.bills).sum()).unwrap_or(0);
    let old = if old > 0 { format!(" The old program's {} are not here, as they have no items; By vendor shows them.", fmt::plural(old, "vendor bill", "vendor bills")) } else { String::new() };
    v.set_summary(format!(
        "{}, biggest first: {} before GST, less goods sent back. Vendor bills count by the vendor's bill date, goods sent back by the day they went back.{old}{open}",
        cut_lead(spec),
        taxable.format_inr()
    ));
    v.set_h_title(cut_heading(&cut, false));
    v.set_h_a("Bought".into());
    v.set_h_b("Value before GST".into());
    v.set_h_d("Average cost".into());
    v.set_h_c("Total with GST".into());
    let qty = |q: Qty, metres: bool| if metres { format!("{q} m") } else { q.to_string() };
    let mut groups = Vec::new();
    v.rows = rows
        .iter()
        .map(|r| {
            let items = if cut.is_group() && r.items > 0 { fmt::plural(r.items, "item", "items") } else { String::new() };
            let from = format!("from {} · {}", fmt::plural(r.vendors, "vendor", "vendors"), fmt::plural(r.bills, "bill", "bills"));
            let back = if r.sent_back.is_zero() { String::new() } else { format!("{} sent back", qty(r.sent_back, r.metres)) };
            let title = if cut.is_group() { r.name.clone() } else { fmt::item_name(&r.name, &r.brand) };
            let id = group_id(spec, &mut groups, &r.key, &r.name, r.items);
            let average = if r.kept().is_positive() { r.average_cost().format_inr() } else { "–".into() };
            ListRow { d: average.into(), ..row(id, title, dots(&[r.detail.clone(), items, from, back]), qty(r.kept(), r.metres), r.taxable.format_inr(), r.total.format_inr(), "", "") }
        })
        .collect();
    v.groups = groups;
    let mut head = cut_columns(spec);
    head.extend(["Unit", "Bought", "Sent back", "Kept", "Value before GST", "GST", "Total with GST", "Value sent back", "Average cost", "Bills", "Vendors"].map(String::from));
    let mut csv = csv_line(&head.iter().map(String::as_str).collect::<Vec<_>>());
    for r in &rows {
        let mut cells = cut_cells(spec, &r.name, &r.brand, &r.detail, r.items);
        let unit = if r.metres { "metres" } else { "pieces" };
        cells.extend([unit.to_string(), r.bought.to_string(), r.sent_back.to_string(), r.kept().to_string(), r.taxable.to_plain(), r.tax.to_plain(), r.total.to_plain(), r.returned.to_plain(), r.average_cost().to_plain(), r.bills.to_string(), r.vendors.to_string()]);
        csv.push_str(&csv_line(&cells.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    v.csv = Some(csv);
    v
}

/// Purchases → Every vendor bill (PRD §19.1): each posted vendor bill by the vendor's bill
/// date, and each lot of goods sent back, newest first; a bill opens in its window.
fn every_vendor_bill(store: &Store, spec: &ReportSpec) -> ReportView {
    let rows = store.vendor_bill_list(spec.from, spec.to).unwrap_or_default();
    let bills = rows.iter().filter(|r| !r.sent_back).count() as i64;
    let back = rows.len() as i64 - bills;
    let mut v = ReportView::default();
    let back_words = if back > 0 { format!(" and {}", fmt::plural(back, "lot of goods sent back", "lots of goods sent back")) } else { String::new() };
    v.set_summary(format!("Every vendor bill {}: {}{back_words}, newest first, by the vendor's bill date. Click a bill to see it with its photo.", spec.label, fmt::plural(bills, "bill", "bills")));
    v.set_h_title("Vendor".into());
    v.set_h_a("Bill date".into());
    v.set_h_b("Value before GST".into());
    v.set_h_d("GST".into());
    v.set_h_c("Total".into());
    v.opens = true;
    v.rows = rows
        .iter()
        .map(|r| {
            let goods = pieces_and_metres(r.pieces, r.metres);
            let (id, sub, tag, kind, sign) = if r.sent_back {
                (-1, dots(&[format!("Sent back, {}", r.number), goods]), "Sent back", "info", "−")
            } else {
                let number = if r.number.is_empty() { String::new() } else { format!("Bill no. {}", r.number) };
                let came = if r.received.is_empty() || r.received == r.date { String::new() } else { format!("came in {}", fmt::date_text(&r.received)) };
                (r.id, dots(&[number, goods, came]), "", "", "")
            };
            let amount = |p: Paise| format!("{sign}{}", p.format_inr());
            ListRow { d: amount(r.tax).into(), ..row(id, r.vendor.clone(), sub, fmt::date_text(&r.date), amount(r.taxable), amount(r.total), tag, kind) }
        })
        .collect();
    let mut csv = csv_line(&["Bill date", "Came in", "Vendor", "What", "Number", "Pieces", "Metres", "Value before GST", "GST", "Total"]);
    for r in &rows {
        let neg = |p: Paise| if r.sent_back { Paise(-p.0).to_plain() } else { p.to_plain() };
        let cells = [r.date.clone(), r.received.clone(), r.vendor.clone(), if r.sent_back { "Sent back" } else { "Bill" }.to_string(), r.number.clone(), r.pieces.to_string(), r.metres.to_string(), neg(r.taxable), neg(r.tax), neg(r.total)];
        csv.push_str(&csv_line(&cells.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    v.csv = Some(csv);
    v
}

/// How a stock report names its subject before its numbers: the report and its cut, or the
/// opened group ("Brand Biba").
fn stock_lead(spec: &ReportSpec) -> String {
    match spec.kept_title() {
        Some(kept) => kept,
        None => cut_title(spec),
    }
}

/// The line under a stock row's name: a size and colour's details, or how many items a group
/// holds, with the extras given.
fn stock_sub(cut: &ItemCut, size: &str, colour: &str, sku: &str, items: i64, extra: &[String]) -> String {
    let mut parts: Vec<String> = Vec::new();
    if *cut == ItemCut::Variant {
        parts.extend([size, colour, sku].into_iter().map(str::to_string));
    } else if cut.is_group() {
        parts.push(fmt::plural(items, "item", "items"));
    }
    parts.extend(extra.iter().cloned());
    parts.into_iter().filter(|x| !x.trim().is_empty()).collect::<Vec<_>>().join(" · ")
}

/// Reports → Stock → On hand (PRD §19.5): every size and colour now, each item, or each
/// group, or one group's items; only those running low when asked.
fn stock_on_hand(store: &Store, spec: &ReportSpec) -> ReportView {
    let cut = spec.item_cut();
    let each = cut == ItemCut::Variant;
    let rows = store.stock_on_hand(cut.clone(), spec.only(), spec.low_only).unwrap_or_default();
    let of = |metres: bool| rows.iter().filter(|r| r.metres == metres).map(|r| r.qty).sum::<Qty>();
    let value: Paise = rows.iter().map(|r| r.value).sum();
    let at_price: Paise = rows.iter().map(|r| r.at_price).sum();
    let (stock, books) = store.stock_reconciles().unwrap_or_default();
    let check = match spec.kept_title() {
        Some(_) => "",
        None if stock == books => " Matches the accounts.",
        None => " Does not match the accounts – tell whoever supports the app.",
    };
    let order = if cut.is_group() { " Biggest value first." } else { "" };
    let open = if spec.shows_groups() { format!(" Click {} to see its items.", crate::lists::a_or_an(&cut.name())) } else { String::new() };
    let mut v = ReportView::default();
    v.set_summary(format!(
        "{}: {} worth {} at cost, {} at selling prices.{check}{order}{open}",
        stock_lead(spec),
        pieces_and_metres(of(false), of(true)),
        value.format_inr(),
        at_price.format_inr()
    ));
    v.set_h_title(cut_heading(&cut, false));
    v.set_h_a("In stock".into());
    v.set_h_b(if each { "Price" } else { "At selling price" }.into());
    v.set_h_c("Value at cost".into());
    let title = |r: &retail_store::reports::StockLine| if cut.is_group() { r.name.clone() } else { fmt::item_name(&r.name, &r.brand) };
    let qty = |q: Qty, metres: bool| if metres { format!("{q} m") } else { q.to_string() };
    v.looks = rows.iter().filter_map(|r| crate::explain::stock_row(&crate::explain::named(&title(r), &[&r.size, &r.colour]), r.qty, r.value, r.metres)).collect();
    let mut groups = Vec::new();
    v.rows = rows
        .iter()
        .map(|r| {
            let avg = if each || !r.qty.is_positive() { String::new() } else { format!("average cost {}", r.average_cost().format_inr()) };
            let sub = stock_sub(&cut, &r.size, &r.colour, &r.sku, r.items, &[avg]);
            let id = if spec.shows_groups() { group_id(spec, &mut groups, &r.key, &r.name, r.items) } else { r.id };
            row(id, title(r), sub, qty(r.qty, r.metres), if each { r.price.format_inr() } else { r.at_price.format_inr() }, r.value.format_inr(), "", "")
        })
        .collect();
    v.groups = groups;
    let mut head = cut_columns(spec);
    if each {
        head.push("Code".into());
    }
    head.extend(["Unit", "In stock"].map(String::from));
    if each {
        head.push("Selling price".into());
    }
    head.extend(["Value at cost", "At selling price"].map(String::from));
    let mut csv = csv_line(&head.iter().map(String::as_str).collect::<Vec<_>>());
    for r in &rows {
        let mut cells = cut_cells(spec, &r.name, &r.brand, &format!("{} {}", r.size, r.colour).trim().to_string(), r.items);
        if each {
            cells.push(r.sku.clone());
        }
        cells.extend([if r.metres { "metres" } else { "pieces" }.to_string(), r.qty.to_string()]);
        if each {
            cells.push(r.price.to_plain());
        }
        cells.extend([r.value.to_plain(), r.at_price.to_plain()]);
        csv.push_str(&csv_line(&cells.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    v.csv = Some(csv);
    v
}

/// Reports → Stock → Slow stock (PRD §19.3, §19.5): sizes and colours with no sale in the days
/// chosen, each judged on its own, then shown as they are, by item, or by group, biggest
/// value first.
fn slow_stock(store: &Store, spec: &ReportSpec) -> ReportView {
    let days = slow_days(spec.slow);
    let t = today();
    let cut = spec.item_cut();
    let each = cut == ItemCut::Variant;
    let list = store.slow_stock_by(t, days, cut.clone(), spec.only()).unwrap_or_default();
    // How many items: the sizes and colours when listed, otherwise the products behind the rows.
    let items = if each { list.len() } else { store.slow_stock_by(t, days, ItemCut::Item, spec.only()).map(|l| l.len()).unwrap_or_default() };
    let (all, _) = store.stock_reconciles().unwrap_or_default();
    let value: Paise = list.iter().map(|i| i.value).sum();
    let of = |metres: bool| list.iter().filter(|i| i.metres == metres).map(|i| i.qty).sum::<Qty>();
    let lead = match spec.kept_title() {
        Some(kept) => format!("{kept}: "),
        None => String::new(),
    };
    let mut v = ReportView::default();
    v.set_summary(if list.is_empty() {
        match spec.kept_title() {
            Some(_) => format!("{lead}nothing has gone {days} days without a sale."),
            None => format!("Nothing has gone {days} days without a sale. Items that came in during the last {days} days are not counted yet."),
        }
    } else {
        let share = if all.0 > 0 { format!(", {}% of all stock at cost", pct((value.0 as i128 * 10_000 / all.0 as i128) as i64)) } else { String::new() };
        let open = if spec.shows_groups() { format!(" Click {} to see its items.", crate::lists::a_or_an(&cut.name())) } else { String::new() };
        format!(
            "{lead}{} in the shop for at least {days} days with no sale in the last {days} days: {} worth {} at cost{share}. Biggest value first. Consider a clearance price, a combo, or sending them back to the vendor.{open}",
            fmt::plural(items as i64, "item", "items"),
            pieces_and_metres(of(false), of(true)),
            value.format_inr()
        )
    });
    v.set_h_title(cut_heading(&cut, false));
    v.set_h_a("In stock".into());
    v.set_h_b("Last sold".into());
    v.set_h_c("Value at cost".into());
    let title = |i: &retail_store::reports::SlowItem| if cut.is_group() { i.name.clone() } else { fmt::item_name(&i.name, &i.brand) };
    v.looks = list.iter().filter_map(|i| crate::explain::stock_row(&crate::explain::named(&title(i), &[&i.size, &i.color]), i.qty, i.value, i.metres)).collect();
    let ago = |n: i64| if n == 1 { "1 day ago".to_string() } else { format!("{n} days ago") };
    let days_since = |d: &Option<String>| d.as_deref().and_then(|x| retail_store::clock::parse_date(x).ok()).map(|x| (t - x).whole_days());
    let mut groups = Vec::new();
    v.rows = list
        .iter()
        .map(|i| {
            let bought = match (&i.last_in, days_since(&i.last_in)) {
                (Some(d), Some(n)) => format!("last bought {} ({})", fmt::date_text(d), ago(n)),
                _ => String::new(),
            };
            let stopped = if i.on_sale { String::new() } else { "not on sale".to_string() };
            let sub = stock_sub(&cut, &i.size, &i.color, &i.sku, i.items, &[bought, stopped]);
            let sold = match days_since(&i.last_sold) {
                Some(n) => ago(n),
                None => "Never".to_string(),
            };
            let qty = if i.metres { format!("{} m", i.qty) } else { i.qty.to_string() };
            let id = if spec.shows_groups() { group_id(spec, &mut groups, &i.key, &i.name, i.items) } else { i.id };
            row(id, title(i), sub, qty, sold, i.value.format_inr(), "", "")
        })
        .collect();
    v.groups = groups;
    let mut head = cut_columns(spec);
    if each {
        head.push("Code".into());
    }
    head.extend(["Unit", "In stock", "Last sold", "Last bought", "Value at cost", "On sale"].map(String::from));
    let mut csv = csv_line(&head.iter().map(String::as_str).collect::<Vec<_>>());
    for i in &list {
        let mut cells = cut_cells(spec, &i.name, &i.brand, &format!("{} {}", i.size, i.color).trim().to_string(), i.items);
        if each {
            cells.push(i.sku.clone());
        }
        let on_sale = if i.on_sale { "yes" } else { "no" };
        cells.extend([if i.metres { "metres" } else { "pieces" }.to_string(), i.qty.to_string(), i.last_sold.clone().unwrap_or_default(), i.last_in.clone().unwrap_or_default(), i.value.to_plain(), on_sale.to_string()]);
        csv.push_str(&csv_line(&cells.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    v.csv = Some(csv);
    v
}

/// Reports → Stock → Value on a date (PRD §19.2, §19.5): stock at cost at the end of a day,
/// by section at first, by any product detail, or one group's items, with the total. Print
/// and the spreadsheet list every size and colour under its group.
fn value_on_a_date(store: &Store, spec: &ReportSpec) -> ReportView {
    let day = spec.as_of;
    let cut = spec.item_cut();
    let val = store.stock_valuation_by(day, cut.clone(), spec.only()).unwrap_or_default();
    let mut v = ReportView::default();
    let order = if cut.is_group() && !val.lines.is_empty() { " Biggest value first." } else { "" };
    let open = if spec.shows_groups() && !val.lines.is_empty() { format!(" Click {} to see its items.", crate::lists::a_or_an(&cut.name())) } else { String::new() };
    v.summary = format!("{}{order}{open}", valuation_lead(spec, &val));
    v.set_h_title(cut_heading(&cut, false));
    v.set_h_a("Quantity".into());
    v.set_h_b("Average cost".into());
    v.set_h_c("Value at cost".into());
    let title = |l: &retail_store::reports::StockLine| if cut.is_group() { l.name.clone() } else { fmt::item_name(&l.name, &l.brand) };
    v.looks = val.lines.iter().filter_map(|l| crate::explain::stock_row(&crate::explain::named(&title(l), &[&l.size, &l.colour]), l.qty, l.value, l.metres)).collect();
    let mut groups = Vec::new();
    v.rows = val
        .lines
        .iter()
        .map(|l| {
            let unit = if l.metres { "in metres".to_string() } else { String::new() };
            let sub = stock_sub(&cut, &l.size, &l.colour, &l.sku, l.items, &[unit]);
            let (tag, kind) = if l.qty.0 < 0 { ("Below zero", "danger") } else { ("", "") };
            let id = group_id(spec, &mut groups, &l.key, &l.name, l.items);
            row(id, title(l), sub, l.qty.to_string(), l.average_cost().format_inr(), l.value.format_inr(), tag, kind)
        })
        .collect();
    v.groups = groups;
    if !val.rows.is_empty() {
        let (name, value) = valuation_total(spec, &val);
        let check = if val.matches_books() { "matches the books" } else { "does not match the books" };
        let sub = if !spec.kept().is_empty() { format!("At cost, end of {}", display_date(day)) } else { format!("At cost, end of {} · {check}", display_date(day)) };
        v.rows.push(row(-1, name, sub, "", "", value.format_inr(), "", "group"));
    }
    v.csv = Some(valuation_csv(spec, &val));
    v
}

/// The stock valuation as a spreadsheet: every size and colour with its group in its own
/// column when grouped, otherwise the rows on screen; the total last.
fn valuation_csv(spec: &ReportSpec, v: &retail_store::reports::StockValuation) -> String {
    let grouped = valuation_grouped(spec);
    let mut head: Vec<String> = Vec::new();
    if grouped {
        head.push(cut_heading(&spec.kept().last().map_or(spec.item_cut(), |k| k.cut.clone()), false));
    }
    head.extend(["Item", "Brand"].map(String::from));
    let sizes = grouped || spec.item_cut() == ItemCut::Variant;
    if sizes {
        head.extend(["Size and colour", "Code"].map(String::from));
    }
    head.extend(["Unit", "Quantity", "Average cost", "Value at cost"].map(String::from));
    let mut csv = csv_line(&head.iter().map(String::as_str).collect::<Vec<_>>());
    let unit = |metres: bool| if metres { "metres" } else { "pieces" }.to_string();
    let mut push = |cells: Vec<String>| csv.push_str(&csv_line(&cells.iter().map(String::as_str).collect::<Vec<_>>()));
    if grouped {
        for r in &v.rows {
            push(vec![r.group.clone(), r.name.clone(), r.brand.clone(), format!("{} {}", r.size, r.color).trim().to_string(), r.sku.clone(), unit(r.metres), r.qty.to_string(), r.average_cost().to_plain(), r.value.to_plain()]);
        }
    } else {
        for l in &v.lines {
            let mut cells = vec![l.name.clone(), l.brand.clone()];
            if sizes {
                cells.extend([format!("{} {}", l.size, l.colour).trim().to_string(), l.sku.clone()]);
            }
            cells.extend([unit(l.metres), l.qty.to_string(), l.average_cost().to_plain(), l.value.to_plain()]);
            push(cells);
        }
    }
    if !v.rows.is_empty() {
        let (name, value) = valuation_total(spec, v);
        let mut cells = vec![String::new(); head.len()];
        cells[0] = name;
        cells[head.len() - 1] = value.to_plain();
        push(cells);
    }
    csv
}

fn export_report(ctx: &Shared) {
    let spec = screen_spec(ctx);
    if let Err(e) = screen_date_problem(ctx, &spec) {
        return ctx.toast(e, "danger");
    }
    let csv = report_csv(&build_report(&ctx.store.borrow(), &spec));
    let dir = crate::gst_files::reports_dir();
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join(format!("{}.csv", report_file_stem(&spec)));
    match std::fs::write(&file, csv) {
        Ok(()) => {
            let _ = paths::open_external(&dir.display().to_string());
            ctx.toast(format!("Saved {}", file.display()), "success");
        }
        Err(e) => ctx.toast(format!("Could not save: {e}"), "danger"),
    }
}

// ---------- Backup ----------

/// The main backup folder, for the demo's scenes.
pub fn demo_backup_dir(ctx: &Shared) -> PathBuf {
    backup_dir(ctx)
}

fn backup_dir(ctx: &Shared) -> PathBuf {
    let dir = ctx.store.borrow().company().map(|c| c.backup_dir).unwrap_or_default();
    if dir.trim().is_empty() { paths::default_backup_dir() } else { PathBuf::from(dir) }
}

pub fn refresh_backup(ctx: &Shared) {
    crate::cloud::refresh(ctx);
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let (note, stale) = crate::home::backup_state(ctx);
    a.set_b_status(note.into());
    a.set_b_ok(!stale);
    // The vendor bills' photos and PDFs live in the shop's data, so every backup carries them.
    let (files, bytes) = ctx.store.borrow().bill_files_total().unwrap_or((0, 0));
    a.set_b_files(match files {
        0 => "".into(),
        1 => format!("It carries the photo of a vendor bill too ({}).", retail_store::bill_files::size_text(bytes)).into(),
        n => format!("It carries the {n} photos and PDFs of vendor bills too ({}).", retail_store::bill_files::size_text(bytes)).into(),
    });
    a.set_b_dir(backup_dir(ctx).display().to_string().into());
    let (second, note, ok) = second_backup_state(ctx);
    a.set_b_second_dir(second.map(|d| d.display().to_string()).unwrap_or_default().into());
    a.set_b_second_note(note.into());
    a.set_b_second_ok(ok);
    let list = ctx.store.borrow().backups(20).unwrap_or_default();
    a.set_b_history(fmt::model(
        list.into_iter()
            .map(|b| {
                let kind = match b.kind.as_str() {
                    "first" => "First backup",
                    "automatic" => "Automatic",
                    _ => "Made by hand",
                };
                let (tag, k) = if b.verified { ("Checked", "success") } else { ("Failed", "danger") };
                let place = if b.cloud { " · locked copy in the cloud folder" } else if b.second { " · copy in the second folder" } else { "" };
                row(0, format!("{kind} · {} {}{place}", fmt::date_text(b.at.get(..10).unwrap_or("")), b.at.get(11..16).unwrap_or("")), if b.error.is_empty() { b.path } else { b.error }, format!("{:.1} MB", b.size_bytes as f64 / 1_048_576.0), "", "", tag, k)
            })
            .collect(),
    ));
}

/// The second backup folder, what the Backup page says about it, and whether all is well:
/// a copy there no older than a week after the main folder's last backup.
pub fn second_backup_state(ctx: &Shared) -> (Option<PathBuf>, String, bool) {
    let store = ctx.store.borrow();
    let Some(dir) = store.second_backup_dir().ok().flatten() else {
        return (None, "A pen drive kept at home, so a broken or stolen computer does not take the backups with it. Every backup is copied there too and checked.".into(), true);
    };
    let last = store.last_second_backup().ok().flatten();
    let main = store.last_verified_backup().ok().flatten();
    let day = |at: &str| retail_store::clock::parse_date(at.get(..10).unwrap_or("")).ok();
    let when = |at: &str| {
        let d = at.get(..10).unwrap_or("");
        if d == fmt_date(today()) { format!("today at {}", at.get(11..16).unwrap_or("")) } else { fmt::date_text(d) }
    };
    match (last, main) {
        (None, Some(_)) => (Some(dir), "No copy there yet. Plug in the pen drive, or check the folder is there, and press Back up now.".into(), false),
        (None, None) => (Some(dir), "Every backup is copied here too and checked.".into(), true),
        (Some(l), m) => {
            let behind = match (day(&l.at), m.as_ref().and_then(|m| day(&m.at))) {
                (Some(a), Some(b)) => (b - a).whole_days() > 7,
                _ => false,
            };
            if behind {
                (Some(dir), format!("The last copy there is from {}. Plug in the pen drive, or check the folder is there, and press Back up now.", when(&l.at)), false)
            } else {
                (Some(dir), format!("Last copy there {}, checked.", when(&l.at)), true)
            }
        }
    }
}

pub fn backup_now(ctx: &Shared, kind: &str) -> bool {
    backup_now_with(ctx, kind, Some(crate::cloud::When::Background))
}

/// A backup, its copy in the second folder, and, when `cloud` says how, its locked copy in the
/// cloud folder (none for the copy made just before a restore).
fn backup_now_with(ctx: &Shared, kind: &str, cloud: Option<crate::cloud::When>) -> bool {
    let dir = backup_dir(ctx);
    let r = ctx.store.borrow_mut().backup_now(&dir, kind);
    match r {
        Ok(b) if b.verified => {
            // A copy in the second folder too; a pen drive that is not plugged in does not
            // make the backup fail, but a backup made by hand says so.
            let second = ctx.store.borrow().second_backup_dir().ok().flatten();
            if let Some(second) = second {
                let copy = ctx.store.borrow_mut().copy_backup(&b, &second);
                match copy {
                    Ok(c) if !c.verified && kind == "manual" => ctx.toast(format!("Backup made, but the copy in the second folder failed: {}", c.error), "warning"),
                    Err(e) if kind == "manual" => ctx.toast(format!("Backup made, but the copy in the second folder failed: {e}"), "warning"),
                    _ => {}
                }
            }
            if kind == "automatic" {
                let _ = ctx.store.borrow().prune_automatic_backups(30);
            }
            if let Some(when) = cloud {
                crate::cloud::copy_after(ctx, &b, kind == "manual", when);
            }
            true
        }
        Ok(b) => {
            ctx.toast(format!("Backup could not be checked: {}", b.error), "danger");
            false
        }
        Err(e) => {
            ctx.toast(format!("Backup failed: {e}. Check the backup folder in Backup."), "danger");
            false
        }
    }
}

/// Every 10 minutes: one automatic backup a day after 9 PM, or any time on Sunday
/// (PRD rev 0.x "automatic verified daily backup"), if today has no verified backup yet.
fn start_auto_backup(ctx: &Shared) {
    let c = ctx.clone();
    ctx.background.start(slint::TimerMode::Repeated, Duration::from_secs(600), move || {
        if !c.store.borrow().is_setup().unwrap_or(false) {
            return;
        }
        let now = now_string();
        let hour: u32 = now.get(11..13).and_then(|h| h.parse().ok()).unwrap_or(0);
        let sunday = today().weekday() == time::Weekday::Sunday;
        if hour < 21 && !sunday {
            return;
        }
        let done_today = c.store.borrow().last_verified_backup().ok().flatten().is_some_and(|b| b.at.starts_with(&fmt_date(today())));
        if !done_today && backup_now(&c, "automatic") {
            crate::home::refresh_badges(&c);
        }
    });
}

/// When the window is closed: make today's backup if there isn't one yet, so a shop that
/// closes before the evening backup time is still protected.
pub fn backup_on_close(ctx: &Shared) {
    if !ctx.store.borrow().is_setup().unwrap_or(false) {
        return;
    }
    let done_today = ctx.store.borrow().last_verified_backup().ok().flatten().is_some_and(|b| b.at.starts_with(&fmt_date(today())));
    if !done_today {
        backup_now_with(ctx, "automatic", Some(crate::cloud::When::Now));
    }
    crate::cloud::wait_on_close(ctx);
}

/// Sets or removes the second backup folder; setting it makes a backup in both folders
/// straight away, so the owner sees it works.
pub fn set_second_dir(ctx: &Shared, dir: Option<PathBuf>) {
    let Some(owner) = ctx.user().filter(|u| u.is_owner()) else { return ctx.toast("Only the owner can change this", "danger") };
    let r = ctx.store.borrow_mut().set_second_backup_dir(&owner, dir.as_deref());
    match r {
        Ok(()) if dir.is_some() => {
            if backup_now(ctx, "manual") {
                let ok = ctx.store.borrow().last_second_backup().ok().flatten().is_some_and(|b| b.path.starts_with(&dir.as_ref().map(|d| d.display().to_string()).unwrap_or_default()));
                if ok {
                    ctx.toast("Second backup folder set. A backup was made and checked in both folders.", "success");
                }
            }
        }
        Ok(()) => ctx.toast("Second backup folder removed. Backups go only to the main folder now.", "success"),
        Err(e) => ctx.error(&e),
    }
    refresh_backup(ctx);
    crate::home::refresh_badges(ctx);
}

thread_local! {
    /// The backup file the restore window offers: the file chosen, or a locked copy opened.
    static RESTORE_FILE: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Shows the restore window for `file`, named as `shown` (a locked copy is opened into another
/// file first, but the window names the copy chosen).
pub fn offer_restore(ctx: &Shared, file: PathBuf, shown: String) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    a.set_restore_file(shown.into());
    a.set_restore_error(match verify_backup(&file) {
        Ok(()) => "".into(),
        Err(e) => format!("This file is not a usable backup: {e}").into(),
    });
    RESTORE_FILE.with(|p| *p.borrow_mut() = Some(file));
    a.set_restore_open(true);
}

fn restore(ctx: &Shared, file: PathBuf) -> Result<(), String> {
    verify_backup(&file).map_err(|e| format!("This file is not a usable backup: {e}"))?;
    if let Ok(retail_store::startup::DataState::Newer { .. }) = retail_store::startup::inspect(&file) {
        return Err("This backup was made by a newer version of Local Retail, so this copy cannot restore it. Install the newer version first".into());
    }
    let db = ctx.store.borrow().path().map(|p| p.to_path_buf()).ok_or("No database file is open")?;
    // Safety copy of what is there now.
    if !backup_now_with(ctx, "manual", None) {
        return Err("Could not save a copy of the current data first, so nothing was changed".into());
    }
    let placeholder = Store::open_in_memory().map_err(|e| e.to_string())?;
    let old = std::mem::replace(&mut *ctx.store.borrow_mut(), placeholder);
    drop(old);
    for ext in ["sqlite3-wal", "sqlite3-shm"] {
        let _ = std::fs::remove_file(db.with_extension(ext));
    }
    let copied = std::fs::copy(&file, &db).map_err(|e| format!("Could not copy the backup: {e}"));
    let reopened = Store::open(&db).map_err(|e| format!("Could not open the restored data: {e}"))?;
    *ctx.store.borrow_mut() = reopened;
    copied.map(|_| ())
}

// ---------- Settings ----------

/// The printer menus' choices: the system's default printer, then the printers found, then
/// any printer already chosen that was not found (switched off, or not looked for yet), so a
/// choice never changes by itself.
fn printer_options(found: &[String], chosen: &[String]) -> Vec<String> {
    let mut v = vec!["System default printer".to_string()];
    for p in found.iter().chain(chosen) {
        if !p.is_empty() && !v.contains(p) {
            v.push(p.clone());
        }
    }
    v
}

/// How tags go to the sticker printer as the Printers page shows it, saved or not: `None`
/// through the driver. To line up on every sticker the printer needs the design's gap down the
/// roll; without one, says what to change.
fn shown_tags_feed(ctx: &Shared, a: &Admin) -> Result<Option<Feed>, &'static str> {
    if a.get_p_tags_mode() != 1 {
        return Ok(None);
    }
    if !a.get_p_tags_gaps() {
        return Ok(Some(Feed::Steps));
    }
    if ctx.store.borrow().tag_layout().is_ok_and(|l| l.gap_down == 0) {
        return Err("The sticker design has no gap down the roll, so the printer cannot line up on every sticker. Type the gap in Change…, or untick Line up on every sticker.");
    }
    Ok(Some(Feed::Gaps { learn: true }))
}

/// The printer at `i` in the menus shown; empty for the system's default.
fn shown_printer(a: &Admin, i: i32) -> String {
    if i <= 0 { String::new() } else { a.get_printers().row_data(i as usize).map(|s| s.to_string()).unwrap_or_default() }
}

/// Fills the printer menus with `opts`, each menu on its printer.
fn set_printer_menus(a: &Admin, opts: Vec<String>, chosen: &[String; 3]) {
    let at = |name: &str| if name.is_empty() { 0 } else { opts.iter().position(|o| o == name).unwrap_or(0) as i32 };
    let (a4, thermal, tags) = (at(&chosen[0]), at(&chosen[1]), at(&chosen[2]));
    a.set_printers(fmt::strings(opts));
    a.set_p_a4(a4);
    a.set_p_thermal(thermal);
    a.set_p_tags(tags);
}

thread_local! {
    /// The owner pressed Look for printers again: the look's end says what it found.
    static PRINTERS_ASKED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Asks the computer for its printers in the background; Settings stays usable meanwhile, and
/// the menus take what was found when it answers.
fn look_for_printers(ctx: &Shared, by_hand: bool) {
    let ui = ctx.ui();
    if by_hand {
        PRINTERS_ASKED.with(|p| p.set(true));
    }
    ui.global::<Admin>().set_printers_looking(true);
    crate::print::look_for_printers(|found| crate::ctx::later(move |c| show_printers(c, found)));
}

/// What a look for printers found goes into the menus, each keeping the printer it is on
/// (even one changed but not saved yet).
fn show_printers(ctx: &Shared, found: Option<Vec<String>>) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    a.set_printers_looking(false);
    let asked = PRINTERS_ASKED.with(|p| p.replace(false));
    let Some(found) = found else {
        if asked {
            settings_message(ctx, "The computer did not say which printers it has. Check the printers in the computer's settings, then look again.", "danger");
        }
        return;
    };
    let chosen = [shown_printer(&a, a.get_p_a4()), shown_printer(&a, a.get_p_thermal()), shown_printer(&a, a.get_p_tags())];
    set_printer_menus(&a, printer_options(&found, &chosen), &chosen);
    if asked {
        match found.len() {
            0 => settings_message(ctx, "No printers found. Install the printer in the computer's settings, then look again.", "warning"),
            n => settings_message(ctx, &format!("Found {}: {}.", fmt::plural(n as i64, "printer", "printers"), found.join(", ")), "success"),
        }
    }
}

fn scheme_index(s: retail_domain::gst::GstScheme) -> i32 {
    match s {
        retail_domain::gst::GstScheme::Regular => 0,
        retail_domain::gst::GstScheme::Composition => 1,
        retail_domain::gst::GstScheme::Unregistered => 2,
    }
}

fn scheme_of(i: i32) -> retail_domain::gst::GstScheme {
    match i {
        1 => retail_domain::gst::GstScheme::Composition,
        2 => retail_domain::gst::GstScheme::Unregistered,
        _ => retail_domain::gst::GstScheme::Regular,
    }
}

/// What new bills print about returns, in words.
fn policy_words(return_days: i64, exchange_days: i64) -> String {
    let days = |n: i64| fmt::plural(n, "day", "days");
    if return_days == 0 {
        format!("New bills: no returns; exchange within {} of the bill.", days(exchange_days))
    } else {
        format!("New bills: refund within {}, exchange within {} of the bill.", days(return_days), days(exchange_days))
    }
}

pub(crate) fn refresh_settings(ctx: &Shared) {
    crate::old_records::refresh(ctx);
    crate::owners::refresh_settings(ctx);
    let ui = ctx.ui();
    if let Ok(c) = ctx.store.borrow().company() {
        let a = ui.global::<Admin>();
        let i = scheme_index(c.scheme);
        a.set_gs_current(i);
        a.set_gs_choice(i);
        a.set_gs_has_gstin(!c.gstin.trim().is_empty());
        a.set_gs_from_start(true);
    }
    let (rd, ed) = ctx.store.borrow().return_policy().unwrap_or((7, 30));
    ui.global::<Admin>().set_refunds(if rd > 0 { 1 } else { 0 });
    ui.global::<Admin>().set_refund_days(if rd > 0 { rd.to_string() } else { "7".to_string() }.into());
    ui.global::<Admin>().set_exchange_days(ed.to_string().into());
    ui.global::<Admin>().set_policy_note(policy_words(rd, ed).into());
    ui.global::<Admin>().set_nb_policy(if ctx.store.borrow().no_bill_policy().ok() == Some(retail_store::nobill::NoBillPolicy::ExchangeOnly) { 1 } else { 0 });
    ui.global::<Admin>().set_cl_usual(ctx.store.borrow().usual_credit_limit().ok().flatten().map(fmt::limit_text).unwrap_or_default().into());
    let a = ui.global::<Admin>();
    let store = ctx.store.borrow();
    // The shop's words for the boxes: empty where it uses the usual name.
    let n = store.box_names();
    let d = retail_store::names::BoxNames::default();
    let own = |v: &str, usual: &str| if v == usual { String::new() } else { v.to_string() };
    a.set_s_name_brand(own(&n.brand, &d.brand).into());
    a.set_s_name_item(own(&n.item, &d.item).into());
    a.set_s_name_sub(own(&n.sub_item, &d.sub_item).into());
    a.set_s_name_model(own(&n.model, &d.model).into());
    if let Ok(c) = store.company() {
        a.set_s_address(c.address.into());
        a.set_s_phone(c.phone.into());
        a.set_s_email(c.email.into());
        a.set_s_footer(c.invoice_footer.into());
    }
    // The printers saved, and those the last look found; a new look starts below.
    let chosen = ["printer.a4", "printer.thermal", "printer.tags"].map(|k| store.setting(k).ok().flatten().unwrap_or_default());
    set_printer_menus(&a, printer_options(&crate::print::printers_found().unwrap_or_default(), &chosen), &chosen);
    a.set_p_width(if store.setting("printer.thermal_width").ok().flatten().as_deref() == Some("58") { 0 } else { 1 });
    a.set_p_thermal_mode(if store.setting("printer.thermal_mode").ok().flatten().as_deref() == Some("escpos") { 1 } else { 0 });
    a.set_p_tags_mode(if store.setting("printer.tags_mode").ok().flatten().as_deref() == Some("tspl") { 1 } else { 0 });
    a.set_p_tags_gaps(store.setting("printer.tags_gaps").ok().flatten().as_deref() == Some("1"));
    let me = ctx.user().map(|u| u.id);
    let first_owner = store.owner().ok().map(|o| o.id);
    a.set_users(fmt::model(
        store
            .people()
            .unwrap_or_default()
            .into_iter()
            .map(|p| {
                let u = &p.user;
                // A cashier's tag says their starting point (Users and Access PRD §6.2).
                let preset = if u.is_owner() || u.is_accountant() { "" } else { store.allowances(u).map(|a| a.preset_name()).unwrap_or("Counter staff") };
                let (tag, kind) = if u.is_owner() && Some(u.id) != first_owner { ("Second owner", "info") } else if u.is_owner() { ("Owner", "info") } else if u.is_accountant() { ("Accountant", "neutral") } else { (preset, "neutral") };
                // Last sign-in, or why not (Users and Access PRD §10).
                let when = |t: &str| {
                    let day = retail_store::clock::parse_date(&t[..10.min(t.len())]).map(retail_store::clock::display_date).unwrap_or_default();
                    format!("{day} at {}", t.get(11..16).unwrap_or(""))
                };
                let sub = if !p.active {
                    "Switched off: the PIN does not work".to_string()
                } else {
                    let last = p.last_sign_in.as_deref().map(|t| format!("Last signed in {}", when(t))).unwrap_or_else(|| "Not signed in yet".into());
                    if p.must_change_pin { format!("{last} · chooses their own PIN at the next sign-in") } else { last }
                };
                let others = !u.is_owner() && Some(u.id) != me;
                // A second owner can be switched off by the first; nobody resets an owner's PIN
                // (each has their recovery code).
                let switchable = others || (u.is_owner() && Some(u.id) != me && Some(u.id) != first_owner);
                row(
                    u.id,
                    u.name.clone(),
                    sub,
                    if others && p.active { "reset" } else { "" },
                    if switchable { if p.active { "Switch off" } else { "Switch on" } } else { "" },
                    if Some(u.id) == me { "me" } else if !u.is_owner() && !u.is_accountant() && p.active { "allow" } else if switchable && !p.active { "remove" } else { "" },
                    tag,
                    if p.active { kind } else { "" },
                )
            })
            .collect(),
    ));
    a.set_tax_rules(fmt::model(
        store
            .tax_rules()
            .unwrap_or_default()
            .into_iter()
            .map(|r| {
                let rate = match r.slab {
                    RateSlab::Flat { rate_bps } => format!("{}%", pct(rate_bps)),
                    RateSlab::PerPieceThreshold { threshold, rate_at_or_below_bps, rate_above_bps } => {
                        format!("{}% up to {}, {}% above", pct(rate_at_or_below_bps), crate::fmt::money_short(threshold), pct(rate_above_bps))
                    }
                };
                row(0, format!("{} · HSN {}", r.name, r.hsn_prefixes.join(", ")), format!("From {}. {}", retail_store::clock::display_date(r.effective_from), r.note), rate, "", "", "", "")
            })
            .collect(),
    ));
    a.set_job_types(fmt::model(store.job_types().unwrap_or_default().into_iter().map(|j| row(j.id, j.name, j.fields.join(", "), crate::fmt::money_short(j.default_charge), "", "", "", "")).collect()));
    a.set_high_contrast(store.setting("ui.high_contrast").ok().flatten().as_deref() == Some("1"));
    a.set_big_text(store.setting("ui.big_text").ok().flatten().as_deref() == Some("1"));
    a.set_zoom(ZOOMS.iter().position(|z| *z == zoom_pct(&store)).unwrap_or(2) as i32);
    a.set_less_motion(store.setting("ui.less_motion").ok().flatten().as_deref() == Some("1"));
    let margin: i64 = store.setting("pricing.min_margin_bps").ok().flatten().and_then(|v| v.parse().ok()).unwrap_or(1_000);
    a.set_min_margin(pct(margin).into());
    drop(store);
    crate::budget::refresh_settings(ctx);
    look_for_printers(ctx, false);
}

pub(crate) fn settings_message(ctx: &Shared, text: &str, kind: &str) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    a.set_s_message(text.into());
    a.set_s_message_kind(kind.into());
}

/// The screen sizes the shop can choose, in per cent of the computer's own (UI/UX foundation
/// §10.3).
const ZOOMS: [u32; 5] = [80, 90, 100, 110, 125];

/// The shop's screen size, in per cent.
fn zoom_pct(store: &retail_store::Store) -> u32 {
    store.setting("ui.zoom").ok().flatten().and_then(|v| v.parse().ok()).filter(|z| ZOOMS.contains(z)).unwrap_or(100)
}

/// Sizes every screen by the shop's Screen size (the user, 2026-12-06): the window is drawn at
/// the computer's own scale times it, so text, spacing, and fixed widths all follow and more
/// fits at a smaller size. `LR_ZOOM=0.8` tries a size in snapshots.
pub fn apply_zoom(ctx: &Shared) {
    let zoom = std::env::var("LR_ZOOM").ok().and_then(|z| z.parse::<f32>().ok()).filter(|z| (0.5..=2.0).contains(z)).unwrap_or(zoom_pct(&ctx.store.borrow()) as f32 / 100.0);
    zoom_window(ctx.ui().as_weak(), zoom, 0);
}

/// Sets the window's scale to the computer's times `zoom`, once the window is on screen (its
/// own scale is known only then): tried again every tenth of a second until it is.
fn zoom_window(weak: slint::Weak<crate::AppWindow>, zoom: f32, tries: u32) {
    use slint::winit_030::WinitWindowAccessor;
    let Some(ui) = weak.upgrade() else { return };
    let window = ui.window();
    let Some(system) = window.with_winit_window(|w| w.scale_factor() as f32) else {
        if tries < 100 {
            slint::Timer::single_shot(Duration::from_millis(100), move || zoom_window(weak, zoom, tries + 1));
        }
        return;
    };
    let factor = system * zoom;
    if (window.scale_factor() - factor).abs() < 0.001 {
        return;
    }
    let size = window.size();
    window.dispatch_event(slint::platform::WindowEvent::ScaleFactorChanged { scale_factor: factor });
    window.dispatch_event(slint::platform::WindowEvent::Resized { size: size.to_logical(factor) });
    window.request_redraw();
}

pub fn apply_contrast(ctx: &Shared) {
    let store = ctx.store.borrow();
    let on = store.setting("ui.high_contrast").ok().flatten().as_deref() == Some("1");
    let big = store.setting("ui.big_text").ok().flatten().as_deref() == Some("1");
    let still = store.setting("ui.less_motion").ok().flatten().as_deref() == Some("1");
    drop(store);
    let ui = ctx.ui();
    ui.global::<Theme>().set_high_contrast(on);
    ui.global::<Theme>().set_scale(if big { 1.2 } else { 1.0 });
    ui.global::<Theme>().set_less_motion(still);
    apply_zoom(ctx);
}

/// Follows the computer's own setting to reduce motion (UI/UX foundation §7.8), asked off the
/// window's thread: Windows (Accessibility → Visual effects → Animation effects off), macOS
/// (Accessibility → Display → Reduce motion), and GNOME (Animations off).
fn follow_os_motion() {
    std::thread::spawn(|| {
        let ask = |cmd: &str, args: &[&str]| {
            std::process::Command::new(cmd).args(args).stderr(std::process::Stdio::null()).output().ok().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        };
        let reduce = if cfg!(windows) {
            windows_animations_off()
        } else if cfg!(target_os = "macos") {
            ask("defaults", &["read", "com.apple.universalaccess", "reduceMotion"]).as_deref() == Some("1")
        } else if cfg!(target_os = "linux") {
            ask("gsettings", &["get", "org.gnome.desktop.interface", "enable-animations"]).as_deref() == Some("false")
        } else {
            false
        };
        if reduce {
            crate::ctx::later(|c| c.ui().global::<Theme>().set_os_less_motion(true));
        }
    });
}

/// Windows' Animation effects switch, as `SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION)`
/// reports it.
#[cfg(windows)]
fn windows_animations_off() -> bool {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, value: *mut core::ffi::c_void, win_ini: u32) -> i32;
    }
    const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
    let mut on: i32 = 1;
    // SAFETY: the call writes one BOOL into `on`, which lives across the call.
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&mut on as *mut i32).cast(), 0) };
    ok != 0 && on == 0
}

#[cfg(not(windows))]
fn windows_animations_off() -> bool {
    false
}

// ---------- Own use ----------

#[derive(Default)]
struct OwnUse {
    lines: Vec<(i64, String, Qty)>,
}

fn refresh_own_use(ctx: &Shared, st: &Rc<RefCell<OwnUse>>) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    a.set_ou_lines(fmt::model(st.borrow().lines.iter().enumerate().map(|(i, (_, name, q))| row(i as i64, name.clone(), "", q.to_string(), "", "", "", "")).collect()));
}

pub fn wire(ctx: &Shared) {
    ctx.on_page("money", refresh_money);
    ctx.on_page("reports", refresh_report);
    ctx.on_page("backup", refresh_backup);
    crate::cloud::wire(ctx);
    ctx.on_page("settings", |c| {
        settings_message(c, "", "success");
        refresh_settings(c);
    });
    ctx.on_page("offers", refresh_price_lists);
    let ou = Rc::new(RefCell::new(OwnUse::default()));
    let o2 = ou.clone();
    ctx.on_page("own-use", move |c| {
        c.ui().global::<Admin>().set_ou_result("".into());
        refresh_own_use(c, &o2);
    });
    start_auto_backup(ctx);
    apply_contrast(ctx);
    follow_os_motion();

    let ui = ctx.ui();
    let a = ui.global::<Admin>();

    let c = ctx.clone();
    a.on_save_expense(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let amount = match Paise::parse(&a.get_exp_amount()) {
            Ok(x) => x,
            Err(e) => return a.set_exp_error(e.to_string().into()),
        };
        let head = EXPENSE_HEADS[a.get_exp_head().clamp(0, EXPENSE_HEADS.len() as i32 - 1) as usize].0;
        let mode = [PaymentMode::Cash, PaymentMode::Upi, PaymentMode::Bank][a.get_exp_mode().clamp(0, 2) as usize];
        let user = c.actor();
        let receipts = crate::bill_files::receipts_taken();
        let r = c.store.borrow_mut().record_expense_with_files(&user, head, mode, amount, &a.get_exp_note(), &receipts);
        match r {
            Ok(_) => {
                a.set_exp_amount("".into());
                a.set_exp_note("".into());
                a.set_exp_error("".into());
                crate::bill_files::receipts_clear(&c);
                refresh_money(&c);
                c.toast(if receipts.is_empty() { "Expense saved".to_string() } else { format!("Expense saved with its {}", fmt::plural(receipts.len() as i64, "receipt", "receipts")) }, "success");
            }
            Err(e) => a.set_exp_error(e.to_string().into()),
        }
    });

    let c = ctx.clone();
    a.on_report_changed(move || refresh_report(&c));
    let c = ctx.clone();
    a.on_export_report(move || export_report(&c));
    let c = ctx.clone();
    a.on_ex_show(move || show_explain(&c));
    let c = ctx.clone();
    a.on_report_pdf(move || match report_doc(&c) {
        Ok(doc) => crate::print::save_report_pdf(&c, &doc, &report_pdf_name(&c)),
        Err(e) => c.toast(e, "danger"),
    });
    let c = ctx.clone();
    a.on_r_as_of_edited(move || {
        // Refresh while typing only once the text reads as a whole date; Enter shows any problem.
        let text = c.ui().global::<Admin>().get_r_as_of();
        if retail_store::clock::parse_date(&text).is_ok() {
            refresh_report(&c);
        }
    });
    let c = ctx.clone();
    a.on_r_dates_edited(move || {
        // The same for Choose dates: once both days read as dates.
        let ui = c.ui();
        let a = ui.global::<Admin>();
        if chosen_dates(&a.get_r_from(), &a.get_r_to(), today()).is_ok() {
            a.set_period(P_DATES);
            refresh_report(&c);
        }
    });
    let c = ctx.clone();
    a.on_dw_view_changed(move |i| {
        // Discount Watch's Show: Highest discounts, By one detail, Who and why, or How they
        // turned out.
        let ui = c.ui();
        let a = ui.global::<Admin>();
        a.set_r_tops(i == 0);
        a.set_r_outcomes(i == 3);
        match i {
            1 => a.set_r_group(a.get_r_dw_cut() + 2),
            2 => a.set_r_group(a.get_r_dw_who()),
            _ => {}
        }
        refresh_report(&c);
    });
    let c = ctx.clone();
    a.on_cl_edited(move || closing_preview(&c));
    let c = ctx.clone();
    a.on_cl_review(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        match closing_amounts(&a) {
            Ok((counted, keep)) => {
                a.set_cl_error("".into());
                a.set_cl_effects(fmt::strings(closing_effects(&c, counted, keep, a.get_cl_rest() == 1)));
                a.set_cl_confirm(true);
            }
            Err(e) => a.set_cl_error(e.into()),
        }
    });
    let c = ctx.clone();
    a.on_close_day(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let (counted, keep) = match closing_amounts(&a) {
            Ok(v) => v,
            Err(e) => return a.set_cl_error(e.into()),
        };
        let rest = if a.get_cl_rest() == 1 { retail_store::closing::CashOut::Bank } else { retail_store::closing::CashOut::Owner };
        let user = c.actor();
        let r = c.store.borrow_mut().close_day(&user, counted, keep, rest, &a.get_cl_note());
        match r {
            Ok(done) => {
                a.set_cl_confirm(false);
                a.set_cl_counted("".into());
                a.set_cl_keep("".into());
                a.set_cl_note("".into());
                a.set_cl_error("".into());
                refresh_money(&c);
                c.toast(closing_text(&done), "success");
            }
            Err(e) => a.set_cl_error(e.to_string().into()),
        }
    });
    let c = ctx.clone();
    a.on_r_open(move |id| {
        // Trial balance: open that account's ledger for this month.
        let ui = c.ui();
        let a = ui.global::<Admin>();
        if a.get_report() == 7 && a.get_r_acct() == 0 && id >= 0 {
            a.set_r_ledger(id);
            a.set_r_acct(3);
            a.set_period(P_MONTH);
            refresh_report(&c);
        }
        // Books → Expenses: a head opens to its expenses, and an expense to its receipts.
        if a.get_report() == 8 && a.get_r_book() == 3 && id >= 0 {
            let spec = screen_spec(&c);
            if spec.within.is_empty() {
                let view = screen_view(&c, &spec);
                if let Some((key, _)) = view.groups.get(id as usize) {
                    a.set_r_within(key.into());
                    refresh_report(&c);
                }
            } else {
                crate::bill_files::show_expense(&c, id as i64);
            }
            return;
        }
        let spec = screen_spec(&c);
        // Highest discounts: a heading shows that whole detail; a group keeps it and shows
        // its items, with a way back to Highest discounts.
        if spec.is_tops() {
            let view = screen_view(&c, &spec);
            if let Some(((key, name), &cut)) = usize::try_from(id).ok().and_then(|i| view.groups.get(i).zip(view.group_cuts.get(i))) {
                if key.is_empty() {
                    set_screen_cut(&a, cut);
                } else {
                    keep(&a, &spec, cut, key, name, BACK_TOPS);
                    set_screen_cut(&a, 0);
                }
                refresh_report(&c);
            }
            return;
        }
        // Every vendor bill: a bill opens in its window, with its photo.
        if spec.report == R_PURCHASES && spec.purch == 2 {
            if id >= 0 {
                crate::bill_files::show_bill(&c, id as i64);
            }
            return;
        }
        // A group of items (PRD §19.5): keep it and show its items, with a way back to the
        // groups as they were.
        if spec.shows_groups() {
            let view = screen_view(&c, &spec);
            if let Some((key, name)) = usize::try_from(id).ok().and_then(|i| view.groups.get(i)) {
                let cut = spec.cut_choice();
                keep(&a, &spec, cut, key, name, cut);
                set_screen_cut(&a, 0);
                refresh_report(&c);
            }
        }
    });
    let c = ctx.clone();
    a.on_r_go_back(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let spec = screen_spec(&c);
        if spec.is_expense_head() {
            a.set_r_within("".into());
        } else {
            let mut kept: Vec<KeptFilter> = a.get_r_kept().iter().collect();
            if let Some(k) = kept.pop() {
                if k.back >= 0 {
                    set_screen_cut(&a, k.back);
                } else if k.back == BACK_TOPS {
                    a.set_r_tops(true);
                }
            }
            a.set_r_kept(fmt::model(kept));
        }
        refresh_report(&c);
    });
    let c = ctx.clone();
    a.on_r_unkeep(move |i| {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let kept: Vec<KeptFilter> = a.get_r_kept().iter().enumerate().filter(|(j, _)| *j as i32 != i).map(|(_, k)| k).collect();
        a.set_r_kept(fmt::model(kept));
        refresh_report(&c);
    });
    let c = ctx.clone();
    a.on_r_unkeep_all(move || {
        c.ui().global::<Admin>().set_r_kept(fmt::model(Vec::new()));
        refresh_report(&c);
    });
    let c = ctx.clone();
    a.on_rf_show(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let spec = screen_spec(&c);
        let names: Vec<slint::SharedString> = ItemCut::labels(&spec.kinds).into_iter().skip(FIRST_DETAIL as usize).map(Into::into).collect();
        // Start on the Group by choice when it is a detail: grouped by brand, a brand.
        let at = spec.cut_choice() - FIRST_DETAIL;
        a.set_rf_cut(if at >= 0 && (at as usize) < names.len() { at } else { 0 });
        a.set_rf_cuts(fmt::model(names));
        show_filter_values(&c);
        a.set_rf_open(true);
    });
    let c = ctx.clone();
    a.on_rf_cut_changed(move || show_filter_values(&c));
    let c = ctx.clone();
    a.on_rf_add(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let spec = screen_spec(&c);
        let cut = a.get_rf_cut() + FIRST_DETAIL;
        if let Some((key, name)) = filter_values(&c, cut).get(a.get_rf_value().max(0) as usize) {
            keep(&a, &spec, cut, key, name, -1);
        }
        a.set_rf_open(false);
        refresh_report(&c);
    });

    let c = ctx.clone();
    a.on_backup_now(move || {
        if backup_now(&c, "manual") {
            c.toast("Backup saved and checked", "success");
        }
        refresh_backup(&c);
        crate::home::refresh_badges(&c);
    });

    let c = ctx.clone();
    a.on_choose_backup_dir(move || {
        let current = backup_dir(&c);
        if let Some(dir) = rfd::FileDialog::new().set_title("Choose where backups are saved").set_directory(&current).pick_folder() {
            let company = c.store.borrow().company();
            if let Ok(co) = company {
                let user = c.actor();
                let r = c.store.borrow_mut().update_company_details(&user, &co.address, &co.phone, &co.email, &co.invoice_footer, &dir.display().to_string());
                match r {
                    Ok(()) => {
                        refresh_backup(&c);
                        c.toast("Backup folder changed. Make a backup now to check it works.", "success");
                    }
                    Err(e) => c.error(&e),
                }
            }
        }
    });

    let c = ctx.clone();
    a.on_save_cat_budget(move || crate::budget::save_category(&c, None));
    let c = ctx.clone();
    a.on_remove_cat_budget(move |i| crate::budget::save_category(&c, Some(i)));

    let c = ctx.clone();
    a.on_gs_ask(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let to = scheme_of(a.get_gs_choice());
        let from_start = a.get_gs_from_start() && !to.charges_gst() && a.get_gs_current() == 0;
        let what = match to {
            retail_domain::gst::GstScheme::Regular => "From now on every bill is a tax invoice with GST, and GST paid to vendors is claimed back. Bills already made keep what they were made with.",
            retail_domain::gst::GstScheme::Composition => "From now on bills are bills of supply with no GST. The shop pays 1% of its sales every quarter (CMP-08). GST paid to vendors is part of what the goods cost.",
            retail_domain::gst::GstScheme::Unregistered => "From now on bills are bills of supply with no GST and no GSTIN. GST paid to vendors is part of what the goods cost.",
        };
        let past = if from_start {
            " Because the shop was always under it, the bills already made become bills of supply (their GST becomes part of the sale) and the GST paid on stock becomes its cost. The customer amounts do not change."
        } else {
            ""
        };
        a.set_gs_text(format!("{what}{past} Your CA should agree with this.").into());
        a.set_gs_open(true);
    });
    let c = ctx.clone();
    a.on_gs_apply(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        a.set_gs_open(false);
        let to = scheme_of(a.get_gs_choice());
        let from_start = a.get_gs_from_start() && !to.charges_gst() && a.get_gs_current() == 0;
        let owner = c.actor();
        let r = c.store.borrow_mut().set_gst_scheme(&owner, to, &a.get_gs_gstin(), from_start);
        match r {
            Ok(ch) => {
                refresh_settings(&c);
                let mut msg = format!("The shop is now {}.", to.label());
                if from_start && (ch.bills > 0 || !ch.stock_gst.is_zero() || !ch.sold_gst.is_zero()) {
                    msg.push_str(&format!(
                        " {} made before became bills of supply ({} of GST is part of the sales), and {} of GST paid to vendors is now part of what the goods cost.",
                        fmt::plural(ch.bills, "bill", "bills"),
                        fmt::money(ch.sales_gst),
                        fmt::money(ch.stock_gst + ch.sold_gst)
                    ));
                }
                settings_message(&c, &msg, "success");
            }
            Err(e) => settings_message(&c, &e.to_string(), "danger"),
        }
    });

    let c = ctx.clone();
    a.on_save_refunds(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let allowed = a.get_refunds() == 1;
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return settings_message(&c, "Only the owner can change this", "danger") };
        let days = |t: &str, what: &str| t.trim().parse::<i64>().map_err(|_| format!("Type the {what} days as a number, such as 7"));
        let parsed = days(&a.get_exchange_days(), "exchange").and_then(|e| Ok((if allowed { days(&a.get_refund_days(), "refund")? } else { 0 }, e)));
        let (rd, ed) = match parsed {
            Ok(v) => v,
            Err(e) => return settings_message(&c, &e, "danger"),
        };
        let r = c.store.borrow_mut().set_return_policy(&owner, rd, ed);
        match r {
            Ok(()) => {
                refresh_settings(&c);
                c.toast(format!("Saved. {}", policy_words(rd, ed)), "success");
            }
            Err(e) => settings_message(&c, &e.to_string(), "danger"),
        }
    });

    let c = ctx.clone();
    a.on_save_nb_policy(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let policy = if a.get_nb_policy() == 1 { retail_store::nobill::NoBillPolicy::ExchangeOnly } else { retail_store::nobill::NoBillPolicy::NotAccepted };
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return settings_message(&c, "Only the owner can change this", "danger") };
        let r = c.store.borrow_mut().set_no_bill_policy(&owner, policy);
        match r {
            Ok(()) => c.toast(
                if policy == retail_store::nobill::NoBillPolicy::ExchangeOnly { "Returns without a bill: exchange only, with the owner's approval" } else { "Returns without a bill are not accepted" },
                "success",
            ),
            Err(e) => c.error(&e),
        }
        refresh_settings(&c);
    });

    let c = ctx.clone();
    a.on_pl_save(move || save_price_list(&c));
    let c = ctx.clone();
    a.on_pl_toggle(move |id| {
        let list = c.store.borrow().price_lists().unwrap_or_default().into_iter().find(|l| l.id == id as i64);
        if let Some(l) = list {
            let user = c.actor();
            let r = c.store.borrow_mut().edit_price_list(&user, l.id, &l.name, l.off_bps, !l.active);
            match r {
                Ok(()) => c.toast(if l.active { format!("{} stopped: its customers pay the usual price", l.name) } else { format!("{} started again", l.name) }, "success"),
                Err(e) => c.ui().global::<Admin>().set_pl_error(e.to_string().into()),
            }
        }
        refresh_price_lists(&c);
    });

    let c = ctx.clone();
    a.on_save_usual_limit(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return settings_message(&c, "Only the owner can change this", "danger") };
        let limit = match fmt::parse_limit(&a.get_cl_usual()) {
            Ok(l) => l,
            Err(e) => return settings_message(&c, &e, "danger"),
        };
        let r = c.store.borrow_mut().set_usual_credit_limit(&owner, limit);
        match r {
            Ok(()) => settings_message(
                &c,
                &match limit {
                    Some(l) if l.is_zero() => "Saved. Leaving any money due on a bill needs the owner's PIN, unless the customer has a limit of their own.".to_string(),
                    Some(l) => format!("Saved. A bill that leaves a customer owing more than {} needs the owner's PIN, unless they have a limit of their own.", l.format_inr()),
                    None => "Saved. No usual limit: customers without a limit of their own may owe any amount.".to_string(),
                },
                "success",
            ),
            Err(e) => settings_message(&c, &e.to_string(), "danger"),
        }
        refresh_settings(&c);
    });

    let c = ctx.clone();
    a.on_choose_second_dir(move || {
        let start = c.store.borrow().second_backup_dir().ok().flatten().unwrap_or_else(|| backup_dir(&c));
        let Some(dir) = rfd::FileDialog::new().set_title("Choose the second backup folder (a pen drive or a synced folder)").set_directory(&start).pick_folder() else { return };
        set_second_dir(&c, Some(dir));
    });
    let c = ctx.clone();
    a.on_remove_second_dir(move || set_second_dir(&c, None));

    let c = ctx.clone();
    a.on_restore_second(move || {
        let Some(dir) = c.store.borrow().second_backup_dir().ok().flatten() else { return };
        pick_restore(&c, &dir);
    });
    let c = ctx.clone();
    a.on_restore(move || {
        let dir = backup_dir(&c);
        pick_restore(&c, &dir);
    });
    fn pick_restore(c: &Shared, dir: &std::path::Path) {
        if let Some(file) = rfd::FileDialog::new().set_title("Choose a backup to restore").set_directory(dir).add_filter("Local Retail backup", &["sqlite3", "age"]).pick_file() {
            // A locked copy from the cloud folder opens with the recovery key first.
            if file.display().to_string().ends_with(".age") {
                return crate::cloud::open_for_restore(c, &file);
            }
            let shown = file.display().to_string();
            offer_restore(c, file, shown);
        }
    }

    let c = ctx.clone();
    a.on_confirm_restore(move || {
        let Some(file) = RESTORE_FILE.with(|p| p.borrow().clone()) else { return };
        if !c.is_owner() {
            return c.toast("Only the owner can restore a backup", "danger");
        }
        match restore(&c, file) {
            Ok(()) => {
                RESTORE_FILE.with(|p| p.borrow_mut().take());
                crate::cloud::forget_opened();
                c.ui().global::<Admin>().set_restore_open(false);
                *c.user.borrow_mut() = None;
                c.refresh_company();
                go(&c, "signin");
                c.toast("Backup restored. Sign in again with the PIN from that backup.", "success");
            }
            Err(e) => c.ui().global::<Admin>().set_restore_error(e.into()),
        }
    });

    let c = ctx.clone();
    a.on_save_box_names(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let names = retail_store::names::BoxNames { brand: a.get_s_name_brand().into(), item: a.get_s_name_item().into(), sub_item: a.get_s_name_sub().into(), model: a.get_s_name_model().into() };
        let user = c.actor();
        let r = c.store.borrow_mut().set_box_names(&user, &names);
        match r {
            Ok(()) => {
                crate::products::show_box_names(&c);
                refresh_settings(&c);
                let n = c.store.borrow().box_names();
                c.toast(format!("Saved: {}, {}, {}, and {}", n.brand, n.item, n.sub_item, n.model), "success");
            }
            Err(e) => c.error(&e),
        }
    });
    let c = ctx.clone();
    a.on_save_company(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let dir = c.store.borrow().company().map(|x| x.backup_dir).unwrap_or_default();
        let user = c.actor();
        let r = c.store.borrow_mut().update_company_details(&user, &a.get_s_address(), &a.get_s_phone(), &a.get_s_email(), &a.get_s_footer(), &dir);
        match r {
            Ok(()) => settings_message(&c, "Shop details saved. New bills will show them.", "success"),
            Err(e) => settings_message(&c, &e.to_string(), "danger"),
        }
    });

    let c = ctx.clone();
    a.on_save_printers(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        if let Err(e) = shown_tags_feed(&c, &a) {
            return settings_message(&c, e, "danger");
        }
        let name = |i: i32| shown_printer(&a, i);
        let mut store = c.store.borrow_mut();
        let res = (|| -> retail_store::StoreResult<()> {
            store.set_setting("printer.a4", &name(a.get_p_a4()))?;
            store.set_setting("printer.thermal", &name(a.get_p_thermal()))?;
            store.set_setting("printer.tags", &name(a.get_p_tags()))?;
            store.set_setting("printer.thermal_width", if a.get_p_width() == 0 { "58" } else { "80" })?;
            store.set_setting("printer.thermal_mode", if a.get_p_thermal_mode() == 1 { "escpos" } else { "driver" })?;
            store.set_setting("printer.tags_mode", if a.get_p_tags_mode() == 1 { "tspl" } else { "driver" })?;
            store.set_setting("printer.tags_gaps", if a.get_p_tags_gaps() { "1" } else { "0" })
        })();
        drop(store);
        match res {
            Ok(()) => settings_message(&c, "Printers saved. Print a test page to check the paper.", "success"),
            Err(e) => settings_message(&c, &e.to_string(), "danger"),
        }
    });

    let c = ctx.clone();
    a.on_test_print(move |kind| {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        if kind == "tags" {
            let printer = shown_printer(&a, a.get_p_tags());
            let feed = match shown_tags_feed(&c, &a) {
                Ok(f) => f,
                Err(e) => return settings_message(&c, e, "danger"),
            };
            settings_message(&c, "Sending a test sticker…", "info");
            return crate::tags::test_sticker(&c, &printer, feed, move |c, sent| match sent {
                Ok(()) if matches!(feed, Some(Feed::Gaps { .. })) => settings_message(c, "Test sticker sent. A few empty ones come out first, while the printer measures the roll. Does the tag sit inside one label, and does the scanner read its code? If the printer stops with a red light, untick Line up on every sticker and switch the printer off and on.", "success"),
                Ok(()) if feed.is_some() => settings_message(c, "Test sticker sent as label commands. Does it sit inside one label, the right way up, and does the scanner read its code? If nothing came out, choose As pages, through its driver.", "success"),
                Ok(()) => settings_message(c, "Test sticker sent. Does it sit inside one label, and does the scanner read its code? If not, open Change… to adjust the size or nudge it, or choose As label commands.", "success"),
                Err(e) => settings_message(c, &format!("The test sticker did not print: {e}. Check the sticker printer is switched on and installed in the computer's settings."), "danger"),
            });
        }
        let printer = shown_printer(&a, a.get_p_thermal());
        let width = if a.get_p_width() == 0 { "58" } else { "80" };
        let dots = a.get_p_thermal_mode() == 1;
        settings_message(&c, "Sending a test page…", "info");
        crate::print::test_page(&c, &printer, width, dots, move |c, sent| match sent {
            Ok(()) => settings_message(
                c,
                if dots {
                    "Test page sent as printer dots. Did it print the full width clearly and cut? If nothing came out, choose As pages, through its driver."
                } else {
                    "Test page sent. Did it print the full width clearly? If not, choose the other paper width, or As printer dots."
                },
                "success",
            ),
            Err(e) => settings_message(c, &format!("The test page did not print: {e}. Check the printer is switched on and installed in the computer's settings."), "danger"),
        });
    });

    let c = ctx.clone();
    a.on_refresh_printers(move || look_for_printers(&c, true));

    let c = ctx.clone();
    a.on_contrast_changed(move |on| {
        let _ = c.store.borrow_mut().set_setting("ui.high_contrast", if on { "1" } else { "0" });
        apply_contrast(&c);
    });

    let c = ctx.clone();
    a.on_save_margin(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        if !c.is_owner() {
            return settings_message(&c, "Only the owner can change this", "danger");
        }
        match Paise::parse(a.get_min_margin().trim().trim_end_matches('%')) {
            Ok(p) if (0..=9_000).contains(&p.0) => {
                let _ = c.store.borrow_mut().set_setting("pricing.min_margin_bps", &p.0.to_string());
                settings_message(&c, &format!("Saved. Discounts below cost + {}% need the owner's PIN.", pct(p.0)), "success");
            }
            _ => settings_message(&c, "Enter a margin between 0 and 90, for example 10", "danger"),
        }
    });

    let c = ctx.clone();
    a.on_save_budget(move || crate::budget::save(&c));

    let c = ctx.clone();
    a.on_big_text_changed(move |on| {
        let _ = c.store.borrow_mut().set_setting("ui.big_text", if on { "1" } else { "0" });
        apply_contrast(&c);
    });

    let c = ctx.clone();
    a.on_zoom_changed(move |i| {
        let pct = ZOOMS.get(i.max(0) as usize).copied().unwrap_or(100);
        let _ = c.store.borrow_mut().set_setting("ui.zoom", &pct.to_string());
        apply_zoom(&c);
    });

    let c = ctx.clone();
    a.on_less_motion_changed(move |on| {
        let _ = c.store.borrow_mut().set_setting("ui.less_motion", if on { "1" } else { "0" });
        apply_contrast(&c);
    });

    let c = ctx.clone();
    a.on_add_cashier(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let user = c.actor();
        let role = a.get_user_role();
        let accountant = role == 1;
        let r = match role {
            1 => c.store.borrow_mut().add_accountant(&user, &a.get_cashier_name(), &a.get_cashier_pin()),
            2 => c.store.borrow_mut().add_second_owner(&user, &a.get_cashier_name(), &a.get_cashier_pin()),
            _ => c.store.borrow_mut().add_cashier(&user, &a.get_cashier_name(), &a.get_cashier_pin()),
        };
        match r {
            Ok(_) => {
                a.set_cashier_name("".into());
                a.set_cashier_pin("".into());
                if role == 2 { crate::counter::refresh(&c); }
                refresh_settings(&c);
                settings_message(
                    &c,
                    if accountant {
                        "Accountant added. They sign in with the PIN you gave, then choose their own; they can read everything but change nothing."
                    } else if role == 2 {
                        "Second owner added. They sign in with the PIN you gave, choose their own, and then get their recovery code to keep at home."
                    } else {
                        "Cashier added. They sign in with the PIN you gave, then choose their own."
                    },
                    "success",
                );
            }
            Err(e) => settings_message(&c, &e.to_string(), "danger"),
        }
    });

    let c = ctx.clone();
    a.on_reset_pin(move |id| crate::home::open_pin_change(&c, 2, Some(id as i64)));
    let c = ctx.clone();
    a.on_ask_remove_person(move |id| {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let name = c.store.borrow().people().unwrap_or_default().into_iter().find(|p| p.user.id == id as i64).map(|p| p.user.name).unwrap_or_default();
        a.set_rp_id(id);
        a.set_rp_name(name.into());
        a.set_rp_open(true);
    });
    let c = ctx.clone();
    a.on_remove_person(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        a.set_rp_open(false);
        let owner = c.actor();
        let name = a.get_rp_name().to_string();
        let r = c.store.borrow_mut().remove_person(&owner, a.get_rp_id() as i64);
        crate::counter::refresh(&c);
        match r {
            Ok(deleted) => {
                refresh_settings(&c);
                settings_message(
                    &c,
                    &if deleted {
                        format!("{name} is removed. They had never used the app, so nothing else changes.")
                    } else {
                        format!("{name} is off the list. Their name stays on the bills and records they made.")
                    },
                    "success",
                );
            }
            Err(e) => settings_message(&c, &e.to_string(), "danger"),
        }
    });
    let c = ctx.clone();
    a.on_toggle_person(move |id| {
        let owner = c.actor();
        let active = c.store.borrow().people().unwrap_or_default().into_iter().find(|p| p.user.id == id as i64).map(|p| p.active).unwrap_or(true);
        let r = c.store.borrow_mut().set_person_active(&owner, id as i64, !active);
        crate::counter::refresh(&c);
        match r {
            Ok(()) => {
                refresh_settings(&c);
                settings_message(&c, if active { "Switched off. Their PIN no longer works; their name stays on everything they did." } else { "Switched on again. They sign in with their PIN." }, "success");
            }
            Err(e) => settings_message(&c, &e.to_string(), "danger"),
        }
    });

    let c = ctx.clone();
    a.on_add_job_type(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let charge = if a.get_jt_charge().trim().is_empty() { Ok(Paise::ZERO) } else { Paise::parse(&a.get_jt_charge()) };
        let Ok(charge) = charge else { return settings_message(&c, "Enter the charge like 500", "danger") };
        let fields: Vec<String> = a.get_jt_fields().split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        let user = c.actor();
        let r = c.store.borrow_mut().save_job_type(&user, None, &a.get_jt_name(), charge, &fields);
        match r {
            Ok(_) => {
                a.set_jt_name("".into());
                a.set_jt_charge("".into());
                a.set_jt_fields("".into());
                refresh_settings(&c);
                settings_message(&c, "Stitching job added", "success");
            }
            Err(e) => settings_message(&c, &e.to_string(), "danger"),
        }
    });

    // Own use
    let c = ctx.clone();
    a.on_ou_search_changed(move |t| {
        let store = c.store.borrow();
        let found = match store.find_by_code(&t).ok().flatten() {
            Some(v) => vec![v],
            None if t.trim().chars().count() >= 2 => store.search_variants(&t, 15).unwrap_or_default(),
            None => vec![],
        };
        c.ui().global::<Admin>().set_ou_results(fmt::model(
            found
                .iter()
                .map(|v| SearchRow {
                    id: v.variant_id as i32,
                    name: v.product_name.clone().into(),
                    detail: [v.size.clone(), v.color.clone(), v.sku.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ").into(),
                    stock: v.on_hand.to_string().into(),
                    price: fmt::money_short(v.price),
                    low: false,
                })
                .collect(),
        ));
    });
    let (c, o) = (ctx.clone(), ou.clone());
    a.on_ou_add(move |vid| {
        let Ok(v) = c.store.borrow().variant(vid as i64) else { return };
        {
            let mut st = o.borrow_mut();
            match st.lines.iter_mut().find(|l| l.0 == vid as i64) {
                Some(l) => l.2 += Qty::ONE,
                None => st.lines.push((vid as i64, v.display_name(), Qty::ONE)),
            }
        }
        let ui = c.ui();
        let a = ui.global::<Admin>();
        a.set_ou_search("".into());
        a.set_ou_results(fmt::model(vec![]));
        a.set_ou_result("".into());
        refresh_own_use(&c, &o);
    });
    let (c, o) = (ctx.clone(), ou.clone());
    a.on_ou_remove(move |i| {
        {
            let mut st = o.borrow_mut();
            if (i as usize) < st.lines.len() {
                st.lines.remove(i as usize);
            }
        }
        refresh_own_use(&c, &o);
    });
    let (c, o) = (ctx.clone(), ou);
    a.on_ou_save(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let items: Vec<(i64, Qty)> = o.borrow().lines.iter().map(|l| (l.0, l.2)).collect();
        let reason = [OwnUseReason::OwnUse, OwnUseReason::Gift, OwnUseReason::Sample][a.get_ou_reason().clamp(0, 2) as usize];
        let user = c.actor();
        let r = c.store.borrow_mut().post_own_use(&user, &items, reason, &a.get_ou_note());
        match r {
            Ok(res) => {
                o.borrow_mut().lines.clear();
                a.set_ou_note("".into());
                refresh_own_use(&c, &o);
                a.set_ou_result(
                    format!(
                        "Recorded {} ({}). Stock went down by cost {}. Purchase GST to reverse with your accountant: {}.",
                        res.number,
                        reason.label(),
                        res.total_cost.format_inr(),
                        res.itc_to_reverse.format_inr()
                    )
                    .into(),
                );
            }
            Err(e) => c.error(&e),
        }
    });
    let _ = App::get_page;
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    /// The printer menus: the system's default first, then the printers found, then a chosen
    /// one the computer does not have now, so it stays chosen; none twice.
    #[test]
    fn a_chosen_printer_stays_in_the_menus_when_not_found() {
        let found = vec!["POS-80".to_string(), "Bar Code Printer".to_string()];
        let chosen = ["".to_string(), "POS-80".to_string(), "Old Label Printer".to_string()];
        assert_eq!(printer_options(&found, &chosen), ["System default printer", "POS-80", "Bar Code Printer", "Old Label Printer"]);
        assert_eq!(printer_options(&[], &chosen), ["System default printer", "POS-80", "Old Label Printer"], "before any look has finished");
    }

    fn range(idx: i32, t: time::Date) -> (time::Date, time::Date, String) {
        period_range(idx, t, Month::April)
    }

    #[test]
    fn months_compare_with_the_same_days_a_year_before() {
        assert_eq!(year_before(date!(2026 - 11 - 19)), date!(2025 - 11 - 19));
        assert_eq!(year_before(date!(2028 - 02 - 29)), date!(2027 - 02 - 28), "29 February has no day a year before");
        let rs = Paise::from_rupees;
        assert_eq!(change_bps(rs(1_230), rs(1_000)), Some(2_300));
        assert_eq!(change_bps(rs(500), Paise::ZERO), None, "nothing a year before: no change to show");
        assert_eq!(change_words(2_300, "October 2025"), "up 23% on October 2025");
        assert_eq!(change_words(-449, "October 2025"), "down 4% on October 2025");
        assert_eq!(change_words(-40, "October 2025"), "same as October 2025", "under half a percent rounds to the same");
        assert_eq!(month_name(2026, 10), "October 2026");
    }

    #[test]
    fn busy_months_sell_half_again_the_average() {
        let rs = Paise::from_rupees;
        // Four months with bills, ₹40,000 in all: the average month is ₹10,000.
        assert!(busy_month(rs(15_000), rs(40_000), 4), "exactly one and a half times the average is busy");
        assert!(!busy_month(rs(14_999), rs(40_000), 4));
        assert!(!busy_month(rs(30_000), rs(40_000), 2), "two months with bills are too few to call one busy");
    }

    #[test]
    fn periods_cover_the_right_days() {
        let t = date!(2026 - 11 - 19);
        assert_eq!(range(P_TODAY, t), (t, t, "today".into()));
        assert_eq!(range(P_YESTERDAY, t), (date!(2026 - 11 - 18), date!(2026 - 11 - 18), "yesterday (18 Nov 2026)".into()));
        assert_eq!(range(P_MONTH, t).0, date!(2026 - 11 - 01));
        assert_eq!(range(P_LAST_MONTH, t), (date!(2026 - 10 - 01), date!(2026 - 10 - 31), "last month (October 2026)".into()));
        assert_eq!(range(P_YEAR, t), (date!(2026 - 04 - 01), t, "financial year 2026-27".into()));
    }

    #[test]
    fn periods_cross_month_and_year_ends() {
        // On the 1st, yesterday is last month's last day and this month is one day.
        let t = date!(2027 - 01 - 01);
        assert_eq!(range(P_YESTERDAY, t).0, date!(2026 - 12 - 31));
        assert_eq!(range(P_MONTH, t), (t, t, "this month".into()));
        assert_eq!(range(P_LAST_MONTH, t), (date!(2026 - 12 - 01), date!(2026 - 12 - 31), "last month (December 2026)".into()));
        // February in a leap year, and March before a new financial year.
        assert_eq!(range(P_LAST_MONTH, date!(2028 - 03 - 15)).1, date!(2028 - 02 - 29));
        assert_eq!(range(P_YEAR, date!(2027 - 03 - 31)).0, date!(2026 - 04 - 01));
        assert_eq!(range(P_YESTERDAY, date!(2027 - 04 - 01)).0, date!(2027 - 03 - 31));
    }

    #[test]
    fn all_time_and_chosen_dates_name_their_days() {
        let t = date!(2026 - 11 - 20);
        assert_eq!(all_time(Some(date!(2014 - 04 - 02)), t), (date!(2014 - 04 - 02), t, "since 02 Apr 2014".into()));
        assert_eq!(all_time(None, t), (t, t, "today".into()), "nothing recorded yet: today");
        assert_eq!(all_time(Some(date!(2027 - 01 - 01)), t).0, t, "a day after today is never the start");
        assert_eq!(chosen_dates("01-04-2025", "20-11-2026", t), Ok((date!(2025 - 04 - 01), t, "from 01 Apr 2025 to 20 Nov 2026".into())));
        // The fields start as the screen fills them, with the month as a word.
        assert_eq!(chosen_dates("01 Apr 2026", "20 Nov 2026", t).map(|d| d.0), Ok(date!(2026 - 04 - 01)));
        assert_eq!(chosen_dates("5/11/2026", "5/11/2026", t).map(|d| d.2), Ok("on 05 Nov 2026".into()));
        // A last day still to come stops at today.
        assert_eq!(chosen_dates("01-04-2026", "31-03-2027", t).map(|d| (d.1, d.2)), Ok((t, "from 01 Apr 2026 to 20 Nov 2026".into())));
        assert_eq!(chosen_dates("", "20-11-2026", t), Err("Type the first day, like 01-04-2026, and press Enter.".into()));
        assert_eq!(chosen_dates("01-04-2026", " ", t), Err("Type the last day, like 01-04-2026, and press Enter.".into()));
        assert_eq!(chosen_dates("31-02-2026", "20-11-2026", t), Err("'31-02-2026' is not a date. Type it like 01-04-2026 and press Enter.".into()));
        assert_eq!(chosen_dates("01-12-2026", "31-12-2026", t), Err("01 Dec 2026 has not come yet. Pick today or an earlier day.".into()));
        assert_eq!(chosen_dates("10-11-2026", "01-11-2026", t), Err("The first day, 10 Nov 2026, is after the last day, 01 Nov 2026. Swap them and press Enter.".into()));
        assert_eq!(PERIOD_NAMES[P_ALL as usize], "All time");
        assert_eq!(PERIOD_NAMES[P_DATES as usize], "Chosen dates");
    }

    #[test]
    fn days_over_several_years_split_at_each_financial_year() {
        let parts = year_parts(date!(2024 - 06 - 15), date!(2026 - 11 - 20), Month::April);
        assert_eq!(
            parts,
            vec![
                YearPart { label: "2024-25".into(), from: date!(2024 - 06 - 15), to: date!(2025 - 03 - 31), whole: false },
                YearPart { label: "2025-26".into(), from: date!(2025 - 04 - 01), to: date!(2026 - 03 - 31), whole: true },
                YearPart { label: "2026-27".into(), from: date!(2026 - 04 - 01), to: date!(2026 - 11 - 20), whole: false },
            ]
        );
        assert_eq!(parts[1].column("Sales before GST"), "Sales before GST 2025-26");
        assert_eq!(parts[0].column("Sales before GST"), "Sales before GST 2024-25 (2024-06-15 to 2025-03-31)");
        // Inside one year, one part; a January year start splits at the new year.
        assert_eq!(year_parts(date!(2026 - 04 - 01), date!(2026 - 11 - 20), Month::April).len(), 1);
        let jan = year_parts(date!(2025 - 12 - 01), date!(2026 - 01 - 31), Month::January);
        assert_eq!(jan.iter().map(|p| (p.from, p.to)).collect::<Vec<_>>(), [(date!(2025 - 12 - 01), date!(2025 - 12 - 31)), (date!(2026 - 01 - 01), date!(2026 - 01 - 31))]);
        let rs = Paise::from_rupees;
        assert_eq!(years_text(&parts, &[rs(1_200), Paise::ZERO, rs(1_23_456) + Paise(50)]), "2024-25 ₹1,200 · 2026-27 ₹1,23,457", "a year with nothing is left out; rupees rounded");
        assert_eq!(whole_rupees(Paise(-149)), "-₹1");
    }

    #[test]
    fn file_names_say_the_period() {
        assert_eq!(period_slug(date!(2026 - 11 - 18), date!(2026 - 11 - 18)), "2026-11-18");
        assert_eq!(period_slug(date!(2026 - 10 - 01), date!(2026 - 10 - 31)), "2026-10");
        assert_eq!(period_slug(date!(2028 - 02 - 01), date!(2028 - 02 - 29)), "2028-02");
        assert_eq!(period_slug(date!(2026 - 11 - 01), date!(2026 - 11 - 19)), "2026-11-01-to-2026-11-19");
        assert_eq!(period_slug(date!(2026 - 04 - 01), date!(2026 - 11 - 19)), "2026-04-01-to-2026-11-19");
    }

    #[test]
    fn grouped_reports_say_their_cut_and_keep_their_first_names() {
        let day = date!(2026 - 03 - 31);
        let spec = |report: i32, f: &dyn Fn(&mut ReportSpec)| {
            let mut s = ReportSpec::new(report, date!(2026 - 10 - 01), date!(2026 - 10 - 31), "last month", "Last month");
            s.as_of = day;
            f(&mut s);
            (cut_title(&s), report_file_stem(&s))
        };
        let named = |t: (String, String)| (t.0, t.1.rsplit_once('-').map(|x| x.0.to_string()).unwrap_or_default());
        // Discount Watch: reason and cashier as before; every product detail named.
        assert_eq!(report_file_stem(&ReportSpec::new(1, day, day, "", "")), "discount-watch-by-reason-2026-03-31");
        assert_eq!(spec(1, &|s| s.group = 2), ("Discount Watch by item".into(), "discount-watch-by-item-2026-10".into()));
        assert_eq!(spec(1, &|s| s.group = 5), ("Discount Watch by item name".into(), "discount-watch-by-item-name-2026-10".into()));
        assert_eq!(spec(1, &|s| s.group = 2 + ItemCut::Size.index(&[])), ("Discount Watch by size".into(), "discount-watch-by-size-2026-10".into()));
        // The details the owner added come after the fixed cuts.
        let fabric = |s: &mut ReportSpec| {
            s.kinds = vec!["Fabric".into()];
            s.group = 2 + ItemCut::ALL.len() as i32;
        };
        assert_eq!(spec(1, &fabric), ("Discount Watch by fabric".into(), "discount-watch-by-fabric-2026-10".into()));
        assert_eq!(
            spec(1, &|s| {
                s.group = 2;
                s.kept = vec![Kept { cut: ItemCut::Brand, key: "p:biba".into(), name: "Biba".into() }];
            }),
            ("Brand Biba: Discount Watch".into(), "discount-watch-brand-biba-2026-10".into())
        );
        // Stock on hand starts at each size and colour, as it always listed.
        assert_eq!(spec(4, &|_| {}).0, "Stock on hand");
        assert_eq!(named(spec(4, &|s| s.stock_cut = 2)).0, "Stock on hand by brand");
        assert!(spec(4, &|s| s.stock_cut = 2).1.starts_with("stock-by-brand-"));
        assert!(spec(4, &|s| s.low_only = true).1.starts_with("stock-running-low-"));
        // Value on a date starts by item name, the year-end statement's file name.
        assert_eq!(spec(4, &|s| s.stock = 2), ("Stock valuation".into(), "stock-valuation-2026-03-31".into()));
        assert_eq!(
            spec(4, &|s| {
                s.stock = 2;
                s.val_cut = ItemCut::Size.index(&[]);
            }),
            ("Stock valuation by size".into(), "stock-valuation-by-size-2026-03-31".into())
        );
        let biba = spec(4, &|s| {
            s.stock = 2;
            s.val_cut = 0;
            s.kept = vec![Kept { cut: ItemCut::Brand, key: "p:biba".into(), name: "Biba".into() }];
        });
        assert_eq!(biba, ("Brand Biba: stock valuation".into(), "stock-valuation-brand-biba-2026-03-31".into()));
        // One item by its sizes (size curves).
        let sizes = spec(0, &|s| {
            s.sales = S_ITEMS;
            s.cut = ItemCut::Size.index(&[]);
            s.kept = vec![Kept { cut: ItemCut::Name, key: "p:kurti".into(), name: "Kurti".into() }];
        });
        assert_eq!(sizes, ("Item name Kurti: sales by size".into(), "sales-by-size-item-name-kurti-2026-10".into()));
        // Any mix of details, grouped any way (the user, 2026-11-27).
        let mix = spec(0, &|s| {
            s.sales = S_ITEMS;
            s.cut = ItemCut::Colour.index(&[]);
            s.kept = vec![Kept { cut: ItemCut::Brand, key: "p:biba".into(), name: "Biba".into() }, Kept { cut: ItemCut::Size, key: "p:m".into(), name: "M".into() }];
        });
        assert_eq!(mix, ("Brand Biba, size M: sales by colour".into(), "sales-by-colour-brand-biba-size-m-2026-10".into()));
        // Details kept only count where the report is cut by product details.
        let by_day = ReportSpec { kept: vec![Kept { cut: ItemCut::Brand, key: "p:biba".into(), name: "Biba".into() }], ..ReportSpec::new(0, day, day, "", "") };
        assert!(by_day.kept().is_empty() && by_day.only().is_empty() && by_day.kept_title().is_none());
        // Slow stock keeps its days.
        let slow = spec(4, &|s| {
            s.stock = 3;
            s.stock_cut = ItemCut::PriceRange.index(&[]);
        });
        assert_eq!(slow.0, "Slow stock by price range: no sale in 90 days");
        assert!(slow.1.starts_with("slow-stock-90-days-by-price-range-"));
        assert!(spec(4, &|s| s.stock = 3).1.starts_with("slow-stock-90-days-2"));
        // Corrections and own use has no Group by.
        assert!(!ReportSpec { stock: 1, ..ReportSpec::new(4, day, day, "", "") }.has_cut());
    }
}
