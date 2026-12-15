//! The cashier keeps the original cart until an owner accepts an exact proposal.
//! All commands, including cancellation, run serially on the window thread.
use super::*;
use crate::counter::{percent, send, today};
use retail_link::{LiveBill, Review, ReviewAction};
use retail_store::phones::PairedPhone;
use retail_store::sales::{
    SaleMargin,
    review::{LIFETIME, Quote},
};
use std::time::Instant;

pub(super) struct Request {
    original: Cart,
    proposal: Quote,
    version: String,
    until: Instant,
}

impl Request {
    fn snapshot(&self, c: &Shared) -> LiveBill {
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
            state: "Review".into(),
            review: Some(Review {
                version: self.version.clone(),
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

fn quote(c: &Shared, st: &State, cart: &Cart) -> Result<Quote, String> {
    let qr = st.borrow().review_qr;
    let (co, _) = checkout(c, st, cart, qr)?;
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
        let _ = c.store.borrow_mut().log_review(&r.proposal, event);
    }
    s.grant = None;
    s.review_qr = false;
    let ui = c.ui();
    let b = ui.global::<Bill>();
    b.set_review_stage("".into());
    b.set_review_message("".into());
    b.set_approved(false);
}

fn open(c: &Shared, st: &State) -> Result<(), String> {
    let ui = c.ui();
    let b = ui.global::<Bill>();
    if ui.global::<crate::Phones>().get_reviewers() == 0 {
        return Err("Owner phone offline".into());
    }
    if !b.get_can_finish()
        || b.get_finished()
        || st.borrow().editing.is_some()
        || c.user().is_none()
    {
        return Err("Check the bill first".into());
    }
    let cart = st.borrow().cart.clone();
    let proposal = quote(c, st, &cart)?;
    c.store
        .borrow_mut()
        .log_review(&proposal, "Requested · 5 min")
        .map_err(|e| e.to_string())?;
    let until = Instant::now() + LIFETIME;
    let request = Request {
        original: cart,
        proposal,
        version: new_client_key(),
        until,
    };
    let bill = request.snapshot(c);
    st.borrow_mut().request = Some(request);
    b.set_review_stage("waiting".into());
    send(c, bill);
    let weak = Rc::downgrade(c);
    let state = st.clone();
    slint::Timer::single_shot(LIFETIME, move || {
        let Some(c) = weak.upgrade() else { return };
        if state
            .borrow()
            .request
            .as_ref()
            .is_some_and(|r| r.until == until)
        {
            clear(&c, &state, "Expired");
            refresh(&c, &state);
            c.toast("Request expired", "warning");
        } else if state.borrow().grant.as_ref().is_some_and(|g| g.expired()) {
            state.borrow_mut().grant = None;
            if c.user().is_some() {
                refresh(&c, &state);
            }
        }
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
        let why = b.get_review_message();
        let qr = st.borrow().review_qr;
        clear(&c, &st, "Cancelled");
        refresh(&c, &st);
        match action.as_str() {
            "pin" => pin(&c, &st, &why, qr),
            "hold" => b.invoke_hold(),
            _ => {}
        }
    });
}

fn propose(
    c: &Shared,
    st: &State,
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
    let ui = c.ui();
    let b = ui.global::<Bill>();
    if b.get_discount_open() && b.get_bill_discount().trim().ends_with('%') {
        let CartDiscount::Percent(bps) = parse_discount(&b.get_bill_discount())? else {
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
    quote(c, st, &cart)
}

pub(crate) fn pending_version(st: &State) -> Option<String> {
    st.borrow().request.as_ref().map(|r| r.version.clone())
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
    let ui = c.ui();
    let b = ui.global::<Bill>();
    if ui.global::<crate::App>().get_page() != "bill"
        || b.get_review_stage() != "waiting"
        || c.user().is_none()
        || pending_version(&st).as_deref() != Some(version.as_str())
    {
        return "Request closed".into();
    }
    let mut request = st.borrow_mut().request.take().unwrap();
    if Instant::now() >= request.until
        || request.original != st.borrow().cart
        || !quote(c, &st, request.proposal.cart()).is_ok_and(|q| q == request.proposal)
    {
        let _ = c
            .store
            .borrow_mut()
            .log_review(&request.proposal, "Expired or changed");
        clear(c, &st, "Closed");
        refresh(c, &st);
        c.toast("Bill changed or request expired", "warning");
        return "Request closed".into();
    }
    if let ReviewAction::Discount { line, value } = action {
        let result = match propose(c, &st, &request, line as usize, &value) {
            Ok(next) => {
                request.proposal = next;
                request.version = new_client_key();
                send(c, request.snapshot(c));
                String::new()
            }
            Err(e) => e,
        };
        st.borrow_mut().request = Some(request);
        return result;
    }
    let (approve, reason) = match action {
        ReviewAction::Approve { reason } => (true, reason),
        ReviewAction::Reject { reason } => (false, reason),
        _ => unreachable!(),
    };
    let cart = request.proposal.cart().clone();
    let decision = c.store.borrow_mut().decide_review(
        request.proposal,
        phone,
        approve,
        &reason,
        request.until,
    );
    clear(c, &st, "Closed");
    let result = match decision {
        Ok(Some(grant)) => {
            let mut s = st.borrow_mut();
            s.typing = None;
            s.cart = cart;
            s.grant = Some(grant);
            c.toast("Owner approved", "success");
            String::new()
        }
        Ok(None) => {
            c.toast(format!("Owner declined · {reason}"), "warning");
            String::new()
        }
        Err(e) => {
            c.error(&e);
            "Request closed".into()
        }
    };
    refresh(c, &st);
    result
}
