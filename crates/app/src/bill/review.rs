//! The cashier keeps the original cart until an owner accepts an exact proposal.
//! All commands, including cancellation, run serially on the window thread.
use super::*;
use crate::counter::{percent, send, today};
use held::Status;
use retail_link::{LiveBill, Review, ReviewAction};
use retail_store::phones::PairedPhone;
use retail_store::sales::{
    SaleMargin,
    review::{LIFETIME, Quote},
};
use std::time::Instant;

pub(super) struct Request {
    original: Cart,
    qr: bool,
    proposal: Quote,
    version: String,
    until: Instant,
    alert_id: String,
    expires_at: i64,
}

impl Request {
    pub(super) fn log(&self, c: &Shared, event: &str) {
        let _ = c.store.borrow_mut().log_review(&self.proposal, event);
    }

    fn snapshot(&self, c: &Shared, held: bool) -> LiveBill {
        let q = &self.proposal;
        let cart = q.cart();
        let sale = q.sale();
        let co = q.checkout();
        let discounts = if cart.credits.is_empty() {
            cart.lines
                .iter()
                .map(|l| discount_text(l.discount).replace(['₹', ','], ""))
                .collect()
        } else {
            vec![]
        };
        let mut bill = LiveBill {
            state: if held { "Held" } else { "Review" }.into(),
            review: Some(Review {
                version: self.version.clone(),
                alert_id: self.alert_id.clone(),
                expires_at: self.expires_at,
                alerts: q.alerts(),
                discounts,
            }),
            cashier: c.actor().name,
            customer: cart
                .customer
                .as_ref()
                .map(|p| p.name.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| "Walk-in customer".into()),
            items: cart
                .lines
                .iter()
                .map(|l| Qty(l.qty))
                .sum::<Qty>()
                .to_string(),
            margin: percent(SaleMargin::combined_bps(q.margins())),
            ..Default::default()
        };
        for ((l, r), m) in cart.lines.iter().zip(&sale.lines).zip(q.margins()) {
            let mut line = today::line(
                &l.description,
                Qty(l.qty),
                Paise(l.unit_price),
                r.total_discount(),
                Some(r.net),
            );
            line.service = l.is_service;
            if let Some(m) = m {
                line.selling = m.selling.format_inr();
                line.floor = m.floor.format_inr();
                line.margin = percent(m.margin_bps());
                line.below = m.below;
            }
            if let Some(short) = q
                .shortfalls()
                .iter()
                .find(|x| Some(x.variant_id) == l.variant_id)
            {
                line.note = format!("Stock {} · Requested {}", short.on_hand, short.wanted);
            }
            bill.lines.push(line);
        }
        today::totals(&mut bill, &sale.totals, q.charges_gst());
        today::add(&mut bill, "Exchange credit", -co.advance_applied);
        for (mode, amount) in &co.payments {
            today::add(&mut bill, mode.label(), *amount);
        }
        today::add(&mut bill, "UPI waiting", co.upi_waiting);
        today::add(&mut bill, "Due", q.due());
        bill
    }
}

fn quote(c: &Shared, form: &Form, cart: &Cart, qr: bool) -> Result<Quote, String> {
    let (co, _) = checkout_form(c, form, cart, None, qr)?;
    c.store
        .borrow()
        .quote_for_phone(&c.actor(), cart, &co)
        .map_err(|e| e.to_string())
}

pub(super) fn pin(c: &Shared, st: &State, why: &str, qr: bool) {
    let s = st.clone();
    let title = if why == APPROVAL_REQUIRED {
        why.to_string()
    } else if why.is_empty() {
        "Owner approval".to_string()
    } else {
        format!("Owner approval: {why}")
    };
    c.ask_owner_pin(
        &title,
        "Why does the owner approve this bill?",
        move |c, owner, reason| {
            finalize(c, &s, Some(OwnerOverride { owner, reason }), qr);
        },
    );
}

pub(super) fn clear(c: &Shared, st: &State, event: &str) {
    let mut s = st.borrow_mut();
    if let Some(r) = s.request.take() {
        r.log(c, event);
    }
    s.grant = None;
    s.review_qr = false;
    let ui = c.ui();
    let b = ui.global::<Bill>();
    b.set_review_stage("".into());
    b.set_review_message("".into());
    b.set_approved(false);
}

pub(super) fn lock(c: &Shared, st: &State) {
    clear(c, st, "Locked");
    for held in st.borrow_mut().held.drain(..) {
        if let Some(r) = held.waiting() {
            r.log(c, "Locked");
        }
    }
}

// Only one version is actionable across all owner phones. A new checkout
// never replaces an older request which the owner is already reviewing.
pub(super) fn front(s: &BillState) -> Option<&Request> {
    s.held
        .iter()
        .find_map(held::Held::waiting)
        .or(s.request.as_ref())
}

pub(super) fn publish_next(c: &Shared, st: &State) {
    held::update(c, st);
    let bill = {
        let s = st.borrow();
        front(&s).map(|r| r.snapshot(c, s.held.iter().any(|h| h.waiting().is_some())))
    };
    if let Some(bill) = bill {
        send(c, bill);
    } else {
        refresh(c, st);
    }
}

fn expire(c: &Shared, st: &State, now: Instant) {
    if c.user().is_none() {
        return;
    }
    let mut changed = false;
    for h in &mut st.borrow_mut().held {
        match &h.status {
            Status::Waiting(r) if r.until <= now => r.log(c, "Expired"),
            Status::Approved(g) if g.expired() => (),
            _ => continue,
        }
        h.status = Status::Expired;
        changed = true;
    }
    if st.borrow().request.as_ref().is_some_and(|r| r.until <= now) {
        clear(c, st, "Expired");
        c.toast("Request expired", "warning");
        changed = true;
    }
    if st.borrow().grant.as_ref().is_some_and(|g| g.expired()) {
        st.borrow_mut().grant = None;
        refresh(c, st);
    }
    if changed {
        publish_next(c, st);
    }
}

fn open(c: &Shared, st: &State) -> Result<(), String> {
    let ui = c.ui();
    let b = ui.global::<Bill>();
    if !ui.global::<crate::Phones>().get_can_request() {
        return Err("Owner phone unavailable".into());
    }
    if !b.get_can_finish()
        || b.get_finished()
        || st.borrow().editing.is_some()
        || c.user().is_none()
    {
        return Err("Check the bill first".into());
    }
    let cart = st.borrow().cart.clone();
    let qr = st.borrow().review_qr;
    let proposal = quote(c, &Form::read(c, st), &cart, qr)?;
    c.store
        .borrow_mut()
        .log_review(&proposal, "Requested · 5 min")
        .map_err(|e| e.to_string())?;
    let until = Instant::now() + LIFETIME;
    let request = Request {
        original: cart,
        qr,
        proposal,
        version: new_client_key(),
        alert_id: new_client_key(),
        expires_at: (time::OffsetDateTime::now_utc() + LIFETIME).unix_timestamp(),
        until,
    };
    st.borrow_mut().request = Some(request);
    b.set_review_stage("waiting".into());
    publish_next(c, st);
    let weak = Rc::downgrade(c);
    let state = st.clone();
    slint::Timer::single_shot(LIFETIME, move || {
        let Some(c) = weak.upgrade() else { return };
        expire(&c, &state, Instant::now());
    });
    Ok(())
}

pub(super) fn wire(c: &Shared, st: &State) {
    let (c, st) = (c.clone(), st.clone());
    let ui = c.ui();
    ui.global::<Bill>().on_review(move |action| {
        let ui = c.ui();
        let b = ui.global::<Bill>();
        if action == "ask" {
            if st.borrow().request.is_none()
                && let Err(e) = open(&c, &st)
            {
                c.toast(e, "danger");
            }
            return;
        }
        if b.get_review_stage().is_empty() {
            return;
        }
        if action == "hold" {
            b.invoke_hold();
            return;
        }
        let why = b.get_review_message();
        let qr = st.borrow().review_qr;
        clear(&c, &st, "Cancelled");
        refresh(&c, &st);
        if action == "pin" {
            pin(&c, &st, &why, qr);
        }
    });
}

fn propose(
    c: &Shared,
    form: &Form,
    request: &Request,
    index: usize,
    text: &str,
) -> Result<Quote, String> {
    let mut cart = request.proposal.cart().clone();
    if !cart.credits.is_empty() {
        return Err("No discounts on exchanges".into());
    }
    if text.len() > 16
        || !text
            .trim_end_matches('%')
            .chars()
            .all(|x| x.is_ascii_digit() || x == '.')
    {
        return Err("Check discount".into());
    }
    let discount = parse_discount(text)?;
    let Some(line) = cart.lines.get_mut(index) else {
        return Err("Item unavailable".into());
    };
    line.discount = discount;
    if cart.discount_reason.is_empty() {
        cart.discount_reason = "Owner discretion".into();
    }
    if form.discount_open && form.bill_discount.trim().ends_with('%') {
        let CartDiscount::Percent(bps) = parse_discount(&form.bill_discount)? else {
            return Err("Check bill discount".into());
        };
        cart.bill_discount = 0;
        let p = c
            .store
            .borrow()
            .preview_sale(&cart)
            .map_err(|e| e.to_string())?;
        cart.bill_discount = p.totals.net.mul_bps(bps).0;
    }
    quote(c, form, &cart, request.qr)
}

pub(crate) fn pending_version(st: &State) -> Option<String> {
    front(&st.borrow()).map(|r| r.version.clone())
}

pub(crate) fn answer(
    c: &Shared,
    phone: &PairedPhone,
    version: String,
    action: ReviewAction,
) -> String {
    let Some(st) = c.bill_state.borrow().clone() else {
        return "Request closed".into();
    };
    if c.user().is_none() || pending_version(&st).as_deref() != Some(version.as_str()) {
        return "Request closed".into();
    }
    let index = st.borrow().held.iter().position(|h| h.waiting().is_some());
    let (mut request, form, unchanged) = if let Some(i) = index {
        let mut s = st.borrow_mut();
        let h = &mut s.held[i];
        let r = h.take_request().unwrap();
        let valid = c
            .store
            .borrow()
            .held_cart(h.key.id)
            .is_ok_and(|(token, cart)| token == h.key.token && cart == r.original);
        (r, h.form.clone(), valid)
    } else {
        let ui = c.ui();
        if ui.global::<crate::App>().get_page() != "bill"
            || ui.global::<Bill>().get_review_stage() != "waiting"
        {
            return "Request closed".into();
        }
        let r = st.borrow_mut().request.take().unwrap();
        let valid = r.original == st.borrow().cart;
        (r, Form::read(c, &st), valid)
    };
    if Instant::now() >= request.until
        || !unchanged
        || !quote(c, &form, request.proposal.cart(), request.qr)
            .is_ok_and(|q| q == request.proposal)
    {
        request.log(c, "Expired or changed");
        if let Some(i) = index {
            st.borrow_mut().held[i].status = Status::Expired;
        } else {
            clear(c, &st, "Closed");
        }
        publish_next(c, &st);
        c.toast("Bill changed or request expired", "warning");
        return "Request closed".into();
    }
    if let ReviewAction::Discount { line, value } = action {
        let result = match propose(c, &form, &request, line as usize, &value) {
            Ok(next) => {
                request.proposal = next;
                request.version = new_client_key();
                String::new()
            }
            Err(e) => e,
        };
        if let Some(i) = index {
            st.borrow_mut().held[i].status = Status::Waiting(Box::new(request));
        } else {
            st.borrow_mut().request = Some(request);
        }
        if result.is_empty() {
            publish_next(c, &st);
        }
        return result;
    }
    let (approve, reason) = match action {
        ReviewAction::Approve { reason } => (true, reason),
        ReviewAction::Reject { reason } => (false, reason),
        _ => unreachable!(),
    };
    let decision = c.store.borrow_mut().decide_review(
        request.proposal,
        phone,
        approve,
        &reason,
        request.until,
    );
    if index.is_none() {
        clear(c, &st, "Closed");
    }
    let result = match decision {
        Ok(Some(grant)) => {
            if let Some(i) = index {
                let total = grant.payable().format_inr_short();
                st.borrow_mut().held[i].status = Status::Approved(Box::new(grant));
                c.toast(format!("Held bill approved · {total}"), "success");
            } else {
                let mut s = st.borrow_mut();
                s.typing = None;
                s.cart = grant.cart().clone();
                s.grant = Some(grant);
                c.toast("Owner approved", "success");
            }
            String::new()
        }
        Ok(None) => {
            if let Some(i) = index {
                st.borrow_mut().held[i].status = Status::Declined;
                c.toast("Held bill declined", "warning");
            } else {
                c.toast(format!("Owner declined · {reason}"), "warning");
            }
            String::new()
        }
        Err(e) => {
            if let Some(i) = index {
                st.borrow_mut().held[i].status = Status::Expired;
            }
            c.error(&e);
            "Request closed".into()
        }
    };
    publish_next(c, &st);
    result
}
