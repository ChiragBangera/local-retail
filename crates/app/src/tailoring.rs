//! Tailoring screens: worklist, new order with measurements, order page.

use std::cell::RefCell;
use std::rc::Rc;

use retail_domain::Paise;
use retail_domain::accounting::PaymentMode;
use retail_store::clock::{display_date, parse_date, today};
use retail_store::parties::normalize_phone;
use retail_store::sales::{CartCustomer, new_client_key};
use retail_store::tailoring::{JobInput, JobType, OrderFilter, OrderSummary, TailoringOrderInput, order_status_label, parse_optional_date, status_label};
use slint::{ComponentHandle, VecModel};

use crate::ctx::go;
use crate::{EventRow, JobForm, JobView, ListRow, Measure, OrderRow, Shared, StitchBill, Tailor, fmt, paths};

#[derive(Clone, Default)]
struct JobData {
    type_index: usize,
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
    types: Vec<JobType>,
    jobs: Vec<JobData>,
    customer_id: Option<i64>,
    model: Rc<VecModel<JobForm>>,
}

type St = Rc<RefCell<NewOrder>>;

const MODES: [PaymentMode; 3] = [PaymentMode::Cash, PaymentMode::Upi, PaymentMode::Card];

fn status_kind(s: &str) -> &'static str {
    match s {
        "ready" | "delivered" => "success",
        "cancelled" => "neutral",
        _ => "info",
    }
}

fn due_pill(o: &OrderSummary) -> (String, &'static str) {
    let Ok(d) = parse_date(&o.due_on) else { return (o.due_on.clone(), "neutral") };
    if !o.is_open() {
        return (display_date(d), "neutral");
    }
    let t = today();
    if d < t {
        (format!("Late · {}", display_date(d)), "danger")
    } else if d == t {
        ("Today".into(), "warning")
    } else if d == t + time::Duration::days(1) {
        ("Tomorrow".into(), "info")
    } else {
        (display_date(d), "neutral")
    }
}

fn refresh_list(ctx: &Shared) {
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    let filter = [OrderFilter::Open, OrderFilter::DueToday, OrderFilter::Overdue, OrderFilter::Ready, OrderFilter::All][t.get_filter().clamp(0, 4) as usize];
    let store = ctx.store.borrow();
    // Tailoring's own money and bills, kept apart from the shop (Tailoring module §9). Money
    // is the owner's to see, as on Home.
    t.set_money_shown(ctx.is_owner());
    if ctx.is_owner() {
        let m = store.tailoring_money(today(), today()).unwrap_or_default();
        let parts: Vec<String> = [("cash", m.cash), ("UPI", m.upi), ("card", m.card), ("bank", m.bank)]
            .iter()
            .filter(|(_, a)| !a.is_zero())
            .map(|(n, a)| format!("{} {n}", fmt::money_short(*a)))
            .collect();
        t.set_m_taken(fmt::money_short(m.received));
        t.set_m_taken_note(if parts.is_empty() { "Advances and payments".into() } else { parts.join(" · ").into() });
        t.set_m_billed(fmt::money_short(m.billed));
        t.set_m_billed_note(fmt::plural(m.bills, "bill", "bills").into());
        t.set_m_owed(fmt::money_short(m.workers_owed));
        t.set_m_cash(fmt::money_short(m.cash_in_hand));
    }
    t.set_business(store.tailoring_business().map(|b| b.name).unwrap_or_default().into());
    drop(store);
    fill_upi(ctx);
    let store = ctx.store.borrow();
    // Tailors and cutters is a tab only while one is still owed for older orders.
    let owed = ctx.is_owner() && store.workers().unwrap_or_default().iter().any(|w| !w.payable.is_zero());
    t.set_show_workers(owed);
    if !owed && t.get_view() == 4 {
        t.set_view(0);
    }
    match t.get_view() {
        2 => fill_dues(&t, &store),
        3 => fill_reports(&t, &store),
        4 => fill_tailors(&t, &store),
        _ => {}
    }
    if t.get_view() == 1 {
        let bills = store.stitching_bills(&t.get_search(), 300).unwrap_or_default();
        t.set_bills(fmt::model(
            bills
                .iter()
                .map(|b| StitchBill {
                    id: b.bill.id as i32,
                    order_id: b.order_id as i32,
                    number: b.bill.number.clone().into(),
                    order: b.order_number.clone().into(),
                    date: parse_date(&b.bill.date).map(display_date).unwrap_or_else(|_| b.bill.date.clone()).into(),
                    customer: b.bill.customer_name.clone().into(),
                    amount: fmt::money(b.bill.total),
                    due: if b.due_left.is_zero() { "–".into() } else { fmt::money_short(b.due_left) },
                    cancelled: b.bill.status == "cancelled",
                })
                .collect(),
        ));
    }
    let rows = store.tailoring_orders(filter, &t.get_search()).unwrap_or_default();
    let s = store.today_summary().unwrap_or_default();
    let open = store.tailoring_orders(OrderFilter::Open, "").map(|v| v.len()).unwrap_or(0);
    // Each count matches its tab: due today includes orders already ready for today.
    t.set_counts(format!("{open} open · {} due today · {} late · {} ready to hand over", s.tailoring_due_today + s.tailoring_ready_today, s.tailoring_overdue, s.tailoring_ready).into());
    t.set_orders(fmt::model(
        rows.iter()
            .map(|o| {
                let (due, due_kind) = due_pill(o);
                OrderRow {
                    id: o.id as i32,
                    number: o.number.clone().into(),
                    customer: if o.own_use { format!("{} (own use)", o.customer_name).into() } else { o.customer_name.clone().into() },
                    phone: o.customer_phone.clone().into(),
                    jobs: o.jobs.clone().into(),
                    status: order_status_label(&o.status).into(),
                    status_kind: status_kind(&o.status).into(),
                    due: due.into(),
                    due_kind: due_kind.into(),
                    balance: if o.own_use { "–".into() } else { fmt::money_short(o.balance()) },
                }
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

fn list_row(id: i64, title: String, sub: String, a: String, c: String, kind: &str) -> ListRow {
    ListRow { id: id as i32, title: title.into(), sub: sub.into(), a: a.into(), b: "".into(), c: c.into(), tag: "".into(), kind: kind.into(), bar: 0.0, ..Default::default() }
}

/// Stitching bills still owed: the tailoring business's own dues, apart from the shop's.
fn fill_dues(t: &Tailor, store: &retail_store::Store) {
    let dues = store.stitching_dues().unwrap_or_default();
    let total: Paise = dues.iter().map(|d| d.left).sum();
    t.set_dues_total(format!("Customers owe tailoring {}", total.format_inr()).into());
    t.set_dues(fmt::model(
        dues.into_iter()
            .map(|d| {
                let sub = [format!("Bill {}", d.number), format!("Order {}", d.order_number), d.phone].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                list_row(d.invoice_id, d.customer, sub, fmt::date_text(&d.date), d.left.format_inr(), "")
            })
            .collect(),
    ));
}

fn fill_tailors(t: &Tailor, store: &retail_store::Store) {
    let workers = store.workers().unwrap_or_default();
    let total: Paise = workers.iter().map(|w| w.payable.max(Paise::ZERO)).sum();
    t.set_tailors_total(format!("You owe tailors {}", total.format_inr()).into());
    t.set_tailors(fmt::model(
        workers
            .into_iter()
            .map(|w| {
                let role = match w.role.as_str() {
                    "cutter" => "Cutting",
                    "tailor" => "Stitching",
                    _ => "Cutting and stitching",
                };
                let sub = if w.phone.is_empty() { role.to_string() } else { format!("{role} · {}", w.phone) };
                list_row(w.id, w.name, sub, String::new(), w.payable.format_inr(), "")
            })
            .collect(),
    ));
}

/// The period the Reports tab shows: this or last month, this or last financial year (April
/// to March, as the accountant keeps it), or everything.
fn report_period(i: i32) -> (time::Date, time::Date, String) {
    use time::{Date, Month};
    let t = today();
    let month_start = |d: Date| d.replace_day(1).unwrap_or(d);
    let fy_start = |d: Date| {
        let y = if (d.month() as u8) >= 4 { d.year() } else { d.year() - 1 };
        Date::from_calendar_date(y, Month::April, 1).unwrap_or(d)
    };
    match i {
        1 => {
            let end = month_start(t) - time::Duration::days(1);
            (month_start(end), end, format!("{} {}", end.month(), end.year()))
        }
        2 => (fy_start(t), t, format!("{}-{:02}", fy_start(t).year(), (fy_start(t).year() + 1) % 100)),
        3 => {
            let start = fy_start(fy_start(t) - time::Duration::days(1));
            let end = fy_start(t) - time::Duration::days(1);
            (start, end, format!("{}-{:02}", start.year(), (start.year() + 1) % 100))
        }
        4 => (Date::from_calendar_date(2000, Month::January, 1).unwrap_or(t), t, "all time".into()),
        _ => (month_start(t), t, format!("{} {}", t.month(), t.year())),
    }
}

/// The tailoring business's own reports, from its own book (Tailoring module §9).
fn fill_reports(t: &Tailor, store: &retail_store::Store) {
    let (from, to, _) = report_period(t.get_r_period());
    let m = store.tailoring_money(from, to).unwrap_or_default();
    let pl = store.tailoring_profit_and_loss(from, to).unwrap_or_default();
    t.set_r_orders(m.orders.to_string().into());
    t.set_r_bills(fmt::money_short(m.billed));
    t.set_r_bills_note(fmt::plural(m.bills, "bill", "bills").into());
    t.set_r_taken(fmt::money_short(m.received));
    let parts: Vec<String> = [("cash", m.cash), ("UPI", m.upi), ("card", m.card), ("bank", m.bank)]
        .iter()
        .filter(|(_, a)| !a.is_zero())
        .map(|(n, a)| format!("{} {n}", fmt::money_short(*a)))
        .collect();
    t.set_r_taken_note(parts.join(" · ").into());
    t.set_r_paid(fmt::money_short(m.paid_workers));
    t.set_r_paid_shown(!m.paid_workers.is_zero());
    t.set_r_profit(fmt::money_short(pl.profit));
    let mut rows: Vec<ListRow> = Vec::new();
    for l in &pl.income {
        rows.push(list_row(-1, l.name.clone(), "Income".into(), String::new(), l.amount.format_inr(), ""));
    }
    for l in &pl.expenses {
        rows.push(list_row(-1, l.name.clone(), "Cost".into(), String::new(), format!("−{}", l.amount.format_inr()), ""));
    }
    if !rows.is_empty() {
        rows.push(list_row(-1, "Profit".into(), "Income less costs".into(), String::new(), pl.profit.format_inr(), if pl.profit.is_negative() { "danger" } else { "success" }));
    }
    t.set_r_pl(fmt::model(rows));
    let held = if m.in_shop_account.is_negative() {
        ("Paid by the shop for tailoring".to_string(), "More than the shop's account holds for tailoring".to_string(), (-m.in_shop_account).format_inr())
    } else {
        ("In the shop's UPI and bank".to_string(), "Tailoring's money the shop's account holds".to_string(), m.in_shop_account.format_inr())
    };
    let mut now = vec![
        list_row(-1, "Tailoring cash in hand".into(), "Kept apart from the shop drawer".into(), String::new(), m.cash_in_hand.format_inr(), ""),
        list_row(-1, held.0, held.1, String::new(), held.2, ""),
        list_row(-1, "Customers owe".into(), "Stitching bills not fully paid".into(), String::new(), m.customers_owe.format_inr(), ""),
        list_row(-1, "Advances on orders".into(), "Taken for orders not yet handed over".into(), String::new(), m.advances_held.format_inr(), ""),
    ];
    // Only older orders recorded the tailors' work (the user, 2026-12-01).
    if !m.workers_owed.is_zero() {
        now.push(list_row(-1, "Owed to tailors".into(), "For older orders".into(), String::new(), m.workers_owed.format_inr(), ""));
    }
    t.set_r_now(fmt::model(now));
}

/// Saves the tailoring book and its bills for the period as two spreadsheets, for the
/// tailoring business's accountant.
fn save_book(ctx: &Shared) {
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    let (from, to, label) = report_period(t.get_r_period());
    let store = ctx.store.borrow();
    let name = store.tailoring_business().map(|b| b.name).ok().filter(|n| !n.is_empty()).unwrap_or_else(|| "Tailoring".into());
    let lines = store.tailoring_book(from, to).unwrap_or_default();
    let bills = store.stitching_bills("", 100_000).unwrap_or_default();
    drop(store);
    let cell = |s: &str| if s.contains([',', '"', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() };
    let mut book = String::from("Date,Entry,Narration,Account,Debit,Credit\n");
    for l in &lines {
        book.push_str(&format!("{},{},{},{},{},{}\n", l.date, l.entry, cell(&l.narration), cell(&l.account), l.debit.to_plain(), l.credit.to_plain()));
    }
    let mut bl = String::from("Bill,Date,Customer,Order,Total,Still owed,Status\n");
    let (f, tt) = (retail_store::clock::fmt_date(from), retail_store::clock::fmt_date(to));
    for b in bills.iter().rev().filter(|b| b.bill.date >= f && b.bill.date <= tt) {
        bl.push_str(&format!("{},{},{},{},{},{},{}\n", b.bill.number, b.bill.date, cell(&b.bill.customer_name), b.order_number, b.bill.total.to_plain(), b.due_left.to_plain(), b.bill.status));
    }
    let dir = crate::print::documents_dir().join(&name);
    let r = std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(dir.join(format!("{name} book {label}.csv")), book))
        .and_then(|_| std::fs::write(dir.join(format!("{name} bills {label}.csv")), bl));
    match r {
        Ok(()) => ctx.toast(format!("Saved the {name} book and bills for {label} in {}", dir.display()), "success"),
        Err(e) => ctx.toast(format!("Could not save: {e}"), "danger"),
    }
}

fn job_form(st: &NewOrder, j: &JobData) -> JobForm {
    JobForm {
        type_index: j.type_index as i32,
        description: j.description.clone().into(),
        fabric: if j.fabric == "shop" { 1 } else { 0 },
        charge: j.charge.clone().into(),
        pieces: j.pieces.clone().into(),
        instructions: j.instructions.clone().into(),
        measures: fmt::model(j.measures.iter().map(|(n, v)| Measure { name: n.clone().into(), value: v.clone().into() }).collect()),
        note: j.note.clone().into(),
    }
    .tap(|_| {
        let _ = st;
    })
}

trait Tap: Sized {
    fn tap(self, f: impl FnOnce(&Self)) -> Self {
        f(&self);
        self
    }
}
impl<T> Tap for T {}

fn push_jobs(ctx: &Shared, st: &St) {
    let s = st.borrow();
    s.model.set_vec(s.jobs.iter().map(|j| job_form(&s, j)).collect::<Vec<_>>());
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    t.set_jobs(s.model.clone().into());
    update_total(ctx, &s);
}

fn update_total(ctx: &Shared, s: &NewOrder) {
    let total: Paise = s.jobs.iter().filter_map(|j| Paise::parse(&j.charge).ok().map(|c| Paise(c.0 * j.pieces().unwrap_or(1)))).sum();
    ctx.ui().global::<Tailor>().set_total(fmt::money_short(total));
}

fn job_for_type(ctx: &Shared, st: &NewOrder, type_index: usize) -> JobData {
    let jt = st.types.get(type_index).cloned();
    let mut j = JobData { type_index, fabric: "customer".into(), pieces: "1".into(), ..Default::default() };
    if let Some(jt) = jt {
        j.charge = if jt.default_charge.is_zero() { String::new() } else { jt.default_charge.to_plain().trim_end_matches(".00").to_string() };
        j.measures = jt.fields.iter().map(|f| (f.clone(), String::new())).collect();
        if let Some(cid) = st.customer_id {
            if let Ok(Some((taken, last))) = ctx.store.borrow().last_measurements(cid, &jt.name) {
                for (name, value) in &mut j.measures {
                    if let Some((_, v)) = last.iter().find(|(n, _)| n == name) {
                        *value = v.clone();
                    }
                }
                j.note = format!("Filled from {}", fmt::date_text(&taken));
            }
        }
    }
    j
}

fn start_new(ctx: &Shared, st: &St) {
    fill_upi(ctx);
    let types = ctx.store.borrow().job_types().unwrap_or_default();
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    t.set_job_types(fmt::strings(types.iter().map(|j| j.name.clone())));
    {
        let mut s = st.borrow_mut();
        s.types = types;
        s.customer_id = None;
        let first = job_for_type(ctx, &s, 0);
        s.jobs = vec![first];
    }
    for set in [Tailor::set_phone, Tailor::set_name, Tailor::set_found, Tailor::set_trial, Tailor::set_advance, Tailor::set_notes, Tailor::set_error] {
        set(&t, "".into());
    }
    t.set_due(display_date(today() + time::Duration::days(7)).into());
    t.set_own_use(false);
    t.set_advance_mode(0);
    push_jobs(ctx, st);
}

fn open_detail(ctx: &Shared, _st: &St, id: i64) {
    fill_upi(ctx);
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();
    let store = ctx.store.borrow();
    let Ok(o) = store.tailoring_order(id) else { return };
    t.set_business(store.tailoring_business().map(|b| b.name).unwrap_or_default().into());
    // The advance goes back the way it came in, unless another way is chosen.
    t.set_refund_mode(match store.advance_mode(id).ok().flatten() {
        Some(PaymentMode::Upi) => 1,
        Some(PaymentMode::Bank) | Some(PaymentMode::Card) => 2,
        _ => 0,
    });
    let s = &o.summary;
    t.set_order_id(id as i32);
    t.set_d_number(s.number.clone().into());
    t.set_d_customer(if s.own_use { format!("{} (own use)", s.customer_name).into() } else { s.customer_name.clone().into() });
    t.set_d_phone(s.customer_phone.clone().into());
    t.set_d_status(order_status_label(&s.status).into());
    t.set_d_status_code(s.status.clone().into());
    t.set_d_status_kind(status_kind(&s.status).into());
    let mut dates = format!("Booked {} · ready by {}", fmt::date_text(&s.booked_on), fmt::date_text(&s.due_on));
    if !s.trial_on.is_empty() {
        dates.push_str(&format!(" · trial {}", fmt::date_text(&s.trial_on)));
    }
    t.set_d_dates(dates.into());
    t.set_d_total(fmt::money_short(s.total));
    t.set_d_advance(fmt::money_short(s.advance));
    t.set_d_balance(fmt::money_short(s.balance()));
    t.set_d_own_use(s.own_use);
    t.set_d_free(!s.own_use && s.total.is_zero());
    t.set_d_open(s.is_open());
    t.set_d_notes(o.notes.clone().into());
    t.set_d_jobs(fmt::model(
        o.jobs
            .iter()
            .map(|j| JobView {
                id: j.id as i32,
                title: {
                    let name = retail_store::tailoring::pieces_label(j.pieces, &j.job_type);
                    if j.description.is_empty() { name.into() } else { format!("{name} – {}", j.description).into() }
                },
                pieces: j.pieces as i32,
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
                let what = if i > 0 && status == "booked" { "Not ready yet" } else { status_label(status) };
                EventRow {
                    when: format!("{} {}", fmt::date_text(at.get(..10).unwrap_or("")), at.get(11..16).unwrap_or("")).into(),
                    what: if note.is_empty() { what.into() } else { format!("{what} – {note}").into() },
                }
            })
            .collect(),
    ));
    t.set_deliver_amount(s.balance().to_plain().into());
    t.set_new_due(fmt::date_text(&s.due_on).into());
    t.set_dialog_error("".into());
    drop(store);
    go(ctx, "tailoring-detail");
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
    let st: St = Rc::new(RefCell::new(NewOrder::default()));
    ctx.on_page("tailoring", refresh_list);
    let s2 = st.clone();
    ctx.on_page("tailoring-new", move |c| start_new(c, &s2));
    let ui = ctx.ui();
    let t = ui.global::<Tailor>();

    let c = ctx.clone();
    t.on_filter_changed(move || refresh_list(&c));
    let c = ctx.clone();
    t.on_r_changed(move || refresh_list(&c));
    let c = ctx.clone();
    t.on_save_book(move || save_book(&c));

    // Collecting a stitching due, or paying a tailor: 1 = collect on a bill, 2 = pay a tailor.
    let target: Rc<std::cell::Cell<(u8, i64)>> = Rc::new(std::cell::Cell::new((0, 0)));
    let (c, tg) = (ctx.clone(), target.clone());
    t.on_collect(move |id| {
        let due = c.store.borrow().stitching_dues().ok().and_then(|d| d.into_iter().find(|d| d.invoice_id == id as i64));
        let Some(due) = due else { return };
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        tg.set((1, id as i64));
        t.set_pay_collect(true);
        t.set_pay_title(format!("Collect on {} from {} (owes {})", due.number, due.customer, due.left.format_inr()).into());
        t.set_pay_amount(due.left.to_plain().into());
        t.set_dialog_error("".into());
        t.set_pay_open(true);
    });
    let (c, tg) = (ctx.clone(), target.clone());
    t.on_pay(move |id| {
        let w = c.store.borrow().workers().ok().and_then(|ws| ws.into_iter().find(|w| w.id == id as i64));
        let Some(w) = w else { return };
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        tg.set((2, id as i64));
        t.set_pay_collect(false);
        t.set_pay_title(format!("Pay {} (you owe {})", w.name, w.payable.format_inr()).into());
        t.set_pay_amount(w.payable.max(Paise::ZERO).to_plain().into());
        t.set_dialog_error("".into());
        t.set_pay_open(true);
    });
    let (c, tg) = (ctx.clone(), target);
    t.on_save_pay(move || {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let amount = match Paise::parse(&t.get_pay_amount()) {
            Ok(a) => a,
            Err(e) => return t.set_dialog_error(e.to_string().into()),
        };
        let mode = [PaymentMode::Cash, PaymentMode::Upi, PaymentMode::Bank][t.get_pay_mode().clamp(0, 2) as usize];
        let user = c.actor();
        let r = match tg.get() {
            (1, id) => {
                let upi = if mode == PaymentMode::Upi { chosen_upi(&c, t.get_upi_index()) } else { None };
                c.store.borrow_mut().collect_stitching_due(&user, id, mode, amount, upi).map(|_| "Collected")
            }
            (_, id) => c.store.borrow_mut().pay_worker(&user, id, mode, amount, "").map(|_| "Paid"),
        };
        match r {
            Ok(done) => {
                t.set_pay_open(false);
                refresh_list(&c);
                c.toast(format!("{done} {}", amount.format_inr()), "success");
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
                refresh_list(&c);
                c.toast(format!("Stitching bills now carry the name {}.", b.name.trim()), "success");
            }
            Err(e) => t.set_dialog_error(e.to_string().into()),
        }
    });
    let (c, s) = (ctx.clone(), st.clone());
    t.on_open(move |id| open_detail(&c, &s, id as i64));

    let (c, s) = (ctx.clone(), st.clone());
    t.on_phone_changed(move |phone| {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let p = normalize_phone(&phone);
        let found = if p.len() == 10 { c.store.borrow().customer_by_phone(&p).ok().flatten() } else { None };
        match found {
            Some(cust) => {
                t.set_name(cust.name.clone().into());
                t.set_found("Existing customer".into());
                s.borrow_mut().customer_id = Some(cust.id);
                // Re-fill measurements from the customer's last order for each job.
                let refreshed: Vec<JobData> = {
                    let st = s.borrow();
                    st.jobs
                        .iter()
                        .map(|j| {
                            let mut n = job_for_type(&c, &st, j.type_index);
                            n.description = j.description.clone();
                            n.instructions = j.instructions.clone();
                            n.fabric = j.fabric.clone();
                            n.pieces = j.pieces.clone();
                            if !j.charge.is_empty() {
                                n.charge = j.charge.clone();
                            }
                            n
                        })
                        .collect()
                };
                s.borrow_mut().jobs = refreshed;
                push_jobs(&c, &s);
            }
            None => {
                t.set_found("".into());
                s.borrow_mut().customer_id = None;
            }
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_job_type_changed(move |job, ti| {
        {
            let mut st = s.borrow_mut();
            let mut n = job_for_type(&c, &st, ti.max(0) as usize);
            if let Some(old) = st.jobs.get(job as usize) {
                n.description = old.description.clone();
                n.fabric = old.fabric.clone();
                n.pieces = old.pieces.clone();
            }
            if let Some(slot) = st.jobs.get_mut(job as usize) {
                *slot = n;
            }
        }
        push_jobs(&c, &s);
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_edit_job(move |job, field, value| {
        let mut st = s.borrow_mut();
        if let Some(j) = st.jobs.get_mut(job as usize) {
            match field.as_str() {
                "description" => j.description = value.to_string(),
                "charge" => j.charge = value.to_string(),
                "pieces" => j.pieces = value.to_string(),
                "instructions" => j.instructions = value.to_string(),
                "fabric" => j.fabric = value.to_string(),
                _ => {}
            }
        }
        update_total(&c, &st);
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_step_pieces(move |job, by| {
        {
            let mut st = s.borrow_mut();
            if let Some(j) = st.jobs.get_mut(job as usize) {
                j.pieces = (j.pieces().unwrap_or(1) + by as i64).clamp(1, 99).to_string();
            }
        }
        push_jobs(&c, &s);
    });

    let s = st.clone();
    t.on_edit_measure(move |job, mi, value| {
        if let Some(j) = s.borrow_mut().jobs.get_mut(job as usize) {
            if let Some(m) = j.measures.get_mut(mi as usize) {
                m.1 = value.to_string();
            }
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_add_job(move || {
        {
            let mut st = s.borrow_mut();
            let j = job_for_type(&c, &st, 0);
            st.jobs.push(j);
        }
        push_jobs(&c, &s);
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_remove_job(move |i| {
        {
            let mut st = s.borrow_mut();
            if (i as usize) < st.jobs.len() && st.jobs.len() > 1 {
                st.jobs.remove(i as usize);
            }
        }
        push_jobs(&c, &s);
    });

    let c = ctx.clone();
    t.on_quick_date(move |days| {
        c.ui().global::<Tailor>().set_due(display_date(today() + time::Duration::days(days as i64)).into());
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_save(move |print| {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let st = s.borrow();
        let due = match parse_optional_date(&t.get_due()) {
            Ok(d) => d,
            Err(e) => return t.set_error(e.to_string().into()),
        };
        let trial = match parse_optional_date(&t.get_trial()) {
            Ok(d) => d,
            Err(e) => return t.set_error(e.to_string().into()),
        };
        let mut jobs = Vec::new();
        for (i, j) in st.jobs.iter().enumerate() {
            let charge = if t.get_own_use() || j.charge.trim().is_empty() {
                Paise::ZERO
            } else {
                match Paise::parse(&j.charge) {
                    Ok(p) => p,
                    Err(e) => return t.set_error(format!("Job {}: charge – {e}", i + 1).into()),
                }
            };
            let Some(pieces) = j.pieces() else {
                return t.set_error(format!("Job {}: pieces must be a whole number from 1 to 99", i + 1).into());
            };
            jobs.push(JobInput {
                pieces,
                job_type: st.types.get(j.type_index).map(|x| x.name.clone()).unwrap_or_default(),
                description: j.description.clone(),
                fabric_source: if j.fabric.is_empty() { "customer".into() } else { j.fabric.clone() },
                measurements: j.measures.clone(),
                instructions: j.instructions.clone(),
                charge,
            });
        }
        let advance = if t.get_own_use() || t.get_advance().trim().is_empty() {
            vec![]
        } else {
            match Paise::parse(&t.get_advance()) {
                Ok(a) if a.0 > 0 => vec![(MODES[t.get_advance_mode().clamp(0, 2) as usize], a)],
                Ok(_) => vec![],
                Err(e) => return t.set_error(format!("Advance – {e}").into()),
            }
        };
        let input = TailoringOrderInput {
            customer: CartCustomer { id: st.customer_id, name: t.get_name().to_string(), phone: t.get_phone().to_string(), ..Default::default() },
            own_use: t.get_own_use(),
            due_on: due,
            trial_on: trial,
            notes: t.get_notes().to_string(),
            jobs,
            advance,
            upi_id: if t.get_advance_mode() == 1 { chosen_upi(&c, t.get_upi_index()) } else { None },
        };
        drop(st);
        let user = c.actor();
        let r = c.store.borrow_mut().create_tailoring_order(&user, &input);
        match r {
            Ok((id, number)) => {
                c.toast(format!("Order {number} saved"), "success");
                if print {
                    crate::print::print_slip(&c, id);
                }
                open_detail(&c, &s, id);
            }
            Err(e) => t.set_error(e.to_string().into()),
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_set_status(move |status| {
        let id = c.ui().global::<Tailor>().get_order_id() as i64;
        let user = c.actor();
        let r = c.store.borrow_mut().set_tailoring_status(&user, id, &status, "");
        match r {
            Ok(()) => {
                open_detail(&c, &s, id);
                if status == "ready" {
                    c.toast("Marked ready. Tap WhatsApp customer to tell them.", "success");
                } else {
                    c.toast("Marked not ready yet", "success");
                }
            }
            Err(e) => c.error(&e),
        }
    });

    let c = ctx.clone();
    t.on_print_slip(move || {
        let id = c.ui().global::<Tailor>().get_order_id() as i64;
        crate::print::print_slip(&c, id);
    });

    let c = ctx.clone();
    t.on_message_customer(move || {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let id = t.get_order_id() as i64;
        let Ok(o) = c.store.borrow().tailoring_order(id) else { return };
        let shop = c.store.borrow().company().map(|x| x.name).unwrap_or_default();
        let s = &o.summary;
        let text = if s.status == "ready" {
            if s.balance().0 > 0 {
                format!("Namaste {}, your {} is ready at {shop}. Balance to pay: {}. Order {}.", s.customer_name, s.jobs.to_lowercase(), s.balance().format_inr(), s.number)
            } else {
                format!("Namaste {}, your {} is ready at {shop}. Order {}.", s.customer_name, s.jobs.to_lowercase(), s.number)
            }
        } else {
            format!("Namaste {}, this is {shop} about your stitching order {}.", s.customer_name, s.number)
        };
        let url = format!("https://wa.me/91{}?text={}", normalize_phone(&s.customer_phone), url_encode(&text));
        match paths::open_external(&url) {
            Ok(()) => c.toast("Opening WhatsApp with the message ready. Check it and press send.", "success"),
            Err(e) => c.toast(format!("Could not open WhatsApp: {e}"), "danger"),
        }
    });

    let c = ctx.clone();
    t.on_print_bill(move |id| crate::print::print_invoice(&c, id as i64, "thermal"));
    let c = ctx.clone();
    t.on_print_bill_a4(move |id| crate::print::print_invoice(&c, id as i64, "a4"));
    let c = ctx.clone();
    t.on_pdf_bill(move |id| crate::print::save_invoice_pdf(&c, id as i64));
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
                refresh_list(&c);
                c.toast(format!("Moved {} of tailoring cash.", amount.format_inr()), "success");
            }
            Err(e) => t.set_dialog_error(e.to_string().into()),
        }
    });

    let c = ctx.clone();
    t.on_open_invoice(move || {
        let id = c.ui().global::<Tailor>().get_order_id() as i64;
        let inv = c.store.borrow().tailoring_order(id).ok().and_then(|o| o.invoice_id);
        if let Some(inv) = inv {
            crate::print::save_invoice_pdf(&c, inv);
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_deliver(move || {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let id = t.get_order_id() as i64;
        let pays = if t.get_d_own_use() || t.get_d_free() {
            vec![]
        } else {
            match Paise::parse(&t.get_deliver_amount()) {
                Ok(a) if a.0 > 0 => vec![(MODES[t.get_deliver_mode().clamp(0, 2) as usize], a)],
                Ok(_) => vec![],
                Err(e) => return t.set_dialog_error(e.to_string().into()),
            }
        };
        let user = c.actor();
        let upi = if t.get_deliver_mode() == 1 { chosen_upi(&c, t.get_upi_index()) } else { None };
        let r = c.store.borrow_mut().deliver_tailoring_order_to(&user, id, &pays, &new_client_key(), upi);
        match r {
            Ok(sale) => {
                open_detail(&c, &s, id);
                match sale {
                    // The window stays open on the bill, with its print buttons.
                    Some(sale) => {
                        let ui = c.ui();
                        let t = ui.global::<Tailor>();
                        t.set_deliver_bill_number(sale.number.clone().into());
                        t.set_deliver_bill_total(c.store.borrow().invoice(sale.invoice_id).map(|i| fmt::money(i.total)).unwrap_or_default());
                        t.set_deliver_bill_id(sale.invoice_id as i32);
                        t.set_deliver_open(true);
                        crate::print::print_invoice(&c, sale.invoice_id, "thermal");
                    }
                    None => {
                        c.ui().global::<Tailor>().set_deliver_open(false);
                        c.toast("Handed over", "success");
                    }
                }
            }
            Err(e) => t.set_dialog_error(e.to_string().into()),
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_add_advance(move || {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let id = t.get_order_id() as i64;
        let amount = match Paise::parse(&t.get_more_advance()) {
            Ok(a) => a,
            Err(e) => return t.set_dialog_error(e.to_string().into()),
        };
        let user = c.actor();
        let upi = if t.get_more_mode() == 1 { chosen_upi(&c, t.get_upi_index()) } else { None };
        let r = c.store.borrow_mut().add_tailoring_advance_to(&user, id, MODES[t.get_more_mode().clamp(0, 2) as usize], amount, upi);
        match r {
            Ok(()) => {
                t.set_advance_open(false);
                t.set_more_advance("".into());
                open_detail(&c, &s, id);
                if t.get_advance_print() {
                    // The customer's slip with the new balance; the toast says it is printing.
                    crate::print::print_slip(&c, id);
                } else {
                    c.toast("Advance saved", "success");
                }
            }
            Err(e) => t.set_dialog_error(e.to_string().into()),
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_change_date(move || {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let id = t.get_order_id() as i64;
        let d = match parse_date(&t.get_new_due()) {
            Ok(d) => d,
            Err(e) => return t.set_dialog_error(e.to_string().into()),
        };
        let user = c.actor();
        let r = c.store.borrow_mut().update_due_date(&user, id, d);
        match r {
            Ok(()) => {
                t.set_date_open(false);
                open_detail(&c, &s, id);
            }
            Err(e) => t.set_dialog_error(e.to_string().into()),
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    t.on_cancel_order(move || {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let id = t.get_order_id() as i64;
        let mode = [PaymentMode::Cash, PaymentMode::Upi, PaymentMode::Bank][t.get_refund_mode().clamp(0, 2) as usize];
        let user = c.actor();
        let r = c.store.borrow_mut().cancel_tailoring_order(&user, id, &t.get_cancel_reason(), mode);
        match r {
            Ok(()) => {
                t.set_cancel_open(false);
                open_detail(&c, &s, id);
                c.toast("Order cancelled and advance refunded", "success");
            }
            Err(e) => t.set_dialog_error(e.to_string().into()),
        }
    });

    let c = ctx.clone();
    t.on_save_worker(move || {
        let ui = c.ui();
        let t = ui.global::<Tailor>();
        let role = ["cutter", "tailor", "both"][t.get_w_role().clamp(0, 2) as usize];
        let user = c.actor();
        let r = c.store.borrow_mut().save_worker(&user, None, &t.get_w_name(), &t.get_w_phone(), role);
        match r {
            Ok(_) => {
                t.set_workers_open(false);
                t.set_w_name("".into());
                t.set_w_phone("".into());
                t.set_dialog_error("".into());
                c.toast("Saved. Choose them on an order to track the work.", "success");
            }
            Err(e) => t.set_dialog_error(e.to_string().into()),
        }
    });
}
