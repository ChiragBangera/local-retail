//! Dues (UI/UX foundation §5.4): the money still to come from customers, on the owner's
//! computer. Everyone who owes, the longest unpaid first; the one chosen has their unpaid
//! bills, Collect, and the reminder to send. Who owes, how much, who is due a reminder, and
//! the words all come from the store, as on the phone.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use retail_domain::Paise;
use retail_store::clock::{display_date, today};
use retail_store::owing::Owing;
use slint::ComponentHandle;

use crate::{App, Dues, ListRow, Nav, People, Shared, fmt, paths};

/// Nobody chosen; the store's ids start at 1.
const NOBODY: i64 = 0;

#[derive(Default)]
struct State {
    /// Everyone who owes, and the ones the search leaves, in the order on screen.
    all: Vec<Owing>,
    shown: Vec<Owing>,
    chosen: i64,
    /// The message as the app wrote it: words the owner changed stay while it is the same.
    written: String,
    /// WhatsApp was opened for the one chosen.
    opened: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::default();
}

/// How many customers are due a reminder today, for the menu and Home. The owner's only.
pub fn to_remind(ctx: &Shared) -> usize {
    if !ctx.is_owner() {
        return 0;
    }
    ctx.store.borrow().customers_owing().map(|all| due_today(&all)).unwrap_or(0)
}

fn due_today(all: &[Owing]) -> usize {
    all.iter().filter(|o| o.remind).count()
}

/// The page again if it is open: after money is collected, a bill is changed, or a reminder is
/// sent from the owner's phone. What is being typed stays.
pub fn refresh_if_open(ctx: &Shared) {
    if ctx.ui().global::<App>().get_page() == "dues" {
        refresh(ctx);
    }
}

/// Empties the page, for the next person who signs in.
pub fn clear(ctx: &Shared) {
    STATE.with(|s| *s.borrow_mut() = State::default());
    let ui = ctx.ui();
    let d = ui.global::<Dues>();
    d.set_search("".into());
    d.set_total("".into());
    d.set_rows(fmt::model(vec![]));
    d.set_at(-1);
    show_chosen(ctx, NOBODY);
}

pub fn refresh(ctx: &Shared) {
    if !ctx.is_owner() {
        return clear(ctx);
    }
    let all = match ctx.store.borrow().customers_owing() {
        Ok(all) => all,
        Err(e) => return ctx.error(&e),
    };
    let ui = ctx.ui();
    let d = ui.global::<Dues>();
    let total: Paise = all.iter().map(|o| o.amount).sum();
    d.set_total(if all.is_empty() { "Nothing to come".into() } else { format!("{} to come · {}", total.format_inr_short(), fmt::plural(all.len() as i64, "customer", "customers")).into() });
    d.set_nobody(all.is_empty());
    ui.global::<App>().set_dues_attention(due_today(&all) as i32);
    let chosen = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.all = all;
        if s.all.iter().any(|o| o.customer_id == s.chosen) { s.chosen } else { NOBODY }
    });
    find(ctx);
    show_chosen(ctx, chosen);
}

/// The page opened: with nobody chosen yet, the one who has waited longest.
fn open(ctx: &Shared) {
    refresh(ctx);
    if STATE.with(|s| s.borrow().chosen) == NOBODY {
        step(ctx, 1);
    }
}

/// Typed in the search: when the one chosen is not among those found, the first found is, or
/// nobody. The right side is then always somebody on the list, so a reminder does not go to
/// the wrong customer. While something is being typed or sent for the one chosen, they stay.
fn searched(ctx: &Shared) {
    find(ctx);
    let ui = ctx.ui();
    let d = ui.global::<Dues>();
    let busy = STATE.with(|s| {
        let s = s.borrow();
        s.opened || !d.get_note().trim().is_empty() || d.get_message() != s.written.as_str()
    });
    if d.get_at() < 0 && !busy {
        let first = STATE.with(|s| s.borrow().shown.first().map_or(NOBODY, |o| o.customer_id));
        show_chosen(ctx, first);
    }
}

/// The list for what is typed in the search.
fn find(ctx: &Shared) {
    let ui = ctx.ui();
    let d = ui.global::<Dues>();
    let search = d.get_search();
    // The same search as on Customers, by name or either mobile.
    let found: Option<HashSet<i64>> =
        (!search.trim().is_empty()).then(|| ctx.store.borrow().customers(&search).unwrap_or_default().into_iter().map(|c| c.id).collect());
    let rows = STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.shown = s.all.iter().filter(|o| found.as_ref().is_none_or(|f| f.contains(&o.customer_id))).cloned().collect();
        s.shown
            .iter()
            .map(|o| ListRow {
                id: o.customer_id as i32,
                title: o.name.clone().into(),
                sub: reminded(o).into(),
                a: waited(o).into(),
                c: o.amount.format_inr_short().into(),
                kind: if o.late { "late".into() } else { "".into() },
                ..Default::default()
            })
            .collect()
    });
    d.set_rows(fmt::keep_rows(d.get_rows(), rows));
    mark(ctx);
}

/// "Today", or "21 days".
fn waited(o: &Owing) -> String {
    if o.days <= 0 { "Today".into() } else { fmt::plural(o.days, "day", "days") }
}

/// "Reminded today", "Reminded 12 Dec", or nothing.
fn reminded(o: &Owing) -> String {
    match o.reminded {
        None => String::new(),
        Some(d) if d == today() => "Reminded today".into(),
        Some(d) => format!("Reminded {}", fmt::short_day(d)),
    }
}

/// Where the one chosen is in the list.
fn mark(ctx: &Shared) {
    let at = STATE.with(|s| {
        let s = s.borrow();
        s.shown.iter().position(|o| o.customer_id == s.chosen)
    });
    ctx.ui().global::<Dues>().set_at(at.map_or(-1, |i| i as i32));
}

/// Fills the right side. For the customer already there, the note stays, and so does a changed
/// message unless what they owe has changed since.
fn show_chosen(ctx: &Shared, id: i64) {
    let ui = ctx.ui();
    let d = ui.global::<Dues>();
    let (o, another) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let another = s.chosen != id || id == NOBODY;
        s.chosen = id;
        if another {
            s.opened = false;
            s.written.clear();
        }
        (s.all.iter().find(|o| o.customer_id == id).cloned(), another)
    });
    if another {
        d.set_note("".into());
        d.set_message("".into());
    }
    d.set_opened(STATE.with(|s| s.borrow().opened));
    d.set_chosen(o.as_ref().map_or(NOBODY, |o| o.customer_id) as i32);
    mark(ctx);
    let Some(o) = o else {
        d.set_name("".into());
        d.set_phone("".into());
        d.set_amount("".into());
        d.set_bills(fmt::model(vec![]));
        return;
    };
    let store = ctx.store.borrow();
    d.set_name(o.name.clone().into());
    d.set_phone(store.customer(id).map(|c| c.phone).unwrap_or_default().into());
    d.set_amount(o.amount.format_inr_short().into());
    d.set_days(waited(&o).into());
    d.set_late(o.late);
    d.set_today(o.reminded == Some(today()));
    d.set_can_message(o.has_mobile && !o.no_messages);
    d.set_why_not(if o.no_messages { "Asked for no messages. Call them." } else { "No mobile number. Press Customer to add it." }.into());
    d.set_bills(fmt::model(
        store
            .unpaid_charges(id)
            .unwrap_or_default()
            .into_iter()
            .map(|u| ListRow {
                id: u.invoice_id.unwrap_or_default() as i32,
                title: if u.invoice_id.is_some() { u.number } else { "Old dues".into() }.into(),
                sub: display_date(u.date).into(),
                c: u.left.format_inr_short().into(),
                a: if u.left < u.total { format!("of {}", u.total.format_inr_short()).into() } else { "".into() },
                ..Default::default()
            })
            .collect(),
    ));
    let words = store.dues_message(id).ok().flatten().map(|m| m.words).unwrap_or_default();
    let changed = STATE.with(|s| std::mem::replace(&mut s.borrow_mut().written, words.clone()) != words);
    if changed {
        d.set_message(words.into());
    }
}

/// ↓ ↑: the next or the one before in the list; the first when nobody in it is chosen.
fn step(ctx: &Shared, by: i32) {
    let next = STATE.with(|s| {
        let s = s.borrow();
        let last = s.shown.len().checked_sub(1)?;
        let i = match s.shown.iter().position(|o| o.customer_id == s.chosen) {
            Some(i) => (i as i64 + by as i64).clamp(0, last as i64) as usize,
            None => 0,
        };
        Some(s.shown[i].customer_id)
    });
    if let Some(id) = next {
        choose(ctx, id);
    }
}

fn choose(ctx: &Shared, id: i64) {
    if STATE.with(|s| s.borrow().chosen) != id {
        show_chosen(ctx, id);
    }
}

/// Enter in the search or on the list: the first one found if the one chosen is not among
/// them, then on to WhatsApp, or to the note of a call.
fn enter(ctx: &Shared) {
    let ui = ctx.ui();
    if ui.global::<Dues>().get_at() < 0 {
        step(ctx, 1);
    }
    if ui.global::<Dues>().get_at() < 0 {
        return;
    }
    go_to(ctx, if ui.global::<Dues>().get_can_message() { "dues-whatsapp" } else { "dues-note" });
}

/// The keyboard to a box or button, once a customer just chosen is drawn.
fn go_to(ctx: &Shared, name: &'static str) {
    let weak = ctx.ui().as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(30), move || {
        if let Some(ui) = weak.upgrade() {
            ui.global::<Nav>().invoke_go(name.into());
        }
    });
}

/// Back to the search, where the arrows go along the list: this customer is done.
pub fn to_list(ctx: &Shared) {
    go_to(ctx, "dues-search");
}

fn whatsapp(ctx: &Shared) {
    let id = STATE.with(|s| s.borrow().chosen);
    // The number is read as it is now, not as it was when the page was filled.
    let to = ctx.store.borrow().dues_message(id);
    let to = match to {
        Ok(Some(m)) => m.phone,
        Ok(None) => return refresh(ctx),
        Err(e) => return ctx.error(&e),
    };
    let ui = ctx.ui();
    let d = ui.global::<Dues>();
    match paths::open_external(&crate::crm::whatsapp_link(&to, &d.get_message())) {
        Ok(()) => {
            STATE.with(|s| s.borrow_mut().opened = true);
            d.set_opened(true);
            go_to(ctx, "dues-note");
        }
        Err(e) => ctx.toast(format!("Could not open WhatsApp: {e}"), "danger"),
    }
}

/// Sent or Called, on the customer's history and the same as from the phone.
fn record(ctx: &Shared, action: &str) {
    let o = STATE.with(|s| {
        let s = s.borrow();
        s.all.iter().find(|o| o.customer_id == s.chosen).cloned()
    });
    let Some(o) = o else { return };
    let ui = ctx.ui();
    let d = ui.global::<Dues>();
    let user = ctx.actor();
    let saved = ctx.store.borrow_mut().record_reminder(&user, o.customer_id, "dues", 0, action, &d.get_note(), o.amount);
    match saved {
        Ok(()) => {
            ctx.toast(if action == "sent" { format!("Recorded: sent to {}", o.name) } else { format!("Recorded: called {}", o.name) }, "success");
            STATE.with(|s| s.borrow_mut().opened = false);
            d.set_note("".into());
            refresh(ctx);
            to_list(ctx);
        }
        Err(e) => ctx.error(&e),
    }
}

/// The mobiles of those on the list, for paper and the spreadsheet only.
fn mobiles(ctx: &Shared) -> HashMap<i64, String> {
    ctx.store.borrow().customers("").unwrap_or_default().into_iter().map(|c| (c.id, c.phone)).collect()
}

fn print(ctx: &Shared) {
    let list = STATE.with(|s| s.borrow().shown.clone());
    let phones = mobiles(ctx);
    let total: Paise = list.iter().map(|o| o.amount).sum();
    let rows = list
        .iter()
        .map(|o| {
            let sub = [waited(o), reminded(o)].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
            crate::crm::ListLine { name: o.name.clone(), phone: phones.get(&o.customer_id).cloned().unwrap_or_default(), detail: sub, amount: o.amount }
        })
        .collect();
    crate::crm::print_list(ctx, "Dues", &format!("{} to come from {}", total.format_inr_short(), fmt::plural(list.len() as i64, "customer", "customers")), "Left to pay", rows);
}

fn csv(ctx: &Shared) {
    let list = STATE.with(|s| s.borrow().shown.clone());
    let phones = mobiles(ctx);
    let mut csv = crate::admin::csv_line(&["Customer", "Mobile", "Since", "Days", "Left to pay", "Last reminded"]);
    for o in &list {
        let phone = phones.get(&o.customer_id).map(String::as_str).unwrap_or_default();
        csv.push_str(&crate::admin::csv_line(&[&o.name, phone, &display_date(o.since), &o.days.to_string(), &o.amount.to_plain(), &o.reminded.map(display_date).unwrap_or_default()]));
    }
    crate::crm::save_list(ctx, "Dues", list.len(), csv);
}

pub fn wire(ctx: &Shared) {
    ctx.on_page("dues", open);
    let ui = ctx.ui();
    let d = ui.global::<Dues>();
    let c = ctx.clone();
    d.on_searched(move || searched(&c));
    let c = ctx.clone();
    d.on_choose(move |id| choose(&c, id as i64));
    let c = ctx.clone();
    d.on_step(move |by| step(&c, by));
    let c = ctx.clone();
    d.on_enter(move || enter(&c));
    let c = ctx.clone();
    d.on_whatsapp(move || whatsapp(&c));
    let c = ctx.clone();
    d.on_sent(move || record(&c, "sent"));
    let c = ctx.clone();
    d.on_called(move || record(&c, "called"));
    let c = ctx.clone();
    d.on_customer(move || {
        let ui = c.ui();
        let id = ui.global::<Dues>().get_chosen();
        ui.global::<People>().invoke_open_customer(id);
    });
    let c = ctx.clone();
    d.on_print(move || print(&c));
    let c = ctx.clone();
    d.on_csv(move || csv(&c));
}
