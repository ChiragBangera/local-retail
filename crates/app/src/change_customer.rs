//! The Change customer window, for a bill and for a stitching order: the name or mobile
//! corrected, someone else chosen, or nobody by name. What may change and what goes with it
//! is `retail_store::change_customer`.

use std::cell::RefCell;
use std::rc::Rc;

use retail_domain::Paise;
use retail_store::change_customer::{CustomerFix, Doc, WhoFix};
use retail_store::parties::{Customer, normalize_phone};
use retail_store::sales::CartCustomer;
use retail_store::setup::User;
use slint::ComponentHandle;

use crate::bill::{all_digits, customer_choice};
use crate::{App, People, Shared, Suggestion, Tailor, Whose, fmt};

/// The choices, in their order in the window.
const CORRECT: i32 = 0;
const OTHER: i32 = 1;

struct State {
    doc: Doc,
    number: String,
    left: Paise,
    /// The customers what is typed finds.
    found: Vec<Customer>,
}

type St = Rc<RefCell<State>>;

pub fn wire(ctx: &Shared) {
    let st: St = Rc::new(RefCell::new(State { doc: Doc::Bill(0), number: String::new(), left: Paise::ZERO, found: Vec::new() }));
    let ui = ctx.ui();
    let w = ui.global::<Whose>();

    let (c, s) = (ctx.clone(), st.clone());
    ui.global::<People>().on_bd_change_customer(move || {
        let id = c.ui().global::<People>().get_bd_id() as i64;
        open(&c, &s, Doc::Bill(id));
    });
    let (c, s) = (ctx.clone(), st.clone());
    ui.global::<Tailor>().on_change_customer(move || {
        let id = c.ui().global::<Tailor>().get_d_id() as i64;
        open(&c, &s, Doc::Order(id));
    });

    let (c, s) = (ctx.clone(), st.clone());
    w.on_find_edited(move |text| find(&c, &s, text.trim()));
    let (c, s) = (ctx.clone(), st.clone());
    w.on_find_picked(move |text| find(&c, &s, text.trim()));
    // Enter takes the only customer found, or goes on to a new one's name.
    let (c, s) = (ctx.clone(), st.clone());
    w.on_find_enter(move |text| {
        let ui = c.ui();
        if ui.global::<Whose>().get_ask_name() {
            return ui.global::<crate::Nav>().invoke_go("whose-name".into());
        }
        let only = match s.borrow().found.as_slice() {
            [x] => Some(customer_choice(x)),
            _ => None,
        };
        if let Some(only) = only {
            ui.global::<Whose>().set_find(only.clone().into());
            find(&c, &s, &only);
        }
        if chosen(&s, &ui.global::<Whose>().get_find()).is_some() && !text.is_empty() {
            ui.global::<crate::Nav>().invoke_next();
        }
    });

    let (c, s) = (ctx.clone(), st.clone());
    w.on_save(move |print| {
        let ui = c.ui();
        let w = ui.global::<Whose>();
        let who = match typed(&w, &s) {
            Ok(who) => who,
            Err(e) => return w.set_error(e.into()),
        };
        w.set_error("".into());
        if c.is_owner() {
            save(&c, &s, &c.actor(), &who, print);
        } else {
            let s = s.clone();
            let title = format!("Owner approval to change the customer on {}", s.borrow().number);
            c.ask_owner_pin(&title, "", move |c2, owner, _| save(c2, &s, &owner, &who, print));
        }
    });
}

fn open(ctx: &Shared, st: &St, doc: Doc) {
    let check = match ctx.store.borrow().customer_change_check(doc) {
        Ok(k) => k,
        Err(e) => return ctx.error(&e),
    };
    if let Some(why) = check.blocked {
        return ctx.toast(why, "danger");
    }
    let walk_in = check.name.is_empty() && check.phone.is_empty();
    let ui = ctx.ui();
    let w = ui.global::<Whose>();
    let on = if check.stitching { "order" } else { "bill" };
    w.set_title(format!("Change customer on {on} {}", check.number).into());
    w.set_now(if walk_in { "Walk-in customer".into() } else { [check.name.as_str(), check.phone.as_str()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ").into() });
    w.set_walk_in(walk_in);
    let mut choices = vec!["Correct the name or mobile".to_string(), "It was someone else".to_string()];
    // Money left to pay needs a name, and so does stitching.
    if !check.stitching && check.left.is_zero() {
        choices.push("Walk-in customer".into());
    }
    w.set_choices(fmt::strings(choices));
    w.set_choice(if walk_in { OTHER } else { CORRECT });
    w.set_blocked(check.move_blocked.unwrap_or_default().into());
    w.set_goes(
        if check.left.0 > 0 {
            format!("{} left to pay goes with it", fmt::money_short(check.left))
        } else if check.advance.0 > 0 {
            format!("The advance of {} goes with it", fmt::money_short(check.advance))
        } else {
            String::new()
        }
        .into(),
    );
    w.set_name(check.name.into());
    w.set_phone(check.phone.into());
    for set in [Whose::set_find, Whose::set_new_name, Whose::set_error] {
        set(&w, "".into());
    }
    *st.borrow_mut() = State { doc, number: format!("{on} {}", check.number), left: check.left, found: Vec::new() };
    find(ctx, st, "");
    w.set_open(true);
}

/// The customer the box names in full: a choice from its list, or their whole mobile.
fn chosen(st: &St, text: &str) -> Option<Customer> {
    let t = text.trim();
    let phone = if all_digits(t) { normalize_phone(t) } else { String::new() };
    st.borrow().found.iter().find(|x| customer_choice(x) == t || (phone.len() == 10 && x.phone == phone)).cloned()
}

/// Shows who `text` finds, asks for the name with a mobile nobody has, and says when the one
/// chosen would then owe more than they may.
fn find(ctx: &Shared, st: &St, text: &str) {
    let ui = ctx.ui();
    let w = ui.global::<Whose>();
    let digits = all_digits(text);
    // A choice taken from the list is no new search.
    if chosen(st, text).is_none() || digits {
        let search = if digits { normalize_phone(text) } else { text.to_string() };
        let found: Vec<Customer> = if text.is_empty() { Vec::new() } else { ctx.store.borrow().customers(&search).unwrap_or_default().into_iter().take(6).collect() };
        let new = digits && search.len() == 10 && !found.iter().any(|x| x.phone == search);
        w.set_matches(fmt::model(found.iter().map(|x| Suggestion { value: customer_choice(x).into(), note: "".into() }).collect()));
        w.set_ask_name(new);
        w.set_note(if text.is_empty() || new || !found.is_empty() { "" } else { "Nobody found. Type all 10 digits of their mobile to add them." }.into());
        st.borrow_mut().found = found;
    }
    let who = chosen(st, text);
    let left = st.borrow().left;
    let over = who.and_then(|x| ctx.store.borrow().over_credit_limit(&CartCustomer { id: Some(x.id), ..Default::default() }, left).ok().flatten());
    w.set_over(over.map(|o| o.words()).unwrap_or_default().into());
    w.set_error("".into());
}

/// What the window asks for, or what is missing.
fn typed(w: &Whose, st: &St) -> Result<WhoFix, String> {
    match w.get_choice() {
        CORRECT => Ok(WhoFix::Correct { name: w.get_name().to_string(), phone: w.get_phone().to_string() }),
        OTHER => {
            let text = w.get_find();
            if let Some(x) = chosen(st, &text) {
                return Ok(WhoFix::Other(CartCustomer { id: Some(x.id), ..Default::default() }));
            }
            if !w.get_ask_name() {
                return Err("Choose the customer from the list, or type all 10 digits of a new mobile".into());
            }
            if w.get_new_name().trim().is_empty() {
                return Err("Type the new customer's name".into());
            }
            Ok(WhoFix::Other(CartCustomer { name: w.get_new_name().to_string(), phone: normalize_phone(&text), ..Default::default() }))
        }
        _ => Ok(WhoFix::WalkIn),
    }
}

fn save(ctx: &Shared, st: &St, owner: &User, who: &WhoFix, print: bool) {
    let ui = ctx.ui();
    let w = ui.global::<Whose>();
    let doc = st.borrow().doc;
    let done = ctx.store.borrow_mut().change_customer(owner, doc, who);
    if let Err(e) = done {
        return w.set_error(e.to_string().into());
    }
    w.set_open(false);
    ctx.toast(format!("Customer saved on {}", st.borrow().number), "success");
    // Where it was opened from says who it is for now.
    match doc {
        Doc::Bill(id) => {
            crate::bill::edited_elsewhere(ctx, true);
            ui.global::<People>().invoke_open_bill(id as i32);
            crate::people::refresh_bills(ctx);
            if print {
                crate::print::print_invoice(ctx, id, "thermal");
            }
        }
        Doc::Order(id) => {
            ui.global::<Tailor>().invoke_open(id as i32);
            if print {
                let bill = ctx.store.borrow().tailoring_order(id).ok().and_then(|o| o.invoice_id);
                match bill {
                    Some(bill) => crate::print::print_invoice(ctx, bill, "thermal"),
                    None => crate::print::print_slip(ctx, id),
                }
            }
        }
    }
    crate::upi::refresh_waiting(ctx);
    crate::home::refresh_badges(ctx);
    if ui.global::<App>().get_page() == "bill" {
        crate::bill::refresh_card_now(ctx);
    }
}

/// A change of customer in the bill's history.
pub fn history_line(f: &CustomerFix) -> String {
    let by = if f.who.is_empty() { String::new() } else { format!(" by {}", f.who) };
    format!("Changed on {} {}{by}: customer {} → {}", fmt::date_text(f.at.get(..10).unwrap_or("")), f.at.get(11..16).unwrap_or(""), f.from, f.to)
}
