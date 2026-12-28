//! Tailoring screens: the list of orders, the tailoring business's own money, the owner's
//! jobs and measurements, a new order, and an order's page.

use retail_link::stitching::Change;
use std::cell::RefCell;
use std::rc::Rc;

use retail_domain::Paise;
use retail_domain::accounting::PaymentMode;
use retail_store::change_customer::Doc;
use retail_store::clock::{display_date, parse_date, today};
use retail_store::parties::normalize_phone;
use retail_store::sales::{CartCustomer, new_client_key};
use retail_store::tailoring_money::PaidFor;
use retail_store::tailoring::{JobField, JobInput, JobType, OrderChange, OrderDetail, OrderList, OrderSummary, TailoringOrderInput, order_status_label, parse_optional_date, same_name, status_label};
use slint::{ComponentHandle, SharedString, VecModel};
use time::{Date, Duration, Month, macros::date};

use crate::ctx::go;
use crate::{App, EventRow, JobForm, JobKind, JobView, Kpi, ListRow, Measure, OrderRow, PaidLine, Shared, Tailor, fmt, paths};

/// The owner's tabs ([`Tailor::get_view`]).
const ORDERS: i32 = 0;
const MONEY: i32 = 1;
const KINDS: i32 = 2;

/// The lists in the Orders tab, in their order on screen.
const LISTS: [OrderList; 5] = [OrderList::ToStitch, OrderList::Ready, OrderList::Owed, OrderList::HandedOver, OrderList::All];
pub const READY: i32 = 1;
pub const OWED: i32 = 2;
const ALL: i32 = 4;

/// How a customer pays, and how money goes out (a tailor paid, an advance handed back).
const MODES: [PaymentMode; 3] = [PaymentMode::Cash, PaymentMode::Upi, PaymentMode::Card];
const OUT_MODES: [PaymentMode; 3] = [PaymentMode::Cash, PaymentMode::Upi, PaymentMode::Bank];

/// What the money window is for ([`Tailor::get_pay_kind`]).
pub const ADVANCE: i32 = 0;
pub const HAND_OVER: i32 = 1;
pub const COLLECT: i32 = 2;
const PAY_TAILOR: i32 = 3;

#[derive(Default)]
struct State {
    new: NewOrder,
    /// The order the form opens to change next, when it is not for a new one.
    edit: Option<i64>,
    kind: KindForm,
    /// The order on its page.
    order: i64,
    /// The customer whose page the order was opened from, which Back returns to.
    from_customer: Option<i64>,
    /// The tailor being paid for older orders.
    worker: i64,
    /// Back from an order shows the list as it was left; the side menu opens it afresh.
    keep_list: bool,
    /// The list and its days a search was typed over, which come back when it is cleared.
    before_search: Option<(i32, i32, SharedString, SharedString)>,
}

type St = Rc<RefCell<State>>;

#[derive(Clone, Default)]
struct JobData {
    /// Its id when it is on the order being edited already.
    id: Option<i64>,
    /// The owner's job ([`JobType::id`]).
    kind: i64,
    description: String,
    fabric: String,
    charge: String,
    /// How many pieces, as typed ("" counts as 1).
    pieces: String,
    instructions: String,
    measures: Vec<(String, String)>,
    note: String,
}

impl JobData {
    /// The typed pieces, or `None` when they are not a whole number from 1 to 99.
    fn pieces(&self) -> Option<i64> {
        let t = self.pieces.trim();
        if t.is_empty() {
            return Some(1);
        }
        t.parse::<i64>().ok().filter(|n| (1..=99).contains(n))
    }
}

#[derive(Default)]
struct NewOrder {
    kinds: Vec<JobType>,
    /// The jobs on the order being edited that the owner has since renamed or taken off the
    /// list: they stay as they were booked. Their ids are below zero.
    unlisted: Vec<JobType>,
    /// The order being edited, and what is paid on it.
    editing: Option<(i64, Paise)>,
    /// That order as it was opened.
    shown: Option<OrderDetail>,
    jobs: Vec<JobData>,
    customer_id: Option<i64>,
    model: Rc<VecModel<JobForm>>,
}

/// The window for one of the owner's jobs: the job it changes (none for a new one), the job
/// on the new order it was opened from, and the measurements in it.
#[derive(Default)]
struct KindForm {
    id: Option<i64>,
    on_order: Option<usize>,
    fields: Vec<JobField>,
    /// The job as it was opened, to notice one changed on the owner's phone meanwhile.
    shown: Option<JobType>,
    /// Their names as the boxes show them, with an empty one at the end.
    boxes: Rc<VecModel<SharedString>>,
}

/// The days a list can be kept to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Days {
    Any,
    Today,
    Yesterday,
    Tomorrow,
    Week,
    Month,
    LastMonth,
    Year,
    LastYear,
    Chosen,
}

/// The choices for the day an order is ready by, which lies ahead, and for days gone by.
const AHEAD: [Days; 6] = [Days::Any, Days::Today, Days::Tomorrow, Days::Week, Days::Month, Days::Chosen];
const PAST: [Days; 7] = [Days::Any, Days::Today, Days::Yesterday, Days::Week, Days::Month, Days::LastMonth, Days::Chosen];
/// The Money tab's, which starts on this month.
const MONEY_DAYS: [Days; 9] = [Days::Today, Days::Yesterday, Days::Week, Days::Month, Days::LastMonth, Days::Year, Days::LastYear, Days::Any, Days::Chosen];
const THIS_MONTH: i32 = 3;

/// Every day a record can have.
const EVER: (Date, Date) = (date!(1900 - 01 - 01), date!(2999 - 12 - 31));

impl Days {
    fn label(self) -> &'static str {
        match self {
            Days::Any => "Any day",
            Days::Today => "Today",
            Days::Yesterday => "Yesterday",
            Days::Tomorrow => "Tomorrow",
            Days::Week => "This week",
            Days::Month => "This month",
            Days::LastMonth => "Last month",
            Days::Year => "This financial year",
            Days::LastYear => "Last financial year",
            Days::Chosen => "Chosen dates",
        }
    }

    /// Its first and last day; `None` for any day. A week runs Monday to Sunday, and a
    /// financial year April to March, as the accountant keeps it.
    fn span(self, t: Date) -> Option<(Date, Date)> {
        let day = Duration::DAY;
        match self {
            Days::Any | Days::Chosen => None,
            Days::Today => Some((t, t)),
            Days::Yesterday => Some((t - day, t - day)),
            Days::Tomorrow => Some((t + day, t + day)),
            Days::Week => {
                let monday = t - day * t.weekday().number_days_from_monday() as i32;
                Some((monday, monday + day * 6))
            }
            Days::Month => Some(month_of(t)),
            Days::LastMonth => Some(month_of(month_of(t).0 - day)),
            Days::Year => Some(year_of(t)),
            Days::LastYear => Some(year_of(year_of(t).0 - day)),
        }
    }
}

fn month_of(d: Date) -> (Date, Date) {
    let first = d - Duration::days(d.day() as i64 - 1);
    let next = first + Duration::days(31);
    (first, next - Duration::days(next.day() as i64))
}

fn year_of(d: Date) -> (Date, Date) {
    let y = if (d.month() as u8) >= 4 { d.year() } else { d.year() - 1 };
    (Date::from_calendar_date(y, Month::April, 1).unwrap_or(d), Date::from_calendar_date(y + 1, Month::March, 31).unwrap_or(d))
}

/// The days typed in the two boxes. One left empty is open on that side; both empty is any day.
fn typed_days(from: &str, to: &str) -> Result<Option<(Date, Date)>, String> {
    let first = parse_optional_date(from).map_err(|e| e.to_string())?;
    let last = parse_optional_date(to).map_err(|e| e.to_string())?;
    match (first, last) {
        (None, None) => Ok(None),
        (Some(a), Some(b)) if a > b => Err("The first day is after the last day".into()),
        (a, b) => Ok(Some((a.unwrap_or(EVER.0), b.unwrap_or(EVER.1)))),
    }
}

/// The first and last day of a choice as its boxes show them; `None` leaves what was typed.
fn day_boxes(choice: Days) -> Option<(SharedString, SharedString)> {
    match choice {
        Days::Chosen => None,
        c => Some(c.span(today()).map(|(a, b)| (display_date(a).into(), display_date(b).into())).unwrap_or_default()),
    }
}

/// A period as a saved file is named: "December 2026", "2026-27", "20 Dec 2026", or "01 Dec
/// 2026 to 15 Dec 2026".
fn period_name(days: Option<(Date, Date)>) -> String {
    let Some((from, to)) = days else { return "all time".into() };
    if from == to {
        display_date(from)
    } else if (from, to) == month_of(from) {
        format!("{} {}", from.month(), from.year())
    } else if (from, to) == year_of(from) {
        format!("{}-{:02}", from.year(), to.year() % 100)
    } else {
        match (from == EVER.0, to == EVER.1) {
            (true, _) => format!("up to {}", display_date(to)),
            (_, true) => format!("from {}", display_date(from)),
            _ => format!("{} to {}", display_date(from), display_date(to)),
        }
    }
}

fn choices(list: i32) -> &'static [Days] {
    if list <= READY { &AHEAD } else { &PAST }
}

fn choice(of: &[Days], at: i32) -> Days {
    of.get(at.max(0) as usize).copied().unwrap_or(Days::Any)
}

fn status_kind(s: &str) -> &'static str {
    match s {
        "ready" | "delivered" => "success",
        "cancelled" => "neutral",
        _ => "info",
    }
}

/// The day an order is promised, in words when it is near or past, with the kind of its pill
/// (none for a plain date).
fn due_words(due_on: &str) -> (String, &'static str) {
    let Ok(d) = parse_date(due_on) else { return (due_on.into(), "") };
    let t = today();
    if d < t {
        (format!("Late · {}", display_date(d)), "danger")
    } else if d == t {
        ("Today".into(), "warning")
    } else if d == t + Duration::DAY {
        ("Tomorrow".into(), "info")
    } else {
        (display_date(d), "")
    }
}

/// What is still to pay on an order, in a list ("₹500", "Paid"), with its kind.
pub fn left_words(o: &OrderSummary) -> (SharedString, &'static str) {
    if o.own_use {
        ("Own use".into(), "muted")
    } else if o.status == "cancelled" {
        ("–".into(), "muted")
    } else if o.total.is_zero() {
        ("No charge".into(), "muted")
    } else if o.left.0 > 0 {
        (fmt::money_short(o.left), if o.is_open() { "" } else { "warning" })
    } else {
        ("Paid".into(), "success")
    }
}

/// Opens Tailoring on one of its lists, from Home or the Money tab.
pub fn open_list(ctx: &Shared, list: i32) {
    go(ctx, "tailoring");
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    t.set_list(list);
    t.invoke_list_changed();
}

/// The Tailoring page opened: afresh from the side menu, or as it was left coming back.
fn opened(ctx: &Shared, st: &St) {
    if !std::mem::take(&mut st.borrow_mut().keep_list) {
        st.borrow_mut().before_search = None;
        let ui = ctx.ui();
        let t = ui.global::<Tailor>();
        t.set_view(ORDERS);
        t.set_search("".into());
        t.set_list(0);
        any_day(&t);
        t.set_m_day(THIS_MONTH);
        if let Some((from, to)) = day_boxes(Days::Month) {
            t.set_m_from(from);
            t.set_m_to(to);
        }
    }
    refresh(ctx);
}

/// The list on screen takes in every day again.
fn any_day(t: &Tailor) {
    t.set_day(0);
    t.set_from("".into());
    t.set_to("".into());
}

fn refresh(ctx: &Shared) {
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    if !ctx.is_owner() {
        t.set_view(ORDERS);
    }
    fill_upi(ctx);
    let store = ctx.store.borrow();
    t.set_business(store.tailoring_business().map(|b| b.name).unwrap_or_default().into());
    let n = store.tailoring_counts().unwrap_or_default();
    let counted = |name: &str, n: i64| if n > 0 { format!("{name} {n}").into() } else { SharedString::from(name) };
    t.set_lists(fmt::keep_rows(
        t.get_lists(),
        vec![counted("To stitch", n.to_stitch), counted("Ready", n.ready), counted("Money owed", n.owed), "Handed over".into(), "All".into()],
    ));
    drop(store);
    match t.get_view() {
        MONEY => fill_money(ctx, &t),
        KINDS => fill_kinds(ctx, &t),
        _ => fill_orders(ctx, &t),
    }
}

fn fill_orders(ctx: &Shared, t: &Tailor) {
    let at = t.get_list().clamp(0, ALL);
    let list = LISTS[at as usize];
    let days = choices(at);
    t.set_days(fmt::keep_rows(t.get_days(), days.iter().map(|d| d.label().into()).collect()));
    t.set_day_word(
        match list {
            OrderList::ToStitch | OrderList::Ready => "Ready by",
            OrderList::Owed | OrderList::HandedOver => "Handed over",
            OrderList::All => "Booked",
        }
        .into(),
    );
    let span = match choice(days, t.get_day()) {
        Days::Chosen => match typed_days(&t.get_from(), &t.get_to()) {
            Ok(s) => s,
            Err(e) => return ctx.toast(e, "danger"),
        },
        c => c.span(today()),
    };
    let rows = ctx.store.borrow().tailoring_orders(list, span, &t.get_search()).unwrap_or_default();
    t.set_orders(fmt::model(
        rows.iter()
            .map(|o| {
                let (day, day_kind) = match list {
                    OrderList::ToStitch => due_words(&o.due_on),
                    OrderList::Ready => (fmt::date_text(&o.due_on), ""),
                    OrderList::Owed | OrderList::HandedOver => (fmt::date_text(&o.delivered_on), ""),
                    OrderList::All => (fmt::date_text(&o.booked_on), ""),
                };
                let (left, left_kind) = left_words(o);
                OrderRow {
                    id: o.id as i32,
                    number: o.number.clone().into(),
                    customer: o.customer_name.clone().into(),
                    phone: o.customer_phone.clone().into(),
                    jobs: o.jobs.clone().into(),
                    status: order_status_label(&o.status).into(),
                    status_kind: status_kind(&o.status).into(),
                    day: day.into(),
                    day_kind: day_kind.into(),
                    left,
                    left_kind: left_kind.into(),
                }
            })
            .collect(),
    ));
}

/// The days chosen on the Money tab; `None` for all time.
fn money_days(t: &Tailor) -> Result<Option<(Date, Date)>, String> {
    match choice(&MONEY_DAYS, t.get_m_day()) {
        Days::Chosen => typed_days(&t.get_m_from(), &t.get_m_to()),
        c => Ok(c.span(today())),
    }
}

/// "₹700 cash · ₹200 UPI".
fn ways(m: &retail_store::tailoring_money::TailoringMoney) -> String {
    [("cash", m.cash), ("UPI", m.upi), ("card", m.card), ("bank", m.bank)]
        .iter()
        .filter(|(_, a)| !a.is_zero())
        .map(|(n, a)| format!("{} {n}", fmt::money_short(*a)))
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The tailoring business's own money (Tailoring module §9): what came in over the days
/// chosen, each payment under its day, and where the money is now.
fn fill_money(ctx: &Shared, t: &Tailor) {
    t.set_m_days(fmt::keep_rows(t.get_m_days(), MONEY_DAYS.iter().map(|d| d.label().into()).collect()));
    let (from, to) = match money_days(t) {
        Ok(d) => d.unwrap_or(EVER),
        Err(e) => return ctx.toast(e, "danger"),
    };
    let store = ctx.store.borrow();
    let m = store.tailoring_money(from, to).unwrap_or_default();
    let figure = |label: &str, value: Paise, note: String| Kpi { label: label.into(), value: fmt::money_short(value), note: note.into(), ..Default::default() };
    t.set_m_figures(fmt::model(vec![
        figure("Orders booked", m.booked, fmt::plural(m.orders, "order", "orders")),
        figure("Handed over", m.billed, fmt::plural(m.bills, "bill", "bills")),
        figure("Money received", m.received, ways(&m)),
    ]));
    let paid = store.stitching_payments(from, to).unwrap_or_default();
    let mut rows: Vec<ListRow> = Vec::new();
    for day in paid.chunk_by(|a, b| a.date == b.date) {
        rows.push(ListRow { id: -1, title: day_heading(&day[0].date).into(), c: fmt::money_short(day.iter().map(|p| p.amount).sum()), kind: "group".into(), ..Default::default() });
        rows.extend(day.iter().map(|p| ListRow {
            id: p.order_id as i32,
            title: p.customer.clone().into(),
            sub: format!("{} · {} · {}", p.what.label(), p.mode.label(), p.order_number).into(),
            c: fmt::money_short(p.amount),
            ..Default::default()
        }));
    }
    t.set_m_payments(fmt::model(rows));

    t.set_n_cash(fmt::money_short(m.cash_in_hand));
    t.set_n_held_word(if m.in_shop_account.is_negative() { "The shop has paid for tailoring" } else { "In the shop's UPI and bank" }.into());
    t.set_n_held(fmt::money_short(m.in_shop_account.abs()));
    t.set_n_owed(fmt::money_short(m.customers_owe));
    t.set_n_someone_owes(m.customers_owe.0 > 0);
    t.set_n_advances(fmt::money_short(m.advances_held));
    t.set_n_tailors(fmt::model(
        store
            .workers()
            .unwrap_or_default()
            .into_iter()
            .filter(|w| w.payable.0 > 0)
            .map(|w| ListRow { id: w.id as i32, title: w.name.into(), c: fmt::money_short(w.payable), ..Default::default() })
            .collect(),
    ));
}

/// "Today · Sun 20 Dec 2026".
fn day_heading(iso: &str) -> String {
    let day = fmt::day_text(iso);
    match parse_date(iso) {
        Ok(d) if d == today() => format!("Today · {day}"),
        Ok(d) if d == today() - Duration::DAY => format!("Yesterday · {day}"),
        _ => day,
    }
}

fn fill_kinds(ctx: &Shared, t: &Tailor) {
    t.set_kinds(fmt::model(
        ctx.store
            .borrow()
            .job_types()
            .unwrap_or_default()
            .into_iter()
            .map(|k| JobKind {
                id: k.id as i32,
                name: k.name.into(),
                charge: if k.default_charge.is_zero() { "–".into() } else { fmt::money_short(k.default_charge) },
                fields: if k.fields.is_empty() { "Nothing".into() } else { k.fields.join(", ").into() },
            })
            .collect(),
    ));
}

/// The shop's UPI IDs this person may take tailoring money on, in the "UPI to" menus.
fn upi_ids(ctx: &Shared) -> Vec<(i64, String)> {
    let user = ctx.actor();
    ctx.store.borrow().upi_choices(&user).unwrap_or_default().into_iter().map(|u| (u.id, u.label())).collect()
}

/// Fills the "UPI to" menus, starting on the tailoring business's own UPI ID.
fn fill_upi(ctx: &Shared) {
    let ids = upi_ids(ctx);
    let own = ctx.store.borrow().tailoring_upi().ok().flatten();
    let at = own.and_then(|o| ids.iter().position(|(i, _)| *i == o)).unwrap_or(0) as i32;
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    t.set_upi_choices(fmt::strings(ids.iter().map(|(_, l)| l.clone())));
    t.set_upi_index(at);
    t.set_b_upi_index(at);
}

/// The UPI ID chosen in a "UPI to" menu; `None` (tailoring's own) when there is no choice.
fn chosen_upi(ctx: &Shared, index: i32) -> Option<i64> {
    let ids = upi_ids(ctx);
    if ids.len() < 2 {
        return None;
    }
    ids.get(index.max(0) as usize).map(|(i, _)| *i)
}

/// Saves the tailoring book and its bills for the days chosen as two spreadsheets, for the
/// tailoring business's accountant.
fn save_book(ctx: &Shared) {
    let ui = ctx.ui();
    let days = match money_days(&ui.global::<Tailor>()) {
        Ok(d) => d,
        Err(e) => return ctx.toast(e, "danger"),
    };
    let (from, to) = days.unwrap_or(EVER);
    let label = period_name(days);
    let store = ctx.store.borrow();
    let name = store.tailoring_business().map(|b| b.name).ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "Tailoring".into());
    let lines = store.tailoring_book(from, to).unwrap_or_default();
    let bills = store.stitching_bills(from, to).unwrap_or_default();
    drop(store);
    let cell = |s: &str| if s.contains([',', '"', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() };
    let mut book = String::from("Date,Entry,Narration,Account,Debit,Credit\n");
    for l in &lines {
        book.push_str(&format!("{},{},{},{},{},{}\n", l.date, l.entry, cell(&l.narration), cell(&l.account), l.debit.to_plain(), l.credit.to_plain()));
    }
    let mut bl = String::from("Bill,Date,Customer,Order,Total,Still owed,Status\n");
    for b in &bills {
        bl.push_str(&format!("{},{},{},{},{},{},{}\n", b.bill.number, b.bill.date, cell(&b.bill.customer_name), b.order_number, b.bill.total.to_plain(), b.due_left.to_plain(), b.bill.status));
    }
    let dir = crate::paths::bills_dir().join(&name);
    let r = std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(dir.join(format!("{name} book {label}.csv")), book))
        .and_then(|_| std::fs::write(dir.join(format!("{name} bills {label}.csv")), bl));
    match r {
        Ok(()) => ctx.toast(format!("Saved the {name} book and bills for {label} in {}", dir.display()), "success"),
        Err(e) => ctx.toast(format!("Could not save: {e}"), "danger"),
    }
}

/// Rupees for a box to type in: "500", "249.50", nothing for none.
fn plain(p: Paise) -> String {
    if p.is_zero() { String::new() } else { p.to_plain().trim_end_matches(".00").to_string() }
}

fn push_jobs(ctx: &Shared, st: &St) {
    let s = st.borrow();
    let n = &s.new;
    n.model.set_vec(
        n.jobs
            .iter()
            .map(|j| JobForm {
                type_index: n.kinds.iter().position(|k| k.id == j.kind).map_or(-1, |i| i as i32),
                description: j.description.clone().into(),
                fabric: if j.fabric == "shop" { 1 } else { 0 },
                charge: j.charge.clone().into(),
                pieces: j.pieces.clone().into(),
                instructions: j.instructions.clone().into(),
                measures: fmt::model(j.measures.iter().map(|(n, v)| Measure { name: n.clone().into(), value: v.clone().into() }).collect()),
                note: j.note.clone().into(),
                listed: j.kind > 0,
                title: job_title(j.pieces().unwrap_or(1), n.kinds.iter().find(|k| k.id == j.kind).map_or("", |k| k.name.as_str()), &j.description).into(),
            })
            .collect::<Vec<_>>(),
    );
    ctx.ui().global::<Tailor>().set_jobs(n.model.clone().into());
    show_sum(ctx, n);
}

/// What the order comes to, what is paid on it, and what is left to collect.
fn show_sum(ctx: &Shared, n: &NewOrder) {
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    let total: Paise = n.jobs.iter().filter_map(|j| Paise::parse(&j.charge).ok().map(|c| Paise(c.0 * j.pieces().unwrap_or(1)))).sum();
    let advance = match n.editing {
        Some((_, paid)) => paid,
        None => Paise::parse(&t.get_advance()).unwrap_or(Paise::ZERO).max(Paise::ZERO),
    };
    t.set_total(fmt::money_short(total));
    t.set_advance_shown(fmt::money_short(advance));
    t.set_left(fmt::money_short((total - advance).max(Paise::ZERO)));
}

/// The owner's jobs to choose from, then "Add a job…" for the owner.
fn load_kinds(ctx: &Shared, st: &St) {
    let mut kinds = ctx.store.borrow().job_types().unwrap_or_default();
    kinds.extend(st.borrow().new.unlisted.iter().cloned());
    let mut names: Vec<String> = kinds.iter().map(|k| k.name.clone()).collect();
    if ctx.is_owner() {
        names.push("Add a job…".into());
    }
    ctx.ui().global::<Tailor>().set_job_types(fmt::strings(names));
    st.borrow_mut().new.kinds = kinds;
}

/// An empty job of one of the owner's kinds, with its usual charge and the customer's last
/// measurements for it.
fn blank_job(ctx: &Shared, n: &NewOrder, kind: i64) -> JobData {
    let mut j = JobData { kind, fabric: "customer".into(), pieces: "1".into(), ..Default::default() };
    let Some(k) = n.kinds.iter().find(|k| k.id == kind) else { return j };
    j.charge = plain(k.default_charge);
    j.measures = k.fields.iter().map(|f| (f.clone(), String::new())).collect();
    if let Some(cid) = n.customer_id
        && let Ok(Some((taken, last))) = ctx.store.borrow().last_measurements(cid, &k.name)
    {
        let mut filled = false;
        for (name, value) in &mut j.measures {
            if let Some((_, v)) = last.iter().find(|(n, _)| same_name(n, name)) {
                *value = v.clone();
                filled = true;
            }
        }
        if filled {
            j.note = format!("Filled from {}", fmt::date_text(&taken));
        }
    }
    j
}

fn start_new(ctx: &Shared, st: &St) {
    fill_upi(ctx);
    {
        let n = &mut st.borrow_mut().new;
        n.editing = None;
        n.unlisted.clear();
    }
    load_kinds(ctx, st);
    {
        let n = &mut st.borrow_mut().new;
        n.customer_id = None;
        let first = blank_job(ctx, n, n.kinds.first().map_or(0, |k| k.id));
        n.jobs = vec![first];
    }
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    for set in [Tailor::set_phone, Tailor::set_name, Tailor::set_found, Tailor::set_trial, Tailor::set_advance, Tailor::set_notes, Tailor::set_error] {
        set(&t, "".into());
    }
    t.set_editing("".into());
    t.set_edit_done(false);
    t.set_due(display_date(today() + Duration::days(7)).into());
    t.set_own_use(false);
    t.set_advance_mode(0);
    t.set_kw_open(false);
    push_jobs(ctx, st);
}

/// A job in one line: "2 Blouse – from the indigo saree's blouse piece".
fn job_title(pieces: i64, job: &str, description: &str) -> String {
    let name = retail_store::tailoring::pieces_label(pieces, job);
    if description.is_empty() { name } else { format!("{name} – {description}") }
}

/// The form filled with an order to change it.
fn start_edit(ctx: &Shared, st: &St, id: i64) {
    let o = match ctx.store.borrow().tailoring_order(id) {
        Ok(o) => o,
        Err(e) => return ctx.error(&e),
    };
    let s = &o.summary;
    let listed = ctx.store.borrow().job_types().unwrap_or_default();
    {
        let n = &mut st.borrow_mut().new;
        n.editing = Some((id, s.advance));
        n.customer_id = o.customer_id;
        n.unlisted.clear();
        n.jobs = o
            .jobs
            .iter()
            .map(|j| {
                let known = listed.iter().chain(&n.unlisted).find(|k| k.name == j.job_type).cloned();
                let kind = known.unwrap_or_else(|| {
                    let k = JobType { id: -(n.unlisted.len() as i64) - 1, name: j.job_type.clone(), fields: Vec::new(), default_charge: Paise::ZERO };
                    n.unlisted.push(k.clone());
                    k
                });
                // What the owner measures, in the usual order, then what only this order has.
                let mut taken = j.measurements.clone();
                let mut measures: Vec<(String, String)> = kind
                    .fields
                    .iter()
                    .map(|f| taken.iter().position(|(name, _)| same_name(name, f)).map(|i| taken.remove(i)).unwrap_or_else(|| (f.clone(), String::new())))
                    .collect();
                measures.append(&mut taken);
                JobData {
                    id: Some(j.id),
                    kind: kind.id,
                    description: j.description.clone(),
                    fabric: j.fabric_source.clone(),
                    charge: plain(j.charge),
                    pieces: j.pieces.to_string(),
                    instructions: j.instructions.clone(),
                    measures,
                    note: String::new(),
                }
            })
            .collect();
    }
    st.borrow_mut().new.shown = Some(o.clone());
    load_kinds(ctx, st);
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    let done = s.status == "delivered";
    t.set_editing(format!("{} {}", if done { "Edit measurements" } else { "Edit order" }, s.number).into());
    t.set_edit_who([s.customer_name.as_str(), s.customer_phone.as_str()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ").into());
    t.set_edit_done(done);
    t.set_own_use(s.own_use);
    t.set_trial(if s.trial_on.is_empty() { "".into() } else { fmt::date_text(&s.trial_on).into() });
    t.set_due(fmt::date_text(&s.due_on).into());
    t.set_notes(o.notes.clone().into());
    t.set_error("".into());
    t.set_kw_open(false);
    push_jobs(ctx, st);
    // The first measurement has the keyboard once the form is on screen.
    let w = Rc::downgrade(ctx);
    slint::Timer::single_shot(std::time::Duration::from_millis(60), move || {
        if let Some(c) = w.upgrade() {
            c.ui().global::<crate::Nav>().invoke_go("job-measure".into());
        }
    });
}

/// Opens the window for one of the owner's jobs, or for a new one.
fn open_kind(ctx: &Shared, st: &St, id: Option<i64>, on_order: Option<usize>) {
    let kinds = ctx.store.borrow().job_types().unwrap_or_default();
    let kind = id.and_then(|id| kinds.iter().find(|k| k.id == id));
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    t.set_kw_new(kind.is_none());
    t.set_kw_can_remove(kind.is_some() && on_order.is_none() && kinds.len() > 1);
    t.set_kw_sure(false);
    t.set_kw_name(kind.map(|k| k.name.clone()).unwrap_or_default().into());
    t.set_kw_charge(kind.map(|k| plain(k.default_charge)).unwrap_or_default().into());
    t.set_kw_like_names(fmt::strings(std::iter::once("None".to_string()).chain(kinds.iter().map(|k| k.name.clone()))));
    t.set_kw_like(0);
    t.set_kw_error("".into());
    {
        let k = &mut st.borrow_mut().kind;
        k.id = kind.map(|k| k.id);
        k.on_order = on_order;
        k.shown = kind.cloned();
        k.fields = kind.map(|k| k.fields.iter().map(|f| JobField { was: f.clone(), name: f.clone() }).collect()).unwrap_or_default();
    }
    show_fields(ctx, st);
    t.set_kw_open(true);
}

/// Puts the measurements in their boxes, with an empty one at the end for one more.
fn show_fields(ctx: &Shared, st: &St) {
    let s = st.borrow();
    s.kind.boxes.set_vec(s.kind.fields.iter().map(|f| f.name.clone().into()).chain(std::iter::once(SharedString::new())).collect::<Vec<_>>());
    ctx.ui().global::<Tailor>().set_kw_fields(s.kind.boxes.clone().into());
}

/// Saves the job in its window. On a new order, the job it was opened from becomes this one,
/// and what was typed in it stays.
fn save_kind(ctx: &Shared, st: &St) {
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    let typed = t.get_kw_charge();
    let charge = match typed.trim() {
        "" => Ok(Paise::ZERO),
        c => Paise::parse(c),
    };
    let charge = match charge {
        Ok(c) => c,
        Err(e) => return t.set_kw_error(format!("Usual charge: {e}").into()),
    };
    let (id, on_order, fields, shown) = {
        let k = &st.borrow().kind;
        (k.id, k.on_order, k.fields.clone(), k.shown.clone())
    };
    if id.is_some() && !ctx.store.borrow().job_types().unwrap_or_default().iter().any(|k| Some(k) == shown.as_ref()) {
        return t.set_kw_error("Changed on the phone. Close this and open it again".into());
    }
    let owner = ctx.actor();
    let saved = ctx.store.borrow_mut().save_job_type(&owner, id, &t.get_kw_name(), charge, &fields);
    let kind = match saved {
        Ok(k) => k,
        Err(e) => return t.set_kw_error(e.to_string().into()),
    };
    t.set_kw_open(false);
    match on_order {
        Some(job) => {
            let before = st.borrow().new.kinds.iter().find(|k| k.id == kind).map(|k| k.default_charge);
            load_kinds(ctx, st);
            let n = &mut st.borrow_mut().new;
            if id.is_none() {
                let mut j = blank_job(ctx, n, kind);
                if let Some(old) = n.jobs.get_mut(job) {
                    keep_typed(&mut j, old);
                    *old = j;
                }
            } else {
                kind_changed(ctx, n, kind, &fields, before);
            }
        }
        None => refresh(ctx),
    }
    if on_order.is_some() {
        push_jobs(ctx, st);
    }
    ctx.toast("Saved. New orders use it from now on", "success");
}

/// The order being typed follows a job whose measurements changed, and keeps what is typed.
fn kind_changed(ctx: &Shared, n: &mut NewOrder, kind: i64, fields: &[JobField], charge: Option<Paise>) {
    let fresh = blank_job(ctx, n, kind);
    for j in n.jobs.iter_mut().filter(|j| j.kind == kind) {
        let mut measures = fresh.measures.clone();
        for (name, value) in &mut measures {
            let was = fields.iter().find(|f| same_name(&f.name, name)).map(|f| f.was.clone()).unwrap_or_default();
            if let Some((_, v)) = j.measures.iter().find(|(n, _)| same_name(n, name) || same_name(n, &was)) {
                *value = v.clone();
            }
        }
        // An order's own measurements stay on it, whatever is measured from now on.
        if n.editing.is_some() {
            let gone = |name: &str| !fields.iter().any(|f| same_name(&f.was, name)) && !measures.iter().any(|(m, _)| same_name(m, name));
            let own: Vec<_> = j.measures.iter().filter(|(name, v)| !v.trim().is_empty() && gone(name)).cloned().collect();
            measures.extend(own);
        }
        j.measures = measures;
        if charge.is_some_and(|b| j.charge.trim() == plain(b)) {
            j.charge = fresh.charge.clone();
        }
    }
}

thread_local! {
    /// The pages' state, for what the owner's phone changes behind them.
    static OPEN: RefCell<std::rc::Weak<RefCell<State>>> = RefCell::default();
}

/// Something was saved from the owner's phone: the page that is open follows. An order being
/// typed takes new numbers only where nothing else was typed.
pub fn changed_on_phone(ctx: &Shared, change: &Change, id: i64) {
    let Some(st) = OPEN.with(|o| o.borrow().upgrade()) else { return };
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    match ui.global::<App>().get_page().as_str() {
        "tailoring" => refresh(ctx),
        // A window over the order keeps what is typed in it; the order is read again after.
        "tailoring-detail" if st.borrow().order == id && matches!(change, Change::MeasureJob { .. }) && !t.get_pay_open() && !t.get_date_open() && !t.get_cancel_open() => {
            open_order(ctx, &st, id);
        }
        "tailoring-new" => {
            let followed = match change {
                Change::Measure { garment, shown, taken, .. } => measured_on_phone(ctx, &st, id, garment.parse().unwrap_or(0), shown, taken),
                Change::Garment { points, .. } => {
                    let before = st.borrow().new.kinds.iter().find(|k| k.id == id).map(|k| k.default_charge);
                    load_kinds(ctx, &st);
                    let fields: Vec<JobField> = points.iter().map(|(was, name)| JobField { was: was.clone(), name: retail_store::tailoring::point_name(name) }).collect();
                    kind_changed(ctx, &mut st.borrow_mut().new, id, &fields, before);
                    true
                }
                Change::RemoveGarment { .. } => {
                    // The order keeps the job it is on, as one booked before does.
                    let n = &mut st.borrow_mut().new;
                    if let Some(k) = n.kinds.iter().find(|k| k.id == id).filter(|_| n.jobs.iter().any(|j| j.kind == id)).cloned() {
                        let kept = -(n.unlisted.len() as i64) - 1;
                        n.unlisted.push(JobType { id: kept, ..k });
                        n.jobs.iter_mut().filter(|j| j.kind == id).for_each(|j| j.kind = kept);
                    }
                    true
                }
                Change::MeasureJob { .. } => false,
            };
            if followed {
                load_kinds(ctx, &st);
                push_jobs(ctx, &st);
            }
        }
        _ => {}
    }
}

/// The customer of the new order being typed was measured on the phone.
fn measured_on_phone(ctx: &Shared, st: &St, customer: i64, garment: i64, shown: &[(String, String)], taken: &[(String, String)]) -> bool {
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    let mut s = st.borrow_mut();
    let n = &mut s.new;
    if n.editing.is_some() {
        return false;
    }
    if n.customer_id.is_none() {
        // Someone new, made a customer by the phone.
        let typed = normalize_phone(&t.get_phone());
        let Some(c) = ctx.store.borrow().customer_by_phone(&typed).ok().flatten().filter(|c| c.id == customer) else { return false };
        n.customer_id = Some(c.id);
        t.set_name(c.name.into());
        t.set_found("Existing customer".into());
    }
    if n.customer_id != Some(customer) {
        return false;
    }
    let of = |all: &[(String, String)], name: &str| all.iter().find(|(m, _)| same_name(m, name)).map(|(_, v)| v.clone()).unwrap_or_default();
    for j in n.jobs.iter_mut().filter(|j| j.kind == garment) {
        for (name, value) in &mut j.measures {
            if value.trim().is_empty() || *value == of(shown, name) {
                *value = of(taken, name);
            }
        }
        j.note = "Measured on the phone".into();
    }
    true
}

/// What was typed for a job stays when it becomes another kind of job.
fn keep_typed(now: &mut JobData, old: &JobData) {
    now.id = old.id;
    (now.description, now.fabric, now.pieces, now.instructions) = (old.description.clone(), old.fabric.clone(), old.pieces.clone(), old.instructions.clone());
}

/// The customer's mobile as it is saved now, for an order booked before it was corrected.
fn phone_now(store: &retail_store::Store, o: &OrderDetail) -> String {
    let saved = o.customer_id.and_then(|id| store.customer(id).ok()).map(|c| c.phone).filter(|p| !p.is_empty());
    saved.unwrap_or_else(|| o.summary.customer_phone.clone())
}

/// Fills an order's page and opens it.
fn open_order(ctx: &Shared, st: &St, id: i64) {
    fill_upi(ctx);
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    let store = ctx.store.borrow();
    let Ok(o) = store.tailoring_order(id) else { return };
    let s = &o.summary;
    {
        let mut st = st.borrow_mut();
        st.order = id;
        match ui.global::<App>().get_page().as_str() {
            "tailoring-detail" => {}
            // Back from changing it.
            "tailoring-new" if st.new.editing.is_some() => {}
            "customer-detail" => st.from_customer = o.customer_id,
            _ => st.from_customer = None,
        }
    }
    let open = s.is_open();
    t.set_d_customer(s.customer_name.clone().into());
    t.set_d_id(id as i32);
    t.set_d_phone(phone_now(&store, &o).into());
    // Own use is the owner's alone to change, and is for nobody else.
    t.set_d_can_edit(s.status != "cancelled" && (!s.own_use || ctx.is_owner()));
    t.set_d_can_rename(store.customer_change_check(Doc::Order(id)).is_ok_and(|k| k.blocked.is_none()));
    t.set_d_status(order_status_label(&s.status).into());
    t.set_d_status_code(s.status.clone().into());
    t.set_d_status_kind(status_kind(&s.status).into());
    t.set_d_open(open);
    let (day, kind) = match s.status.as_str() {
        "ready" | "delivered" | "cancelled" => (String::new(), ""),
        _ => match due_words(&s.due_on) {
            (late, "danger") => (late, "danger"),
            (day, "") => (format!("Ready by {day}"), "neutral"),
            (day, near) => (format!("Ready by {}", day.to_lowercase()), near),
        },
    };
    t.set_d_day(day.into());
    t.set_d_day_kind(kind.into());
    let bill = o.invoice_id.and_then(|i| store.invoice(i).ok());
    let on = |what: &str, day: &str| if day.is_empty() { String::new() } else { format!("{what} {}", fmt::date_text(day)) };
    let info = [
        s.number.clone(),
        s.customer_phone.clone(),
        if s.status == "delivered" { String::new() } else { on("Booked", &s.booked_on) },
        if open { on("Trial", &s.trial_on) } else { String::new() },
        if s.status == "ready" { on("Promised for", &s.due_on) } else { String::new() },
        if s.status == "delivered" { on("Handed over", &s.delivered_on) } else { String::new() },
        bill.as_ref().map(|b| format!("Bill {}", b.number)).unwrap_or_default(),
        if s.own_use { "Own use, not charged".into() } else if s.total.is_zero() { "No charge".into() } else { String::new() },
    ];
    // A line breaks between them, never inside one.
    t.set_d_info(info.into_iter().filter(|x| !x.is_empty()).map(|x| x.replace(' ', "\u{a0}")).collect::<Vec<_>>().join(" · ").into());
    t.set_d_bill(o.invoice_id.unwrap_or(0) as i32);

    let charged = !s.own_use && !s.total.is_zero();
    t.set_d_charged(charged);
    t.set_d_total(fmt::money_short(s.total));
    let mut paid: Vec<PaidLine> = store
        .order_payments(id)
        .unwrap_or_default()
        .iter()
        .map(|p| PaidLine { what: p.what.label().into(), when: format!("{} · {}", fmt::date_text(&p.date), p.mode.label()).into(), amount: fmt::money_short(p.amount) })
        .collect();
    if paid.is_empty() {
        paid.push(PaidLine { what: PaidFor::Advance.label().into(), when: "".into(), amount: fmt::money_short(Paise::ZERO) });
    }
    t.set_d_paid(fmt::model(paid));
    let owed = s.status == "delivered" && s.left.0 > 0;
    let (word, left, kind) = if s.status == "cancelled" {
        ("", "Nothing to collect".into(), "")
    } else if s.left.0 <= 0 {
        ("", "Paid in full".into(), "success")
    } else if owed {
        ("Still owed", fmt::money_short(s.left), "warning")
    } else {
        ("To collect", fmt::money_short(s.left), "")
    };
    t.set_d_left_word(word.into());
    t.set_d_left(left);
    t.set_d_left_kind(kind.into());
    t.set_d_owed(owed);

    t.set_d_notes(o.notes.clone().into());
    t.set_d_jobs(fmt::model(
        o.jobs
            .iter()
            .map(|j| JobView {
                title: job_title(j.pieces, &j.job_type, &j.description).into(),
                fabric: if j.fabric_source == "shop" { "Cloth bought in our shop".into() } else { "Customer's own cloth".into() },
                charge: if s.own_use {
                    "".into()
                } else if j.pieces > 1 {
                    format!("{} ({} × {})", fmt::money_short(j.line_charge()), j.pieces, fmt::money_short(j.charge)).into()
                } else {
                    fmt::money_short(j.charge)
                },
                measures: fmt::model(j.measurements.iter().map(|(n, v)| Measure { name: n.clone().into(), value: v.clone().into() }).collect()),
                instructions: j.instructions.clone().into(),
            })
            .collect(),
    ));
    t.set_d_events(fmt::model(
        o.events
            .iter()
            .enumerate()
            .rev()
            .map(|(i, (status, note, at))| {
                // Booked again after the first is Ready undone.
                let what = if i > 0 && status == "booked" && note.is_empty() { "Not ready yet" } else { status_label(status) };
                EventRow {
                    when: format!("{} {}", fmt::date_text(at.get(..10).unwrap_or("")), at.get(11..16).unwrap_or("")).into(),
                    what: if note.is_empty() { what.into() } else { format!("{what} – {note}").into() },
                }
            })
            .collect(),
    ));

    t.set_new_due(fmt::date_text(&s.due_on).into());
    t.set_cancel_reason("".into());
    t.set_cancel_back(if s.advance.0 > 0 { fmt::money_short(s.advance) } else { "".into() });
    // The advance goes back the way it came in, unless another way is chosen.
    t.set_refund_mode(match store.advance_mode(id).ok().flatten() {
        Some(PaymentMode::Upi) => 1,
        Some(PaymentMode::Bank) | Some(PaymentMode::Card) => 2,
        _ => 0,
    });
    t.set_dialog_error("".into());
    drop(store);
    go(ctx, "tailoring-detail");
}

/// Opens the window that takes money on the order shown: an advance, at hand over, or what
/// was still owed.
fn open_pay(ctx: &Shared, st: &St, kind: i32) {
    let Ok(o) = ctx.store.borrow().tailoring_order(st.borrow().order) else { return };
    let s = &o.summary;
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    let (title, button) = match kind {
        ADVANCE => (format!("Advance from {}", s.customer_name), "Save the advance"),
        HAND_OVER => (format!("Hand over to {}", s.customer_name), "Hand over"),
        _ => (format!("Collect from {}", s.customer_name), "Save"),
    };
    t.set_pay_kind(kind);
    t.set_pay_title(title.into());
    t.set_pay_button(button.into());
    t.set_pay_money(s.left.0 > 0);
    t.set_pay_modes(fmt::strings(MODES.iter().map(|m| m.label().to_string())));
    t.set_pay_mode(0);
    t.set_pay_amount(if kind == ADVANCE { "".into() } else { plain(s.left).into() });
    t.set_pay_slip(true);
    t.set_dialog_error("".into());
    show_rest(ctx, st);
    t.set_pay_open(true);
}

/// What the amount typed leaves to pay, said before it is saved.
fn show_rest(ctx: &Shared, st: &St) {
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    let kind = t.get_pay_kind();
    let typed = t.get_pay_amount();
    let amount = if typed.trim().is_empty() { Some(Paise::ZERO) } else { Paise::parse(&typed).ok() };
    let left = ctx.store.borrow().tailoring_order(st.borrow().order).map(|o| o.summary.left).unwrap_or_default();
    let (note, note_kind) = match amount {
        _ if kind == PAY_TAILOR || !t.get_pay_money() => (String::new(), ""),
        None => (String::new(), ""),
        Some(a) if a > left => (format!("Only {} is left to pay", fmt::money_short(left)), "danger"),
        Some(a) if a == left => ("Paid in full".into(), "success"),
        Some(_) if kind == ADVANCE && typed.trim().is_empty() => (String::new(), ""),
        Some(a) if kind == ADVANCE => (format!("{} left to collect", fmt::money_short(left - a)), "info"),
        Some(a) => (format!("{} will still be owed", fmt::money_short(left - a)), "warning"),
    };
    t.set_pay_note(note.into());
    t.set_pay_note_kind(note_kind.into());
}

/// Saves the money in the window. Handing over prints nothing (the user, 2026-12-20: "waste
/// of paper"): the bill is saved, and its print buttons are on the order's page.
fn save_pay(ctx: &Shared, st: &St) {
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    let kind = t.get_pay_kind();
    let typed = t.get_pay_amount();
    let amount = if !t.get_pay_money() || typed.trim().is_empty() {
        Paise::ZERO
    } else {
        match Paise::parse(&typed) {
            Ok(a) => a,
            Err(e) => return t.set_dialog_error(e.to_string().into()),
        }
    };
    let at = t.get_pay_mode().clamp(0, 2) as usize;
    let user = ctx.actor();
    if kind == PAY_TAILOR {
        let worker = st.borrow().worker;
        let paid = ctx.store.borrow_mut().pay_worker(&user, worker, OUT_MODES[at], amount, "");
        return match paid {
            Ok(_) => {
                t.set_pay_open(false);
                refresh(ctx);
                ctx.toast(format!("Paid {}", fmt::money_short(amount)), "success");
            }
            Err(e) => t.set_dialog_error(e.to_string().into()),
        };
    }
    let mode = MODES[at];
    let upi = if mode == PaymentMode::Upi { chosen_upi(ctx, t.get_upi_index()) } else { None };
    let id = st.borrow().order;
    let done = match kind {
        // No advance: nothing to record, only the slip to print (the user, 2026-12-27). Left
        // blank it may have been forgotten, so 0 has to be typed.
        ADVANCE if typed.trim().is_empty() => return t.set_dialog_error("Enter the amount received, or 0 for no advance".into()),
        ADVANCE if amount.is_zero() => Ok("No advance taken".to_string()),
        ADVANCE => ctx.store.borrow_mut().add_tailoring_advance_to(&user, id, mode, amount, upi).map(|_| format!("Advance of {} saved", fmt::money_short(amount))),
        HAND_OVER => {
            let pays = if amount.is_zero() { vec![] } else { vec![(mode, amount)] };
            let bill = ctx.store.borrow_mut().deliver_tailoring_order_to(&user, id, &pays, &new_client_key(), upi);
            bill.map(|b| b.map(|b| format!("Handed over. Bill {} is saved", b.number)).unwrap_or_else(|| "Handed over".into()))
        }
        _ => ctx.store.borrow_mut().collect_stitching_due(&user, id, mode, amount, upi).map(|_| format!("Received {}", fmt::money_short(amount))),
    };
    match done {
        Ok(said) => {
            t.set_pay_open(false);
            open_order(ctx, st, id);
            if kind == ADVANCE && t.get_pay_slip() {
                // The slip with what is left now; its own message says it is printing.
                crate::print::print_slip(ctx, id);
            } else {
                ctx.toast(said, "success");
            }
        }
        Err(e) => t.set_dialog_error(e.to_string().into()),
    }
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn wire(ctx: &Shared) {
    let st: St = Rc::new(RefCell::new(State::default()));
    OPEN.with(|o| *o.borrow_mut() = Rc::downgrade(&st));
    let s = st.clone();
    ctx.on_page("tailoring", move |c| opened(c, &s));
    let s = st.clone();
    ctx.on_page("tailoring-new", move |c| {
        let edit = s.borrow_mut().edit.take();
        match edit {
            Some(id) => start_edit(c, &s, id),
            None => start_new(c, &s),
        }
    });
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    wire_lists(ctx, &st, &t);
    wire_kinds(ctx, &st, &t);
    wire_new(ctx, &st, &t);
    wire_order(ctx, &st, &t);
}

/// The Tailoring page: its lists, its days, and the tailoring business's money.
fn wire_lists(ctx: &Shared, st: &St, t: &Tailor) {
    let c = ctx.clone();
    t.on_view_changed(move || refresh(&c));
    let (c, s) = (ctx.clone(), st.clone());
    t.on_back(move || {
        let customer = s.borrow_mut().from_customer.take();
        match customer {
            Some(id) => crate::people::open_customer(&c, id),
            None => {
                s.borrow_mut().keep_list = true;
                go(&c, "tailoring");
            }
        }
    });
    let (c, s) = (ctx.clone(), st.clone());
    t.on_list_changed(move || {
        s.borrow_mut().before_search = None;
        any_day(&c.ui().global::<Tailor>());
        refresh(&c);
    });
    // A search looks through every order, whatever list is open; clearing it brings the list
    // back.
    let (c, s) = (ctx.clone(), st.clone());
    t.on_search_changed(move || {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let before = s.borrow_mut().before_search.take();
        if t.get_search().trim().is_empty() {
            if let Some((list, day, from, to)) = before {
                t.set_list(list);
                t.set_day(day);
                t.set_from(from);
                t.set_to(to);
            }
        } else if before.is_some() {
            s.borrow_mut().before_search = before;
        } else if (t.get_list(), t.get_day()) != (ALL, 0) {
            s.borrow_mut().before_search = Some((t.get_list(), t.get_day(), t.get_from(), t.get_to()));
            t.set_list(ALL);
            any_day(&t);
        }
        refresh(&c);
    });
    let (c, s) = (ctx.clone(), st.clone());
    t.on_search_enter(move || {
        let found = c.ui().global::<Tailor>().get_orders();
        if slint::Model::row_count(&found) == 1
            && let Some(o) = slint::Model::row_data(&found, 0)
        {
            open_order(&c, &s, o.id as i64);
        }
    });
    let c = ctx.clone();
    t.on_day_changed(move || {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        if let Some((from, to)) = day_boxes(choice(choices(t.get_list()), t.get_day())) {
            t.set_from(from);
            t.set_to(to);
        }
        refresh(&c);
    });
    let (c, s) = (ctx.clone(), st.clone());
    t.on_open(move |id| open_order(&c, &s, id as i64));

    let c = ctx.clone();
    t.on_m_day_changed(move || {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        if let Some((from, to)) = day_boxes(choice(&MONEY_DAYS, t.get_m_day())) {
            t.set_m_from(from);
            t.set_m_to(to);
        }
        refresh(&c);
    });
    let c = ctx.clone();
    t.on_see_owed(move || open_list(&c, OWED));
    let c = ctx.clone();
    t.on_save_book(move || save_book(&c));
    let (c, s) = (ctx.clone(), st.clone());
    t.on_pay_tailor(move |id| {
        let w = c.store.borrow().workers().ok().and_then(|ws| ws.into_iter().find(|w| w.id == id as i64));
        let Some(w) = w else { return };
        s.borrow_mut().worker = w.id;
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        t.set_pay_kind(PAY_TAILOR);
        t.set_pay_title(format!("Pay {}, you owe {}", w.name, fmt::money_short(w.payable)).into());
        t.set_pay_button("Save".into());
        t.set_pay_money(true);
        t.set_pay_modes(fmt::strings(OUT_MODES.iter().map(|m| m.label().to_string())));
        t.set_pay_mode(0);
        t.set_pay_amount(plain(w.payable).into());
        t.set_pay_note("".into());
        t.set_dialog_error("".into());
        t.set_pay_open(true);
    });
    let c = ctx.clone();
    t.on_move_cash(move || {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let amount = match Paise::parse(&t.get_mv_amount()) {
            Ok(a) => a,
            Err(e) => return t.set_dialog_error(e.to_string().into()),
        };
        let how = retail_store::tailoring_money::CashMove::at(t.get_mv_how());
        let owner = c.actor();
        let done = c.store.borrow_mut().move_tailoring_cash(&owner, how, amount, &t.get_mv_note());
        match done {
            Ok(()) => {
                t.set_mv_open(false);
                refresh(&c);
                c.toast(format!("Moved {} of tailoring cash", fmt::money_short(amount)), "success");
            }
            Err(e) => t.set_dialog_error(e.to_string().into()),
        }
    });

    let c = ctx.clone();
    t.on_open_business(move || {
        let b = c.store.borrow().tailoring_business().unwrap_or_default();
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        t.set_b_name(b.name.into());
        t.set_b_phone(b.phone.into());
        t.set_b_address(b.address.into());
        t.set_dialog_error("".into());
        t.set_bz_open(true);
    });
    let c = ctx.clone();
    t.on_save_business(move || {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let b = retail_store::tailoring_money::TailoringBusiness {
            name: t.get_b_name().to_string(),
            phone: t.get_b_phone().to_string(),
            address: t.get_b_address().to_string(),
            upi_id: chosen_upi(&c, t.get_b_upi_index()).or_else(|| c.store.borrow().tailoring_upi().ok().flatten()),
        };
        let owner = c.actor();
        let r = c.store.borrow_mut().save_tailoring_business(&owner, &b);
        match r {
            Ok(()) => {
                t.set_bz_open(false);
                refresh(&c);
                c.toast(format!("Slips and stitching bills now carry the name {}", b.name.trim()), "success");
            }
            Err(e) => t.set_dialog_error(e.to_string().into()),
        }
    });
}

/// The owner's own jobs, and the window that adds or changes one (the user, 2026-12-20).
fn wire_kinds(ctx: &Shared, st: &St, t: &Tailor) {
    let (c, s) = (ctx.clone(), st.clone());
    t.on_kind_open(move |id| open_kind(&c, &s, Some(id as i64).filter(|i| *i > 0), None));
    let c = ctx.clone();
    t.on_kind_move(move |id, up| {
        let owner = c.actor();
        let moved = c.store.borrow_mut().move_job_type(&owner, id as i64, up);
        match moved {
            Ok(()) => refresh(&c),
            Err(e) => c.error(&e),
        }
    });
    let (c, s) = (ctx.clone(), st.clone());
    t.on_kw_like_changed(move || {
        let at = c.ui().global::<Tailor>().get_kw_like();
        let like = if at > 0 { c.store.borrow().job_types().unwrap_or_default().into_iter().nth(at as usize - 1) } else { None };
        s.borrow_mut().kind.fields = like.map(|k| k.fields).unwrap_or_default().into_iter().map(|name| JobField { was: String::new(), name }).collect();
        show_fields(&c, &s);
    });
    let s = st.clone();
    t.on_kw_edit(move |i, name| {
        let k = &mut s.borrow_mut().kind;
        match k.fields.get_mut(i as usize) {
            Some(f) => f.name = name.to_string(),
            // Typing in the empty box adds the measurement, and an empty box after it.
            None => {
                k.fields.push(JobField { was: String::new(), name: name.to_string() });
                k.boxes.push(SharedString::new());
            }
        }
    });
    let (c, s) = (ctx.clone(), st.clone());
    t.on_kw_move(move |i, up| {
        let i = i as usize;
        let to = if up { i.wrapping_sub(1) } else { i + 1 };
        {
            let fields = &mut s.borrow_mut().kind.fields;
            if i < fields.len() && to < fields.len() {
                fields.swap(i, to);
            }
        }
        show_fields(&c, &s);
    });
    let (c, s) = (ctx.clone(), st.clone());
    t.on_kw_drop(move |i| {
        {
            let fields = &mut s.borrow_mut().kind.fields;
            if (i as usize) < fields.len() {
                fields.remove(i as usize);
            }
        }
        show_fields(&c, &s);
    });
    let (c, s) = (ctx.clone(), st.clone());
    t.on_kw_save(move || save_kind(&c, &s));
    let (c, s) = (ctx.clone(), st.clone());
    t.on_kw_remove(move || {
        let Some(id) = s.borrow().kind.id else { return };
        let owner = c.actor();
        let gone = c.store.borrow_mut().remove_job_type(&owner, id);
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        match gone {
            Ok(()) => {
                t.set_kw_open(false);
                refresh(&c);
                c.toast(format!("{} is off your list", t.get_kw_name()), "success");
            }
            Err(e) => {
                t.set_kw_sure(false);
                t.set_kw_error(e.to_string().into());
            }
        }
    });
}

/// A new stitching order.
fn wire_new(ctx: &Shared, st: &St, t: &Tailor) {
    let (c, s) = (ctx.clone(), st.clone());
    t.on_phone_changed(move |phone| {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let p = normalize_phone(&phone);
        let found = if p.len() == 10 { c.store.borrow().customer_by_phone(&p).ok().flatten() } else { None };
        let Some(cust) = found else {
            t.set_found("".into());
            s.borrow_mut().new.customer_id = None;
            return;
        };
        t.set_name(cust.name.clone().into());
        t.set_found("Existing customer".into());
        {
            // Their measurements from the last order fill in for each job.
            let n = &mut s.borrow_mut().new;
            n.customer_id = Some(cust.id);
            n.jobs = n
                .jobs
                .iter()
                .map(|j| {
                    let fresh = blank_job(&c, n, j.kind);
                    JobData { measures: fresh.measures, note: fresh.note, charge: if j.charge.is_empty() { fresh.charge } else { j.charge.clone() }, ..j.clone() }
                })
                .collect();
        }
        push_jobs(&c, &s);
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_job_type_changed(move |job, at| {
        let kind = s.borrow().new.kinds.get(at.max(0) as usize).map(|k| k.id);
        match kind {
            Some(kind) => {
                let n = &mut s.borrow_mut().new;
                let mut fresh = blank_job(&c, n, kind);
                if let Some(old) = n.jobs.get_mut(job as usize) {
                    keep_typed(&mut fresh, old);
                    *old = fresh;
                }
            }
            // "Add a job…", the last choice; the box goes back to the job it was on until
            // the new one is saved.
            None => open_kind(&c, &s, None, Some(job as usize)),
        }
        push_jobs(&c, &s);
    });
    let (c, s) = (ctx.clone(), st.clone());
    t.on_change_measures(move |job| {
        let kind = s.borrow().new.jobs.get(job as usize).map(|j| j.kind);
        if let Some(kind) = kind {
            open_kind(&c, &s, Some(kind), Some(job as usize));
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_edit_job(move |job, field, value| {
        let n = &mut s.borrow_mut().new;
        if let Some(j) = n.jobs.get_mut(job as usize) {
            match field.as_str() {
                "description" => j.description = value.to_string(),
                "charge" => j.charge = value.to_string(),
                "pieces" => j.pieces = value.to_string(),
                "instructions" => j.instructions = value.to_string(),
                "fabric" => j.fabric = value.to_string(),
                _ => {}
            }
        }
        show_sum(&c, n);
    });
    let (c, s) = (ctx.clone(), st.clone());
    t.on_advance_edited(move || show_sum(&c, &s.borrow().new));

    let (c, s) = (ctx.clone(), st.clone());
    t.on_step_pieces(move |job, by| {
        if let Some(j) = s.borrow_mut().new.jobs.get_mut(job as usize) {
            j.pieces = (j.pieces().unwrap_or(1) + by as i64).clamp(1, 99).to_string();
        }
        push_jobs(&c, &s);
    });

    let s = st.clone();
    t.on_edit_measure(move |job, mi, value| {
        if let Some(m) = s.borrow_mut().new.jobs.get_mut(job as usize).and_then(|j| j.measures.get_mut(mi as usize)) {
            m.1 = value.to_string();
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_add_job(move || {
        {
            let n = &mut s.borrow_mut().new;
            let j = blank_job(&c, n, n.kinds.first().map_or(0, |k| k.id));
            n.jobs.push(j);
        }
        push_jobs(&c, &s);
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_remove_job(move |i| {
        {
            let n = &mut s.borrow_mut().new;
            if (i as usize) < n.jobs.len() && n.jobs.len() > 1 {
                n.jobs.remove(i as usize);
            }
        }
        push_jobs(&c, &s);
    });

    let c = ctx.clone();
    t.on_quick_date(move |days| {
        c.ui().global::<Tailor>().set_due(display_date(today() + Duration::days(days as i64)).into());
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_save(move |print| {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let editing = s.borrow().new.editing;
        if let Some((id, _)) = editing {
            return save_edit(&c, &s, id, print);
        }
        let input = match new_order(&c, &t, &s.borrow().new) {
            Ok(i) => i,
            Err(e) => return t.set_error(e.into()),
        };
        let user = c.actor();
        let r = c.store.borrow_mut().create_tailoring_order(&user, &input);
        match r {
            Ok((id, number)) => {
                c.toast(format!("Order {number} saved"), "success");
                if print {
                    crate::print::print_slip(&c, id);
                }
                open_order(&c, &s, id);
            }
            Err(e) => t.set_error(e.to_string().into()),
        }
    });
}

/// The order as it was typed, or what is wrong with it.
fn new_order(ctx: &Shared, t: &Tailor, n: &NewOrder) -> Result<TailoringOrderInput, String> {
    let own_use = t.get_own_use();
    let (due_on, trial_on) = typed_dates(t)?;
    let jobs = typed_jobs(n, own_use)?;
    let typed = t.get_advance();
    let advance = if own_use || typed.trim().is_empty() { Paise::ZERO } else { Paise::parse(&typed).map_err(|e| format!("Advance – {e}"))? };
    let mode = MODES[t.get_advance_mode().clamp(0, 2) as usize];
    Ok(TailoringOrderInput {
        customer: CartCustomer { id: n.customer_id, name: t.get_name().to_string(), phone: t.get_phone().to_string(), ..Default::default() },
        own_use,
        due_on,
        trial_on,
        notes: t.get_notes().to_string(),
        jobs,
        advance: if advance.0 > 0 { vec![(mode, advance)] } else { vec![] },
        upi_id: if mode == PaymentMode::Upi { chosen_upi(ctx, t.get_upi_index()) } else { None },
    })
}

/// Ready by, and the trial.
fn typed_dates(t: &Tailor) -> Result<(Option<Date>, Option<Date>), String> {
    let day = |text: SharedString| parse_optional_date(&text).map_err(|e| e.to_string());
    Ok((day(t.get_due())?, day(t.get_trial())?))
}

fn typed_jobs(n: &NewOrder, own_use: bool) -> Result<Vec<JobInput>, String> {
    let mut jobs = Vec::new();
    for (i, j) in n.jobs.iter().enumerate() {
        let charge = if own_use || j.charge.trim().is_empty() { Paise::ZERO } else { Paise::parse(&j.charge).map_err(|e| format!("Job {}: charge – {e}", i + 1))? };
        jobs.push(JobInput {
            pieces: j.pieces().ok_or_else(|| format!("Job {}: pieces must be a whole number from 1 to 99", i + 1))?,
            job_type: n.kinds.iter().find(|k| k.id == j.kind).map(|k| k.name.clone()).unwrap_or_default(),
            description: j.description.clone(),
            fabric_source: if j.fabric.is_empty() { "customer".into() } else { j.fabric.clone() },
            measurements: j.measures.clone(),
            instructions: j.instructions.clone(),
            charge,
        });
    }
    Ok(jobs)
}

/// Saves the order being edited and goes back to its page.
fn save_edit(ctx: &Shared, st: &St, id: i64, print: bool) {
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    let change = (|| {
        let (due_on, trial_on) = typed_dates(&t)?;
        let n = &st.borrow().new;
        let jobs = typed_jobs(n, t.get_own_use())?;
        Ok::<_, String>(OrderChange { due_on, trial_on, notes: t.get_notes().to_string(), jobs: n.jobs.iter().map(|j| j.id).zip(jobs).collect() })
    })();
    let change = match change {
        Ok(x) => x,
        Err(e) => return t.set_error(e.into()),
    };
    let user = ctx.actor();
    let Some(shown) = st.borrow().new.shown.clone() else { return };
    let saved = ctx.store.borrow_mut().update_tailoring_order_seen(&user, &shown, &change);
    match saved {
        Ok(()) => {
            ctx.toast("Order saved", "success");
            open_order(ctx, st, id);
            if print {
                crate::print::print_slip(ctx, id);
            }
        }
        Err(e) => t.set_error(e.to_string().into()),
    }
}

/// An order's page.
fn wire_order(ctx: &Shared, st: &St, t: &Tailor) {
    let (c, s) = (ctx.clone(), st.clone());
    t.on_set_status(move |status| {
        let id = s.borrow().order;
        let user = c.actor();
        let r = c.store.borrow_mut().set_tailoring_status(&user, id, &status, "");
        match r {
            Ok(()) => {
                open_order(&c, &s, id);
                c.toast(if status == "ready" { "Marked ready. Press WhatsApp to tell the customer" } else { "Marked not ready yet" }, "success");
            }
            Err(e) => c.error(&e),
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_edit_order(move || {
        {
            let mut s = s.borrow_mut();
            s.edit = Some(s.order);
        }
        go(&c, "tailoring-new");
    });
    let (c, s) = (ctx.clone(), st.clone());
    t.on_cancel_edit(move || {
        let id = s.borrow().order;
        open_order(&c, &s, id);
    });
    let (c, s) = (ctx.clone(), st.clone());
    t.on_print_slip(move || crate::print::print_slip(&c, s.borrow().order));
    let c = ctx.clone();
    t.on_print_bill(move || crate::print::print_invoice(&c, c.ui().global::<Tailor>().get_d_bill() as i64, "thermal"));
    let c = ctx.clone();
    t.on_pdf_bill(move || crate::print::save_invoice_pdf(&c, c.ui().global::<Tailor>().get_d_bill() as i64));

    let (c, s) = (ctx.clone(), st.clone());
    t.on_message_customer(move || {
        let Ok(o) = c.store.borrow().tailoring_order(s.borrow().order) else { return };
        let shop = c.store.borrow().company().map(|x| x.name).unwrap_or_default();
        let phone = phone_now(&c.store.borrow(), &o);
        let o = &o.summary;
        let left = o.left.format_inr();
        let text = match o.status.as_str() {
            "ready" if o.left.0 > 0 => format!("Namaste {}, your {} is ready at {shop}. Left to pay: {left}. Order {}.", o.customer_name, o.jobs.to_lowercase(), o.number),
            "ready" => format!("Namaste {}, your {} is ready at {shop}. Order {}.", o.customer_name, o.jobs.to_lowercase(), o.number),
            "delivered" if o.left.0 > 0 => format!("Namaste {}, {left} is left to pay at {shop} for your stitching order {}.", o.customer_name, o.number),
            _ => format!("Namaste {}, this is {shop} about your stitching order {}.", o.customer_name, o.number),
        };
        let url = format!("https://wa.me/91{}?text={}", normalize_phone(&phone), url_encode(&text));
        match paths::open_external(&url) {
            Ok(()) => c.toast("Opening WhatsApp with the message ready. Check it and press send.", "success"),
            Err(e) => c.toast(format!("Could not open WhatsApp: {e}"), "danger"),
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_pay(move |kind| open_pay(&c, &s, kind));
    let (c, s) = (ctx.clone(), st.clone());
    t.on_pay_edited(move || show_rest(&c, &s));
    let (c, s) = (ctx.clone(), st.clone());
    t.on_save_pay(move || save_pay(&c, &s));

    let (c, s) = (ctx.clone(), st.clone());
    t.on_change_date(move || {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let id = s.borrow().order;
        let d = match parse_date(&t.get_new_due()) {
            Ok(d) => d,
            Err(e) => return t.set_dialog_error(e.to_string().into()),
        };
        let user = c.actor();
        let r = c.store.borrow_mut().update_due_date(&user, id, d);
        match r {
            Ok(()) => {
                t.set_date_open(false);
                open_order(&c, &s, id);
            }
            Err(e) => t.set_dialog_error(e.to_string().into()),
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_cancel_order(move || {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let id = s.borrow().order;
        let back = t.get_cancel_back();
        let mode = OUT_MODES[t.get_refund_mode().clamp(0, 2) as usize];
        let user = c.actor();
        let r = c.store.borrow_mut().cancel_tailoring_order(&user, id, &t.get_cancel_reason(), mode);
        match r {
            Ok(()) => {
                t.set_cancel_open(false);
                open_order(&c, &s, id);
                c.toast(if back.is_empty() { "Order cancelled".to_string() } else { format!("Order cancelled. Give back {back}") }, "success");
            }
            Err(e) => t.set_dialog_error(e.to_string().into()),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_days_of_a_choice() {
        let t = date!(2026 - 12 - 20); // a Sunday
        assert_eq!(Days::Any.span(t), None);
        assert_eq!(Days::Today.span(t), Some((t, t)));
        assert_eq!(Days::Tomorrow.span(t), Some((date!(2026 - 12 - 21), date!(2026 - 12 - 21))));
        assert_eq!(Days::Week.span(t), Some((date!(2026 - 12 - 14), t)));
        assert_eq!(Days::Month.span(t), Some((date!(2026 - 12 - 01), date!(2026 - 12 - 31))));
        assert_eq!(Days::LastMonth.span(t), Some((date!(2026 - 11 - 01), date!(2026 - 11 - 30))));
        assert_eq!(Days::LastMonth.span(date!(2027 - 03 - 31)), Some((date!(2027 - 02 - 01), date!(2027 - 02 - 28))));
        assert_eq!(Days::Year.span(t), Some((date!(2026 - 04 - 01), date!(2027 - 03 - 31))));
        assert_eq!(Days::LastYear.span(date!(2027 - 02 - 01)), Some((date!(2025 - 04 - 01), date!(2026 - 03 - 31))));
    }

    #[test]
    fn days_typed_by_hand() {
        assert_eq!(typed_days("", " ").unwrap(), None);
        assert_eq!(typed_days("01-12-2026", "15 Dec 2026").unwrap(), Some((date!(2026 - 12 - 01), date!(2026 - 12 - 15))));
        assert_eq!(typed_days("01-12-2026", "").unwrap(), Some((date!(2026 - 12 - 01), EVER.1)));
        assert!(typed_days("15-12-2026", "01-12-2026").is_err());
        assert!(typed_days("some day", "").is_err());
    }

    #[test]
    fn a_saved_book_is_named_by_its_days() {
        let t = date!(2026 - 12 - 20);
        assert_eq!(period_name(Days::Month.span(t)), "December 2026");
        assert_eq!(period_name(Days::Year.span(t)), "2026-27");
        assert_eq!(period_name(Days::Today.span(t)), display_date(t));
        assert_eq!(period_name(Days::Any.span(t)), "all time");
        assert_eq!(period_name(Some((date!(2026 - 12 - 01), date!(2026 - 12 - 15)))), format!("{} to {}", display_date(date!(2026 - 12 - 01)), display_date(date!(2026 - 12 - 15))));
        assert_eq!(period_name(Some((date!(2026 - 12 - 01), EVER.1))), format!("from {}", display_date(date!(2026 - 12 - 01))));
    }
}
