//! Returns and exchanges screen.

use std::cell::RefCell;
use std::rc::Rc;

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::StoreError;
use retail_store::clock::{display_date, today};
use retail_store::held::{HeldAction, HeldItem, HeldState};
use retail_store::returns::{CLAIM_KINDS, CONDITIONS, REASONS, RESPONSIBILITY, ReturnInfo, ReturnRequest, Settlement};
use retail_store::sales::{OwnerOverride, new_client_key};
use slint::ComponentHandle;

use crate::ctx::go;
use crate::{ListRow, ReturnLine, Returns, Shared, fmt};

#[derive(Default)]
struct State {
    info: Option<ReturnInfo>,
    qty: Vec<(i64, String)>,
    client_key: String,
    /// The item scanned when no bill was found, for a return without a bill.
    no_bill: Option<retail_store::catalog::VariantInfo>,
    /// Still unpaid on the bill: a refund or an exchange takes it off the customer's dues first.
    unpaid: Paise,
}

type St = Rc<RefCell<State>>;

fn row(id: i64, title: String, sub: String, a: String, b: String, c: String, tag: &str, kind: &str) -> ListRow {
    ListRow { id: id as i32, title: title.into(), sub: sub.into(), a: a.into(), b: b.into(), c: c.into(), tag: tag.into(), kind: kind.into(), bar: 0.0, ..Default::default() }
}

/// Returns and exchanges done in the chosen period, newest first. An employee sees today's.
fn refresh_done(ctx: &Shared) {
    let ui = ctx.ui();
    let r = ui.global::<Returns>();
    let t = today();
    let employee = ctx.user().is_some_and(|u| !u.is_owner() && !u.is_accountant());
    let from = match r.get_done_range() {
        _ if employee => Some(t),
        0 => Some(t),
        1 => Some(t - time::Duration::days(6)),
        2 => time::Date::from_calendar_date(t.year(), t.month(), 1).ok(),
        _ => None,
    };
    let list = ctx.store.borrow().returns_done(from, 500).unwrap_or_default();
    let live: Vec<_> = list.iter().filter(|d| !d.undone).collect();
    let total: Paise = live.iter().map(|d| d.amount).sum();
    r.set_done_total(if live.is_empty() { String::new() } else { format!("{} · {} came back", fmt::plural(live.len() as i64, "credit note", "credit notes"), total.format_inr()) }.into());
    r.set_done_list(fmt::model(
        list.into_iter()
            .map(|d| {
                let who = if d.customer.is_empty() { "Walk-in customer".to_string() } else { d.customer.clone() };
                let kind = if d.undone { "danger" } else if d.waiting { "warning" } else { "info" };
                // The unpaid part of a bill came off the customer's dues, not refunded or credit.
                let dues = if d.off_dues.0 > 0 && !d.undone && d.off_dues < d.amount { format!(" · {} off dues", d.off_dues.format_inr()) } else { String::new() };
                row(
                    d.invoice_id.unwrap_or(0),
                    d.items.clone(),
                    format!("{} · {} · {who} · {}{dues}", d.number, d.kind, fmt::date_text(&d.date)),
                    if d.bill.is_empty() { "–".into() } else { d.bill.clone() },
                    if d.used_on.is_empty() { "–".into() } else { d.used_on.clone() },
                    d.amount.format_inr(),
                    &d.outcome,
                    kind,
                )
            })
            .collect(),
    ));
}

/// Exchange credit waiting for a new bill, on Returns & exchanges, and the list of returns
/// and exchanges done.
pub fn refresh_credits(ctx: &Shared) {
    refresh_done(ctx);
    let credits = ctx.store.borrow().open_credits(None).unwrap_or_default();
    ctx.ui().global::<Returns>().set_credits(fmt::model(
        credits
            .into_iter()
            .map(|c| {
                let from = if c.from_bill.is_empty() { "returned without a bill".to_string() } else { format!("from bill {}", c.from_bill) };
                let who = if c.customer_name.is_empty() { "Walk-in".to_string() } else { c.customer_name.clone() };
                let tag = if c.used.0 > 0 { format!("{} used", c.used.format_inr()) } else { fmt::date_text(&c.date) };
                row(c.id, c.items.clone(), format!("{} · {from}", c.number), who, String::new(), c.left().format_inr(), &tag, "info")
            })
            .collect(),
    ));
}

fn refresh_held(ctx: &Shared) {
    let claims = ctx.store.borrow().vendor_claims(true).unwrap_or_default();
    ctx.ui().global::<Returns>().set_claims(fmt::model(
        claims
            .into_iter()
            .map(|c| {
                let bill = if c.bill.is_empty() { "bill not known".to_string() } else { format!("bill {}", c.bill) };
                let (tag, kind) = match c.days {
                    0 => ("Since today".to_string(), "info"),
                    d if d > 30 => (format!("{d} days"), "warning"),
                    d => (fmt::plural(d, "day", "days"), "info"),
                };
                row(c.id, c.item, format!("{} · {} · {bill} · {}", c.number, c.vendor, c.problem), c.qty.to_string(), String::new(), c.value.format_inr(), &tag, kind)
            })
            .collect(),
    ));
    let held = ctx.store.borrow().held_items().unwrap_or_default();
    ctx.ui().global::<Returns>().set_held(fmt::model(
        held.into_iter()
            .map(|h| {
                let kind = match h.state {
                    HeldState::Damaged => "danger",
                    HeldState::Vendor => "info",
                    _ => "warning",
                };
                let sub = [h.return_number.as_str(), h.reason.as_str(), h.condition.as_str()].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
                row(h.id, h.name, sub, h.qty.to_string(), String::new(), h.value.format_inr(), h.state.label(), kind)
            })
            .collect(),
    ));
}

/// Where the chosen condition sends the item, in words.
fn show_destination(r: &Returns) {
    let (_, dest) = CONDITIONS[r.get_condition().clamp(0, CONDITIONS.len() as i32 - 1) as usize];
    let sale = dest == retail_store::returns::Destination::Available;
    r.set_dest_sale(sale);
    r.set_dest_text(
        if sale {
            "This goes back on sale.".to_string()
        } else {
            let state = HeldState::parse(dest.held_state()).map(|h| h.label()).unwrap_or("To check");
            format!("This stays out of sale until the owner decides (Held items below: {state}).")
        }
        .into(),
    );
}

fn amount_preview(st: &State) -> Paise {
    let Some(info) = &st.info else { return Paise::ZERO };
    st.qty
        .iter()
        .filter_map(|(id, q)| {
            let l = info.lines.iter().find(|l| l.line_id == *id)?;
            Qty::parse(q).ok().filter(|q| q.is_positive()).map(|q| q.times(l.unit_net))
        })
        .sum()
}

fn show_bill(ctx: &Shared, st: &St) {
    let ui = ctx.ui();
    let r = ui.global::<Returns>();
    let s = st.borrow();
    let Some(info) = &s.info else {
        r.set_has_bill(false);
        return;
    };
    let t = today();
    r.set_has_bill(true);
    r.set_bill_title(format!("{} · {} · {}", info.number, display_date(info.date), info.customer_name).into());
    let ok_r = info.can_return(t);
    let ok_e = info.can_exchange(t);
    r.set_return_by(
        match info.return_by {
            Some(d) if ok_r => format!("Return by {}", display_date(d)),
            Some(d) => format!("Return period ended {}", display_date(d)),
            None => "No returns, exchange only".to_string(),
        }
        .into(),
    );
    r.set_return_kind(if ok_r { "success" } else if info.return_by.is_none() { "neutral" } else { "danger" }.into());
    r.set_exchange_by(if ok_e { format!("Exchange by {}", display_date(info.exchange_by)) } else { format!("Exchange period ended {}", display_date(info.exchange_by)) }.into());
    r.set_exchange_kind(if ok_e { "success" } else { "danger" }.into());
    r.set_lines(fmt::model(
        info.lines
            .iter()
            .map(|l| ReturnLine {
                id: l.line_id as i32,
                // The item under its name now ("XL", not the "xl" typed when it was sold).
                name: l.variant_id.and_then(|v| c_store_name(ctx, v)).unwrap_or_else(|| l.description.clone()).into(),
                sold: l.sold.to_string().into(),
                left: if l.is_service { "0".into() } else { l.remaining().to_string().into() },
                each: fmt::money(l.unit_net),
                qty: s.qty.iter().find(|(id, _)| *id == l.line_id).map(|(_, q)| q.clone()).unwrap_or_default().into(),
                service: l.is_service,
            })
            .collect(),
    ));
    show_amount(&r, &s);
}

/// The amount, and for a refund or an exchange on a bill not fully paid, the part that only
/// comes off the customer's dues, so the counter never pays back or gives credit for money
/// that was not paid.
fn show_amount(r: &Returns, s: &State) {
    let amount = amount_preview(s);
    let unpaid = s.unpaid.min(amount);
    r.set_amount(amount.format_inr().into());
    r.set_off_dues(if unpaid.is_zero() { "".into() } else { unpaid.format_inr().into() });
    r.set_paid_back((amount - unpaid).format_inr().into());
}

fn load(ctx: &Shared, st: &St, invoice_id: i64) {
    match ctx.store.borrow().return_info(invoice_id) {
        Ok(info) => {
            let mut s = st.borrow_mut();
            // Suggest returning one of a single-line bill; otherwise let the user choose.
            s.qty = info.lines.iter().map(|l| (l.line_id, if info.lines.len() == 1 && l.remaining() == Qty::ONE && !l.is_service { "1".to_string() } else { String::new() })).collect();
            s.unpaid = ctx.store.borrow().unpaid_on_bill(invoice_id).unwrap_or(Paise::ZERO);
            s.info = Some(info);
            s.client_key = new_client_key();
        }
        Err(e) => ctx.error(&e),
    }
    let ui = ctx.ui();
    let r = ui.global::<Returns>();
    r.set_error("".into());
    r.set_done("".into());
    // A bill that can no longer be refunded (sold with no returns, or past its return date)
    // but can still be exchanged starts on Exchange.
    let t = today();
    let exchange_only = st.borrow().info.as_ref().is_some_and(|i| !i.can_return(t) && i.can_exchange(t));
    r.set_settle(if exchange_only { 1 } else { 0 });
    show_bill(ctx, st);
}

/// `late` is the owner's approval and the kind of defect or service claim, after the window.
fn submit(ctx: &Shared, st: &St, late: Option<(OwnerOverride, String)>) {
    let ui = ctx.ui();
    let r = ui.global::<Returns>();
    let req = {
        let s = st.borrow();
        let Some(info) = &s.info else { return };
        let mut lines = Vec::new();
        for (id, q) in &s.qty {
            if q.trim().is_empty() {
                continue;
            }
            match Qty::parse(q) {
                Ok(q) if q.is_positive() => lines.push((*id, q)),
                Ok(_) => {}
                Err(e) => return r.set_error(e.to_string().into()),
            }
        }
        let settlement = match r.get_settle() {
            0 => Settlement::Refund([PaymentMode::Cash, PaymentMode::Upi, PaymentMode::Card, PaymentMode::Bank][r.get_refund_mode().clamp(0, 3) as usize]),
            1 => Settlement::ExchangeCredit,
            _ => Settlement::ReduceDues,
        };
        let (condition, destination) = CONDITIONS[r.get_condition().clamp(0, CONDITIONS.len() as i32 - 1) as usize];
        ReturnRequest {
            invoice_id: info.invoice_id,
            lines,
            reason: REASONS[r.get_reason().clamp(0, REASONS.len() as i32 - 1) as usize].to_string(),
            destination,
            settlement,
            client_key: s.client_key.clone(),
            late_override: late.as_ref().map(|(o, _)| o.clone()),
            condition: condition.to_string(),
            responsibility: RESPONSIBILITY[r.get_responsibility().clamp(0, RESPONSIBILITY.len() as i32 - 1) as usize].to_string(),
            claim: late.as_ref().map(|(_, k)| k.clone()).unwrap_or_default(),
        }
    };
    let user = ctx.actor();
    let result = ctx.store.borrow_mut().post_return(&user, &req);
    match result {
        Ok(res) => {
            let exchange = req.settlement == Settlement::ExchangeCredit;
            let text = match req.settlement {
                Settlement::Refund(m) if res.dues_reduced.0 > 0 => format!(
                    "Credit note {}. {} cancels what was still unpaid on the bill; give back {} by {}.",
                    res.number,
                    res.dues_reduced.format_inr(),
                    (res.amount - res.dues_reduced).format_inr(),
                    m.label()
                ),
                Settlement::Refund(m) => format!("Credit note {}. Give back {} by {}.", res.number, res.amount.format_inr(), m.label()),
                Settlement::ReduceDues => format!("Credit note {}. {} taken off the customer's dues.", res.number, res.amount.format_inr()),
                Settlement::ExchangeCredit if res.dues_reduced >= res.amount => format!(
                    "Credit note {}. {} was not paid yet, so it all comes off the customer's dues; there is no credit for the new bill.",
                    res.number,
                    res.amount.format_inr()
                ),
                Settlement::ExchangeCredit if res.dues_reduced.0 > 0 => format!(
                    "Credit note {}. {} comes off what was still unpaid on the bill; {} credit is ready for the new bill.",
                    res.number,
                    res.dues_reduced.format_inr(),
                    (res.amount - res.dues_reduced).format_inr()
                ),
                Settlement::ExchangeCredit => format!("Credit note {}. {} credit is ready for the new bill.", res.number, res.amount.format_inr()),
            };
            let credit = if exchange { ctx.store.borrow().credit_by_number(&res.number).ok().flatten().filter(|c| c.left().0 > 0).map(|c| c.id) } else { None };
            if let (Some(id), Some(bill)) = (credit, ctx.bill_state.borrow().clone()) {
                crate::bill::add_credit(ctx, &bill, id);
            }
            r.set_done_credit(credit.unwrap_or(0) as i32);
            refresh_credits(ctx);
            let text = if late.is_some() { format!("{} Recorded as a {} claim.", text, req.claim.to_lowercase()) } else { text };
            r.set_done(text.into());
            r.set_done_exchange(exchange);
            r.set_error("".into());
            r.set_lc_open(false);
            st.borrow_mut().info = None;
            r.set_has_bill(false);
            r.set_find("".into());
            r.set_matches(fmt::model(vec![]));
            refresh_held(ctx);
        }
        // After the return window it is a defect or service claim, never a plain late return.
        Err(StoreError::NeedsApproval(msg)) if late.is_none() && msg.contains("defect or service claim") => {
            let mut m = msg.clone();
            if let Some(f) = m.get_mut(0..1) {
                f.make_ascii_uppercase();
            }
            r.set_lc_message(format!("{m}.").into());
            r.set_lc_kinds(fmt::strings(CLAIM_KINDS.iter().map(|k| k.to_string())));
            let suggested = REASONS[r.get_reason().clamp(0, REASONS.len() as i32 - 1) as usize];
            r.set_lc_kind(CLAIM_KINDS.iter().position(|k| *k == suggested).unwrap_or(0) as i32);
            r.set_lc_found("".into());
            r.set_lc_error("".into());
            r.set_lc_open(true);
        }
        Err(StoreError::NeedsApproval(msg)) if late.is_none() => {
            let s2 = st.clone();
            ctx.ask_owner_pin(&format!("Owner approval: {msg}"), "", move |c, owner, _| submit(c, &s2, Some((OwnerOverride { owner, reason: String::new() }, String::new()))));
        }
        Err(e) => {
            r.set_error(e.to_string().into());
            r.set_lc_error(e.to_string().into());
        }
    }
}

/// The defect or service claim dialog's "Take it back as a claim".
fn submit_claim(ctx: &Shared, st: &St) {
    let ui = ctx.ui();
    let r = ui.global::<Returns>();
    let found = r.get_lc_found().trim().to_string();
    if found.is_empty() {
        return r.set_lc_error("Say what was found when the item was checked".into());
    }
    let kind = CLAIM_KINDS[r.get_lc_kind().clamp(0, CLAIM_KINDS.len() as i32 - 1) as usize].to_string();
    if ctx.is_owner() {
        submit(ctx, st, Some((OwnerOverride { owner: ctx.actor(), reason: found }, kind)));
    } else {
        let s2 = st.clone();
        ctx.ask_owner_pin("Owner approval: a defect or service claim after the return window", "", move |c, owner, _| submit(c, &s2, Some((OwnerOverride { owner, reason: found }, kind))));
    }
}

/// Opens "Exchange without a bill" for the item scanned when no bill was found.
fn open_no_bill(ctx: &Shared, st: &St) {
    let Some(v) = st.borrow().no_bill.clone() else { return };
    let ui = ctx.ui();
    let r = ui.global::<Returns>();
    r.set_nb_title(format!("Exchange {} without a bill", v.display_name()).into());
    let price = ctx.store.borrow().no_bill_price(v.variant_id).ok().flatten();
    r.set_nb_price(
        match &price {
            Some(p) => format!(
                "Credit for each piece: {}, the lowest it sold for in the last {} days ({} on {}); today's price is {}. The credit is for a new bill now, never money.",
                p.unit.format_inr(),
                retail_store::nobill::PRICE_DAYS,
                p.bill,
                fmt::date_text(&p.date),
                p.current.format_inr()
            ),
            None => format!("{} has not sold on a bill in the last {} days, so its price cannot be checked. It cannot be taken back without a bill.", v.display_name(), retail_store::nobill::PRICE_DAYS),
        }
        .into(),
    );
    r.set_nb_qty("1".into());
    r.set_nb_reason(0);
    r.set_nb_condition(0);
    r.set_nb_phone("".into());
    r.set_nb_name("".into());
    r.set_nb_why("".into());
    r.set_nb_error("".into());
    st.borrow_mut().client_key = new_client_key();
    no_bill_preview(ctx, st);
    r.set_nb_open(true);
}

fn no_bill_preview(ctx: &Shared, st: &St) {
    let ui = ctx.ui();
    let r = ui.global::<Returns>();
    let Some(v) = st.borrow().no_bill.clone() else { return };
    let price = ctx.store.borrow().no_bill_price(v.variant_id).ok().flatten();
    let (_, dest) = CONDITIONS[r.get_nb_condition().clamp(0, CONDITIONS.len() as i32 - 1) as usize];
    let goes = if dest == retail_store::returns::Destination::Available { "It goes back on sale." } else { "It stays out of sale until the owner decides." };
    let text = match (Qty::parse(r.get_nb_qty().trim()), price) {
        (Ok(q), Some(p)) if q.is_positive() && q.is_whole() => format!("{}: {} credit on a new bill. {goes}", pieces(q), q.times(p.unit).format_inr()),
        _ => String::new(),
    };
    r.set_nb_preview(text.into());
}

fn save_no_bill(ctx: &Shared, st: &St) {
    let ui = ctx.ui();
    let r = ui.global::<Returns>();
    let Some(v) = st.borrow().no_bill.clone() else { return };
    let qty = match Qty::parse(r.get_nb_qty().trim()) {
        Ok(q) => q,
        Err(_) => return r.set_nb_error("Say how many pieces".into()),
    };
    let why = r.get_nb_why().trim().to_string();
    if why.is_empty() {
        return r.set_nb_error("Say why it is taken back without a bill".into());
    }
    let (condition, destination) = CONDITIONS[r.get_nb_condition().clamp(0, CONDITIONS.len() as i32 - 1) as usize];
    let req = retail_store::nobill::NoBillRequest {
        variant_id: v.variant_id,
        qty,
        destination,
        reason: REASONS[r.get_nb_reason().clamp(0, REASONS.len() as i32 - 1) as usize].to_string(),
        condition: condition.to_string(),
        customer_name: r.get_nb_name().to_string(),
        customer_phone: r.get_nb_phone().to_string(),
        client_key: st.borrow().client_key.clone(),
    };
    let post = move |c: &Shared, owner: retail_store::setup::User, st: &St| {
        let user = c.actor();
        let result = c.store.borrow_mut().post_no_bill_return(&user, &OwnerOverride { owner, reason: why.clone() }, &req);
        let ui = c.ui();
        let r = ui.global::<Returns>();
        match result {
            Ok(res) => {
                if let Some(bill) = c.bill_state.borrow().clone() {
                    if let Ok(Some(cr)) = c.store.borrow().credit_by_number(&res.number) {
                        crate::bill::add_credit(c, &bill, cr.id);
                    }
                }
                r.set_nb_open(false);
                st.borrow_mut().no_bill = None;
                r.set_nb_allowed(false);
                r.set_find("".into());
                r.set_done(format!("Returned without a bill: {}. {} credit is ready for the new bill, for goods only.", res.number, res.amount.format_inr()).into());
                r.set_done_exchange(true);
                refresh_held(c);
            }
            Err(e) => r.set_nb_error(e.to_string().into()),
        }
    };
    if ctx.is_owner() {
        post(ctx, ctx.actor(), st);
    } else {
        let s2 = st.clone();
        ctx.ask_owner_pin("Owner approval: an exchange without a bill", "", move |c, owner, _| post(c, owner, &s2));
    }
}

pub fn wire(ctx: &Shared) {
    let st: St = Rc::new(RefCell::new(State::default()));
    let ui = ctx.ui();
    let r = ui.global::<Returns>();
    r.set_reasons(fmt::strings(REASONS.iter().map(|s| s.to_string())));
    r.set_conditions(fmt::strings(CONDITIONS.iter().map(|(c, _)| c.to_string())));
    r.set_responsibilities(fmt::strings(RESPONSIBILITY.iter().map(|s| s.to_string())));
    show_destination(&r);
    let c = ctx.clone();
    r.on_reason_changed(move || {
        // A defect means the item is not fine as it is, and says who is likely responsible
        // (Returns PRD §11.1: never back on sale by default). The person can change both.
        let ui = c.ui();
        let r = ui.global::<Returns>();
        let reason = REASONS[r.get_reason().clamp(0, REASONS.len() as i32 - 1) as usize];
        let pick = |list: &[&str], want: &str| list.iter().position(|x| *x == want).map(|i| i as i32);
        let conditions: Vec<&str> = CONDITIONS.iter().map(|(c, _)| *c).collect();
        let (cond, resp) = match reason {
            "Damaged when bought" => (pick(&conditions, "Damaged or defective"), pick(&RESPONSIBILITY, "Was like this when sold")),
            "Manufacturing defect" | "Stitching or fabric problem" => (pick(&conditions, "Damaged or defective"), pick(&RESPONSIBILITY, "Maker or vendor quality")),
            _ => (None, None),
        };
        if let Some(i) = cond {
            r.set_condition(i);
        }
        if let Some(i) = resp {
            r.set_responsibility(i);
        }
        show_destination(&r);
    });
    let c = ctx.clone();
    r.on_condition_changed(move || show_destination(&c.ui().global::<Returns>()));
    let s2 = st.clone();
    ctx.on_page("returns", move |c| {
        refresh_held(c);
        refresh_credits(c);
        show_bill(c, &s2);
    });

    let c = ctx.clone();
    r.on_done_changed(move || refresh_done(&c));
    let c = ctx.clone();
    r.on_done_open(move |id| {
        // A return without a bill has no bill to open.
        if id > 0 {
            go(&c, "bills");
            c.ui().global::<crate::People>().invoke_open_bill(id);
        }
    });
    let (c, s) = (ctx.clone(), st.clone());
    r.on_find_changed(move |t| {
        let found = c.store.borrow().find_bills_for_return(&t).unwrap_or_default();
        // A scanned bill barcode matches one bill number exactly: open it straight away.
        if let Some(exact) = found.iter().find(|m| m.number.eq_ignore_ascii_case(t.trim())) {
            load(&c, &s, exact.invoice_id);
            return;
        }
        // The end of a bill number typed (0001) that only one bill has opens that bill, even
        // when an item with that code was on other bills (the user, 2026-11-26).
        let by_number: Vec<_> = found.iter().filter(|m| m.hint == "Bill number").collect();
        if by_number.len() == 1 && t.trim().chars().all(|ch| ch.is_ascii_digit() || ch == '/' || ch == '-') {
            load(&c, &s, by_number[0].invoice_id);
            return;
        }
        // No bill found for a scanned item: an exchange without a bill, if the owner allows it.
        let allowed = found.is_empty() && c.store.borrow().no_bill_policy().ok() == Some(retail_store::nobill::NoBillPolicy::ExchangeOnly);
        let item = if allowed { c.store.borrow().find_by_code(&t).ok().flatten() } else { None };
        {
            let ui = c.ui();
            let r = ui.global::<Returns>();
            r.set_nb_allowed(item.is_some());
            r.set_nb_hint(item.as_ref().map(|v| format!("{} was scanned.", v.display_name())).unwrap_or_default().into());
        }
        s.borrow_mut().no_bill = item;
        c.ui().global::<Returns>().set_matches(fmt::model(
            found
                .into_iter()
                .map(|m| row(m.invoice_id, m.number, format!("{} · {}", fmt::date_text(&m.date), m.customer), String::new(), m.hint, m.total.format_inr(), "", ""))
                .collect(),
        ));
    });

    let (c, s) = (ctx.clone(), st.clone());
    r.on_lc_submit(move || submit_claim(&c, &s));
    let (c, s) = (ctx.clone(), st.clone());
    r.on_nb_start(move || open_no_bill(&c, &s));
    let (c, s) = (ctx.clone(), st.clone());
    r.on_nb_changed(move || no_bill_preview(&c, &s));
    let (c, s) = (ctx.clone(), st.clone());
    r.on_nb_save(move || save_no_bill(&c, &s));

    let (c, s) = (ctx.clone(), st.clone());
    r.on_choose(move |id| load(&c, &s, id as i64));

    let (c, s) = (ctx.clone(), st.clone());
    r.on_set_qty(move |id, q| {
        {
            let mut st = s.borrow_mut();
            if let Some(slot) = st.qty.iter_mut().find(|(lid, _)| *lid == id as i64) {
                slot.1 = q.to_string();
            }
        }
        show_amount(&c.ui().global::<Returns>(), &s.borrow());
    });

    let (c, s) = (ctx.clone(), st.clone());
    r.on_submit(move || submit(&c, &s, None));

    let (c, s) = (ctx.clone(), st.clone());
    r.on_clear(move || {
        s.borrow_mut().info = None;
        let ui = c.ui();
        let r = ui.global::<Returns>();
        r.set_find("".into());
        r.set_matches(fmt::model(vec![]));
        r.set_has_bill(false);
        r.set_done("".into());
    });

    let c = ctx.clone();
    r.on_start_exchange(move || go(&c, "bill"));

    let c = ctx.clone();
    r.on_credit_use(move |id| {
        if let Some(bill) = c.bill_state.borrow().clone() {
            crate::bill::add_credit(&c, &bill, id as i64);
        }
        go(&c, "bill");
    });
    let c = ctx.clone();
    r.on_credit_undo(move |id| {
        let r = c.store.borrow_mut().undo_exchange(&c.actor(), id as i64);
        match r {
            Ok(number) => {
                if let Some(bill) = c.bill_state.borrow().clone() {
                    bill.borrow_mut().cart.credits.retain(|x| *x != id as i64);
                    crate::bill::refresh(&c, &bill);
                }
                let ui = c.ui();
                let rt = ui.global::<Returns>();
                rt.set_done(format!("Exchange {number} undone. The items are the customer's again, as on their bill; nothing is owed either way.").into());
                rt.set_done_exchange(false);
                rt.set_done_credit(0);
                refresh_credits(&c);
                refresh_held(&c);
            }
            Err(e) => c.error(&e),
        }
    });

    wire_held(ctx);
    wire_claims(ctx);
}

/// "2 pieces", or "1.5 m" for fabric.
fn pieces(q: Qty) -> String {
    if q.is_whole() { fmt::plural(q.milli() / 1000, "piece", "pieces") } else { format!("{q} m") }
}

/// One choice in Decide…: a decision the store makes directly, or a vendor claim.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Choice {
    Act(HeldAction),
    Claim,
}

/// The choices for a held item: back on sale, seconds, a vendor claim, every other held
/// state, and write off. The vendor is reached through a claim, never a plain move.
fn held_choices(h: &HeldItem) -> Vec<(String, Choice)> {
    let mut v: Vec<(String, Choice)> = vec![
        ("Back on sale".into(), Choice::Act(HeldAction::BackOnSale)),
        ("Back on sale as seconds".into(), Choice::Act(HeldAction::Seconds(Paise::ZERO))),
        ("Claim from the vendor".into(), Choice::Claim),
    ];
    for st in [HeldState::Inspection, HeldState::Cleaning, HeldState::Repair, HeldState::Damaged] {
        if st != h.state {
            let label = match st {
                HeldState::Inspection => "Keep it to check later",
                HeldState::Cleaning => "Send for cleaning or pressing",
                HeldState::Repair => "Send for repair or alteration",
                _ => "Keep aside as damaged",
            };
            v.push((label.into(), Choice::Act(HeldAction::Move(st))));
        }
    }
    v.push(("Write off (thrown or given away)".into(), Choice::Act(HeldAction::WriteOff)));
    v
}

thread_local! {
    static HELD: std::cell::RefCell<Option<HeldItem>> = const { std::cell::RefCell::new(None) };
    static SOURCES: std::cell::RefCell<Vec<retail_store::claims::ClaimSource>> = const { std::cell::RefCell::new(Vec::new()) };
    static CLAIM: std::cell::RefCell<Option<retail_store::claims::VendorClaim>> = const { std::cell::RefCell::new(None) };
}

/// Opens the dialog for a held item.
pub fn open_held(ctx: &Shared, id: i64) {
    let h = match ctx.store.borrow().held_item(id) {
        Ok(h) => h,
        Err(e) => return ctx.error(&e),
    };
    if h.state == HeldState::Vendor {
        // Waiting for the vendor: the only decision is the vendor's answer.
        let claim = ctx.store.borrow().vendor_claims(true).ok().and_then(|cs| cs.into_iter().find(|c| c.held_id == h.id));
        if let Some(c) = claim {
            return open_claim(ctx, c.id);
        }
    }
    let sources = ctx.store.borrow().claim_sources(h.variant_id).unwrap_or_default();
    ctx.ui().global::<Returns>().set_hd_sources(fmt::strings(sources.iter().map(|x| x.label.clone())));
    ctx.ui().global::<Returns>().set_hd_source(0);
    SOURCES.with(|x| *x.borrow_mut() = sources);
    let ui = ctx.ui();
    let r = ui.global::<Returns>();
    r.set_hd_title(h.name.clone().into());
    let came = [h.reason.as_str(), h.condition.as_str(), h.responsibility.as_str()].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join("; ");
    r.set_hd_sub(
        format!(
            "{} held ({}), {} at cost.{}{}",
            pieces(h.qty),
            h.state.label().to_lowercase(),
            h.value.format_inr(),
            if h.return_number.is_empty() { String::new() } else { format!(" Came back on {}{}.", h.return_number, if came.is_empty() { String::new() } else { format!(": {came}") }) },
            if h.note.is_empty() { String::new() } else { format!(" Note: {}.", h.note) }
        )
        .into(),
    );
    r.set_hd_options(fmt::strings(held_choices(&h).into_iter().map(|(l, _)| l)));
    r.set_hd_option(0);
    r.set_hd_qty(h.qty.to_string().into());
    r.set_hd_worth("".into());
    r.set_hd_note("".into());
    r.set_hd_error("".into());
    HELD.with(|x| *x.borrow_mut() = Some(h));
    held_preview(ctx);
    r.set_hd_open(true);
}

/// The chosen decision with the typed amounts, or what to correct.
fn held_action(r: &Returns, h: &HeldItem) -> Result<(Qty, Choice), String> {
    let choices = held_choices(h);
    let Some((_, choice)) = choices.get(r.get_hd_option().max(0) as usize).cloned() else { return Err("Choose what happens to it".into()) };
    let qty = Qty::parse(r.get_hd_qty().trim()).map_err(|_| format!("'{}' is not a number of pieces", r.get_hd_qty().trim()))?;
    let choice = match choice {
        Choice::Act(HeldAction::Seconds(_)) => {
            let w = r.get_hd_worth();
            let w = w.trim().replace(',', "");
            if w.is_empty() {
                return Err("Type what the pieces are still worth at cost".into());
            }
            Choice::Act(HeldAction::Seconds(Paise::parse(&w).map_err(|_| format!("'{w}' is not an amount"))?))
        }
        c => c,
    };
    Ok((qty, choice))
}

fn held_preview(ctx: &Shared) {
    let ui = ctx.ui();
    let r = ui.global::<Returns>();
    let Some(h) = HELD.with(|x| x.borrow().clone()) else { return };
    let choices = held_choices(&h);
    let chosen = choices.get(r.get_hd_option().max(0) as usize).map(|(_, a)| *a);
    r.set_hd_seconds(matches!(chosen, Some(Choice::Act(HeldAction::Seconds(_)))));
    r.set_hd_claim(chosen == Some(Choice::Claim));
    r.set_hd_note_hint(
        match chosen {
            Some(Choice::Act(HeldAction::Seconds(_))) => "What is wrong with it, e.g. a small stain on the sleeve (needed)",
            Some(Choice::Act(HeldAction::WriteOff)) => "What happened to it, e.g. thrown away, given away (needed)",
            Some(Choice::Claim) => "What is wrong with it, for the vendor (needed)",
            _ => "Optional",
        }
        .into(),
    );
    let text = match held_action(&r, &h) {
        Ok((qty, Choice::Claim)) if qty.is_positive() && qty <= h.qty => {
            let vendor = SOURCES.with(|x| x.borrow().get(r.get_hd_source().max(0) as usize).map(|s| s.vendor.clone())).unwrap_or_default();
            format!("{} wait for {vendor}'s answer as a claim. No money moves until they take it back, send a new piece, or refuse.", pieces(qty))
        }
        Ok((qty, Choice::Act(action))) if qty.is_positive() && qty <= h.qty => {
            let value = if qty == h.qty { h.value } else { Paise(retail_domain::money::div_round(h.value.0 as i128 * qty.milli() as i128, h.qty.milli() as i128)) };
            let pieces = pieces(qty);
            match action {
                HeldAction::BackOnSale => format!("{pieces} back on sale at {} at cost.", value.format_inr()),
                HeldAction::Seconds(w) if w.0 > 0 && w < value => format!("{pieces} back on sale at {} at cost; {} is written down as a stock loss. Give the discount at the counter.", w.format_inr(), (value - w).format_inr()),
                HeldAction::Seconds(_) => format!("Seconds are worth less than {} at cost and more than zero.", value.format_inr()),
                HeldAction::WriteOff => format!("{pieces} written off: {} is a stock loss.", value.format_inr()),
                HeldAction::Move(st) => format!("{pieces} to {}. They stay out of sale; no money moves.", st.label().to_lowercase()),
            }
        }
        Ok(_) => format!("Between 1 and {} pieces.", h.qty),
        Err(_) => String::new(),
    };
    r.set_hd_preview(text.into());
}

fn wire_held(ctx: &Shared) {
    let ui = ctx.ui();
    let r = ui.global::<Returns>();
    let c = ctx.clone();
    r.on_held_open(move |id| open_held(&c, id as i64));
    let c = ctx.clone();
    r.on_hd_changed(move || held_preview(&c));
    let c = ctx.clone();
    r.on_hd_save(move || {
        let ui = c.ui();
        let r = ui.global::<Returns>();
        let Some(h) = HELD.with(|x| x.borrow().clone()) else { return };
        let (qty, choice) = match held_action(&r, &h) {
            Ok(x) => x,
            Err(e) => return r.set_hd_error(e.into()),
        };
        let note = r.get_hd_note().to_string();
        let source = SOURCES.with(|x| x.borrow().get(r.get_hd_source().max(0) as usize).cloned());
        let run = move |c2: &Shared, owner: retail_store::setup::User| {
            let result = match (choice, &source) {
                (Choice::Claim, Some(src)) => c2.store.borrow_mut().open_vendor_claim(&owner, h.id, qty, src.vendor_id, src.bill_id, &note).map(|n| format!("Claim {n} made; the pieces wait for {}", src.vendor)),
                (Choice::Claim, None) => Err(retail_store::StoreError::Invalid("Add the vendor first, in Vendors and tailors".into())),
                (Choice::Act(action), _) => c2.store.borrow_mut().decide_held(&owner, h.id, qty, action, &note).map(|()| {
                    match action {
                        HeldAction::BackOnSale => "Back on sale",
                        HeldAction::Seconds(_) => "Back on sale as seconds; the difference is written down",
                        HeldAction::WriteOff => "Written off as a stock loss",
                        HeldAction::Move(_) => "Moved",
                    }
                    .to_string()
                }),
            };
            let ui = c2.ui();
            let r = ui.global::<Returns>();
            match result {
                Ok(msg) => {
                    r.set_hd_open(false);
                    c2.toast(msg, "success");
                    refresh_held(c2);
                }
                Err(e) => r.set_hd_error(e.to_string().into()),
            }
        };
        if c.is_owner() {
            run(&c, c.actor());
        } else {
            c.ask_owner_pin("Owner approval for a returned item", "", move |c2, owner, _| run(c2, owner));
        }
    });
}

/// Opens "Vendor answered…" for a claim.
pub fn open_claim(ctx: &Shared, id: i64) {
    let c = match ctx.store.borrow().vendor_claim(id) {
        Ok(c) => c,
        Err(e) => return ctx.error(&e),
    };
    let ui = ctx.ui();
    let r = ui.global::<Returns>();
    r.set_cd_title(format!("Claim {} · {}", c.number, c.vendor).into());
    let bill = if c.bill.is_empty() { "bill not known".to_string() } else { format!("bill {}", c.bill) };
    r.set_cd_sub(format!("{} of {} ({bill}), {} at cost: {}. Waiting {}.", pieces(c.qty), c.item, c.value.format_inr(), c.problem, if c.days == 0 { "since today".to_string() } else { fmt::plural(c.days, "day", "days") }).into());
    // The bill's rate after its discount, else the last rate paid.
    let source = ctx.store.borrow().claim_sources(c.variant_id).ok().and_then(|s| s.into_iter().find(|x| x.bill_id == c.bill_id && x.vendor_id == c.vendor_id));
    let (rate, gst) = source.map(|s| (s.rate, s.gst_rate_bps)).unwrap_or((Paise::ZERO, 500));
    r.set_cd_rate(if rate.is_zero() { String::new() } else { rate.to_plain().trim_end_matches(".00").to_string() }.into());
    r.set_cd_gst(format!("{}", gst as f64 / 100.0).into());
    r.set_cd_outcome(0);
    r.set_cd_settle(0);
    r.set_cd_note("".into());
    r.set_cd_error("".into());
    CLAIM.with(|x| *x.borrow_mut() = Some(c));
    claim_preview(ctx);
    r.set_cd_open(true);
}

fn claim_outcome(r: &Returns) -> Result<retail_store::claims::ClaimOutcome, String> {
    use retail_store::claims::ClaimOutcome;
    Ok(match r.get_cd_outcome() {
        0 => {
            let rate = r.get_cd_rate();
            let rate = Paise::parse(rate.trim().replace(',', "").as_str()).map_err(|_| "Type the cost price for one piece, before GST".to_string())?;
            let gst = r.get_cd_gst();
            let gst = Paise::parse(gst.trim().trim_end_matches('%').trim()).map_err(|_| format!("'{}' is not a GST rate", gst.trim()))?;
            let refund = match r.get_cd_settle() {
                1 => Some(PaymentMode::Cash),
                2 => Some(PaymentMode::Bank),
                _ => None,
            };
            ClaimOutcome::DebitNote { rate, gst_rate_bps: gst.0, refund }
        }
        1 => ClaimOutcome::Replaced,
        _ => ClaimOutcome::Refused,
    })
}

fn claim_preview(ctx: &Shared) {
    use retail_store::claims::ClaimOutcome;
    let ui = ctx.ui();
    let r = ui.global::<Returns>();
    let Some(c) = CLAIM.with(|x| x.borrow().clone()) else { return };
    let text = match claim_outcome(&r) {
        Ok(ClaimOutcome::DebitNote { rate, gst_rate_bps, refund }) => {
            let taxable = c.qty.times(rate);
            let gst = taxable.mul_bps(gst_rate_bps);
            let how = match refund {
                None => format!("you owe {} that much less", c.vendor),
                Some(PaymentMode::Cash) => "they paid it in cash".into(),
                Some(_) => "they paid it to the bank".into(),
            };
            format!("A debit note for about {} ({} and GST {}); {how}. The pieces leave the held items.", (taxable + gst).format_inr(), taxable.format_inr(), gst.format_inr())
        }
        Ok(ClaimOutcome::Replaced) => format!("{} back on sale at {} at cost; nothing is gained or lost.", pieces(c.qty), c.value.format_inr()),
        Ok(ClaimOutcome::Refused) => "The pieces go back among the held items as damaged, to sell as seconds or write off.".into(),
        Err(_) => String::new(),
    };
    r.set_cd_preview(text.into());
}

pub fn wire_claims(ctx: &Shared) {
    let ui = ctx.ui();
    let r = ui.global::<Returns>();
    let c = ctx.clone();
    r.on_claim_open(move |id| open_claim(&c, id as i64));
    let c = ctx.clone();
    r.on_cd_changed(move || claim_preview(&c));
    let c = ctx.clone();
    r.on_cd_save(move || {
        let ui = c.ui();
        let r = ui.global::<Returns>();
        let Some(claim) = CLAIM.with(|x| x.borrow().clone()) else { return };
        let outcome = match claim_outcome(&r) {
            Ok(o) => o,
            Err(e) => return r.set_cd_error(e.into()),
        };
        let note = r.get_cd_note().to_string();
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return r.set_cd_error("Only the owner can settle a claim".into()) };
        let result = c.store.borrow_mut().resolve_vendor_claim(&owner, claim.id, outcome, &note);
        match result {
            Ok(msg) => {
                r.set_cd_open(false);
                c.toast(msg, "success");
                refresh_held(&c);
            }
            Err(e) => r.set_cd_error(e.to_string().into()),
        }
    });
}

/// A size and colour's name now, as the shop's lists spell it.
fn c_store_name(ctx: &Shared, variant_id: i64) -> Option<String> {
    ctx.store.borrow().variant(variant_id).ok().map(|v| v.display_name())
}
