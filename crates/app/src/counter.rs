//! One read-only counter session. No listener until an owner requests one, and no
//! bill leaves the counter until that session's check number and PIN are confirmed.
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use retail_link::{Event, LiveBill, LiveLine, Shop};
use slint::{ComponentHandle, Model};
use tokio::sync::oneshot;

use crate::{App, Bill, Phones, Shared, ctx};

pub struct Session {
    id: u64,
    // Dropping the sender closes the listener, including while it is starting.
    _stop: oneshot::Sender<()>,
    shop: Option<Arc<Shop>>,
    expires: Instant,
    owner: Option<i64>,
}

fn current(c: &Shared, id: u64) -> bool {
    c.counter.borrow().as_ref().is_some_and(|s| s.id == id)
}

fn stop(c: &Shared, message: &str) {
    c.counter.borrow_mut().take();
    let ui = c.ui();
    let p = ui.global::<Phones>();
    // Do not leave a PIN prompt for a disconnected or expired phone on screen.
    let app = ui.global::<App>();
    if p.get_mode() == "check"
        && app.get_pin_open()
        && app.get_pin_title() == format!("Share live bills · {}", p.get_number()).as_str()
    {
        app.invoke_pin_cancelled();
    }
    p.set_mode("".into());
    p.set_number("".into());
    p.set_qr(Default::default());
    p.set_invite("".into());
    p.set_message(message.into());
}

fn start(c: &Shared, demo: bool) {
    if !c.is_owner() || c.counter.borrow().is_some() {
        return;
    }
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    let expires = Instant::now() + retail_link::INVITE_LIFE;
    *c.counter.borrow_mut() = Some(Session {
        id,
        _stop: tx,
        shop: None,
        expires,
        owner: None,
    });
    let ui = c.ui();
    let p = ui.global::<Phones>();
    p.set_message("".into());
    p.set_mode("starting".into());
    let thread = std::thread::Builder::new().name("counter-phone".into()).spawn(move || {
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| ())
            .and_then(|rt| rt.block_on(listen(id, demo, expires, rx)));
        if result.is_err() {
            ctx::later(move |c| {
                if current(c, id) {
                    stop(c, "Could not start. Try again.");
                }
            });
        }
    });
    if thread.is_err() {
        stop(c, "Could not start. Try again.");
    }
}

async fn listen(id: u64, demo: bool, expires: Instant, stop_rx: oneshot::Receiver<()>) -> Result<(), ()> {
    let (shop, mut events) = Shop::start_counter(demo).await.map_err(|_| ())?;
    let invite = shop.invite().await.to_text();
    let listener = shop.clone();
    ctx::later(move |c| {
        if !current(c, id) {
            return;
        }
        let ui = c.ui();
        let p = ui.global::<Phones>();
        if let Some(session) = c.counter.borrow_mut().as_mut() {
            session.shop = Some(listener);
        }
        p.set_qr(crate::cloud::qr_image(&invite));
        p.set_invite(invite.into());
        p.set_mode("scan".into());
    });
    let receive = async {
        while let Some(event) = events.recv().await {
            match event {
                Event::Check { number } => ctx::later(move |c| {
                    if !current(c, id) {
                        return;
                    }
                    let ui = c.ui();
                    let p = ui.global::<Phones>();
                    p.set_qr(Default::default());
                    p.set_invite("".into());
                    p.set_number(number.into());
                    p.set_mode("check".into());
                }),
                Event::Gone { .. } => break,
                _ => {}
            }
        }
        ctx::later(move |c| {
            if current(c, id) {
                stop(c, "Phone disconnected");
            }
        });
    };
    let expire = async {
        tokio::time::sleep_until(expires.into()).await;
        ctx::later(move |c| {
            if current(c, id) && c.counter.borrow().as_ref().is_some_and(|s| s.owner.is_none()) {
                stop(c, "Code expired");
            }
        });
        std::future::pending::<()>().await;
    };
    tokio::select! { _ = stop_rx => (), _ = receive => (), _ = expire => () }
    shop.close().await;
    Ok(())
}

pub fn wire(c: &Shared, demo: bool) {
    let ui = c.ui();
    let p = ui.global::<Phones>();
    let ctx = c.clone();
    p.on_start(move || start(&ctx, demo));
    let ctx = c.clone();
    p.on_stop(move || {
        if ctx.is_owner() {
            stop(&ctx, "");
        }
    });
    let ctx = c.clone();
    p.on_confirm(move || {
        let ui = ctx.ui();
        let p = ui.global::<Phones>();
        if !ctx.is_owner() || p.get_mode() != "check" {
            return;
        }
        let Some(id) = ctx.counter.borrow().as_ref().map(|s| s.id) else {
            return;
        };
        ctx.ask_owner_pin(&format!("Share live bills · {}", p.get_number()), "", move |c, user, _| {
            if !current(c, id) || !c.is_owner() {
                return;
            }
            let mut slot = c.counter.borrow_mut();
            let Some(s) = slot.as_mut() else { return };
            if Instant::now() >= s.expires || s.owner.is_some() {
                return;
            }
            s.owner = Some(user.id);
            drop(slot);
            let ui = c.ui();
            ui.global::<Phones>().set_mode("live".into());
            ui.global::<Phones>().set_number("".into());
            ctx::go(c, "bill");
        });
    });
    c.on_page("*", |c| {
        let ui = c.ui();
        let page = ui.global::<App>().get_page();
        if page == "settings" {
            return;
        }
        let pending = c.counter.borrow().as_ref().is_some_and(|s| s.owner.is_none());
        if pending {
            stop(c, "");
        } else if page == "signin" {
            if let Some(shop) = authorized(c) {
                shop.publish(LiveBill {
                    state: "Locked".into(),
                    ..Default::default()
                });
            }
        }
    });
}

fn authorized(c: &Shared) -> Option<Arc<Shop>> {
    let (owner, shop) = {
        let slot = c.counter.borrow();
        let s = slot.as_ref()?;
        (s.owner?, s.shop.clone()?)
    };
    // A disabled owner loses access even if a different cashier is signed in.
    let active = c
        .store
        .borrow()
        .users()
        .is_ok_and(|users| users.iter().any(|u| u.id == owner && u.is_owner()));
    if !active {
        stop(c, "Owner unavailable");
        return None;
    }
    Some(shop)
}

/// Reuse the till's calculated preview, including discounts allocated across lines.
/// Never send a previous total if this preview failed.
pub fn publish(c: &Shared, b: &Bill, preview: Option<&retail_domain::sale::SaleResult>) {
    let Some(shop) = authorized(c) else { return };
    let Some(user) = c.user() else { return };
    shop.publish(snapshot(user.name, b, preview));
}

pub fn snapshot(cashier: String, b: &Bill, preview: Option<&retail_domain::sale::SaleResult>) -> LiveBill {
    let mut bill = LiveBill {
        cashier,
        ..Default::default()
    };
    if b.get_finished() {
        bill.state = "Saved".into();
        bill.total = b.get_done_total().to_string();
        bill.summary.push(("".into(), b.get_done_number().to_string()));
    } else if b.get_rows().row_count() == 0 {
        bill.state = "Ready".into();
    } else if let Some(sale) = preview.filter(|p| p.lines.len() == b.get_rows().row_count()) {
        bill.state = if b.get_editing().is_empty() { "Live" } else { "Editing" }.into();
        if b.get_has_customer() || b.get_walk_in() {
            bill.customer = b.get_customer_label().to_string();
        }
        bill.items = b.get_item_count().to_string();
        bill.total = b.get_total().to_string();
        bill.lines = b
            .get_rows()
            .iter()
            .zip(&sale.lines)
            .map(|(row, line)| {
                let off = line.total_discount();
                LiveLine {
                    name: row.name.to_string(),
                    detail: row.detail.to_string(),
                    qty: row.qty.to_string(),
                    price: row.price.to_string(),
                    amount: row.amount.to_string(),
                    note: row.note.to_string(),
                    discount: if off.is_zero() { String::new() } else { off.format_inr() },
                }
            })
            .collect();
        let mut add = |label: &str, value: slint::SharedString| {
            if !value.is_empty() {
                bill.summary.push((label.into(), value.to_string()));
            }
        };
        add("Before discount", b.get_gross());
        if !sale.totals.discount.is_zero() {
            add("Discount", b.get_discount());
        }
        if b.get_charges_gst() {
            add("Before GST", b.get_taxable());
            if b.get_inter_state() {
                add("IGST", b.get_igst());
            } else {
                add("CGST", b.get_cgst());
                add("SGST", b.get_sgst());
            }
        }
        if !sale.totals.round_off.is_zero() {
            add("Round off", b.get_round_off());
        }
        add("Exchange credit", b.get_credit_applied());
        add("Paid before", b.get_paid_before());
    } else {
        bill.state = "Check bill".into();
    }
    bill
}
