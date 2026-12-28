//! An owner has one paired phone. Only the PIN-confirmed peer may come back.
//! Each listener has its own key and lifetime, including while it is starting.
pub(crate) mod books;
pub(crate) mod stitching;
pub(crate) mod today;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use retail_link::{CounterKeys, Event, LiveBill, LiveLine, Net, Shop, push};
use retail_store::sales::SaleMargin;
use slint::{ComponentHandle, Model};
use tokio::sync::{oneshot, watch};

use crate::{App, Bill, PhoneRow, Phones, Shared, ctx};

// Pin the compatible APK. GitHub's latest release is the desktop updater feed.
const OWNER_APK: &str = "https://github.com/ChiragBangera/local-retail/releases/download/android/local-retail-owner.apk";

pub struct Session {
    id: u64,
    _stop: oneshot::Sender<()>,
    shop: Option<Arc<Shop>>,
    expires: Instant,
    owner: Option<i64>,
    pending_key: Option<[u8; 32]>,
    keys: Option<CounterKeys>,
    online: bool,
    latest: LiveBill,
    alerts: watch::Sender<push::Destination>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(shop) = &self.shop {
            shop.stop_sharing();
        }
    }
}

fn signed_out() -> LiveBill {
    LiveBill {
        state: retail_link::SIGNED_OUT.into(),
        ..Default::default()
    }
}

fn pending(c: &Shared) -> Option<u64> {
    c.counter.borrow().iter().find(|s| s.owner.is_none()).map(|s| s.id)
}

fn clear_invite(c: &Shared, message: &str) {
    let ui = c.ui();
    let p = ui.global::<Phones>();
    let app = ui.global::<App>();
    if p.get_mode() == "check" && app.get_pin_open() && app.get_pin_title() == format!("Pair phone · {}", p.get_number()).as_str() {
        app.invoke_pin_cancelled();
    }
    p.set_mode("".into());
    p.set_number("".into());
    p.set_device("".into());
    p.set_qr(Default::default());
    p.set_invite("".into());
    p.set_message(message.into());
}

fn cancel(c: &Shared, message: &str) {
    c.counter.borrow_mut().retain(|s| s.owner.is_some());
    clear_invite(c, message);
}

/// Drop revoked listeners immediately, including when a second owner is switched off.
pub fn refresh(c: &Shared) {
    let ui = c.ui();
    let p = ui.global::<Phones>();
    let rows = c.store.borrow().paired_phones().unwrap_or_default();
    let available = c
        .store
        .borrow()
        .people()
        .unwrap_or_default()
        .iter()
        .any(|u| u.active && u.user.is_owner() && !u.must_change_pin && !rows.iter().any(|r| r.owner_id == u.user.id));
    p.set_can_add(available);
    let mut sessions = c.counter.borrow_mut();
    sessions.retain(|s| s.owner.is_none_or(|id| rows.iter().any(|r| r.owner_id == id)));
    p.set_reviewers(sessions.iter().filter(|s| s.online && s.shop.as_ref().is_some_and(|shop| shop.supports_reviews())).count() as i32);
    // A paired owner can open the app after the cashier asks. Store the latest
    // request only in this session until that phone reconnects or the ask expires.
    p.set_can_queue(sessions.iter().any(|s| s.owner.is_some() && !s.online && s.shop.is_some()));
    p.set_online(sessions.iter().filter(|s| s.online).count() as i32);
    let devices = rows
        .into_iter()
        .map(|r| {
            let status = match sessions.iter().find(|s| s.owner == Some(r.owner_id)) {
                Some(s) if s.online => "Connected",
                Some(s) if s.shop.is_none() => "Connecting…",
                Some(_) => "Offline",
                None => "Remove and link again",
            };
            PhoneRow {
                owner_id: r.owner_id as i32,
                owner: r.owner.into(),
                device: r.device.into(),
                status: status.into(),
            }
        })
        .collect();
    p.set_devices(crate::fmt::model(devices));
}

fn enable_owner(c: &Shared, session: &Session) {
    let (Some(owner), Some(shop)) = (session.owner, &session.shop) else { return };
    let store = c.store.borrow();
    let Some(path) = store.path().map(|p| p.to_owned()) else { return };
    let Some(phone) = store.paired_phones().unwrap_or_default().into_iter().find(|r| r.owner_id == owner) else { return };
    let id = session.id;
    if let Some(keys) = &session.keys
        && let Ok(Some(saved)) = store.phone_alerts(&phone)
        && let Some(sub) = push::unseal(&saved, &keys.secret)
    {
        session.alerts.send_modify(|dest| {
            dest.subscription = Some(sub);
            dest.update(session.latest.review.as_ref());
        });
    }
    let grant = phone.clone();
    shop.on_subscription(move |subscription, reply| {
        let grant = grant.clone();
        ctx::later(move |c| {
            if reply.is_closed() { return; }
            let sessions = c.counter.borrow();
            let Some(s) = sessions.iter().find(|s| s.id == id && s.online && s.owner == Some(grant.owner_id)) else { return };
            let Some(keys) = &s.keys else { return };
            if s.alerts.borrow().subscription == subscription {
                let _ = reply.send(true);
                return;
            }
            let sealed = match &subscription {
                Some(sub) => {
                    let Some(value) = push::seal(sub, &keys.secret) else { return };
                    Some(value)
                }
                None => None,
            };
            if c.store.borrow_mut().set_phone_alerts(&grant, sealed.as_deref()).is_ok() {
                s.alerts.send_modify(|dest| {
                    dest.subscription = subscription;
                    dest.update(s.latest.review.as_ref());
                });
                let _ = reply.send(true);
            }
        });
    });
    let grant = phone.clone();
    shop.on_reminded(move |key, reply| {
        let phone = grant.clone();
        ctx::later(move |c| {
            if reply.is_closed() { return; }
            let valid = c.counter.borrow().iter().any(|s| s.id == id && s.online && s.owner == Some(phone.owner_id));
            let _ = reply.send(valid && reminded(c, &phone, &key));
        });
    });
    let grant = phone.clone();
    shop.on_stitch(move |change, reply| {
        let phone = grant.clone();
        ctx::later(move |c| {
            if reply.is_closed() { return; }
            let valid = c.counter.borrow().iter().any(|s| s.id == id && s.online && s.owner == Some(phone.owner_id));
            let _ = reply.send(if valid { stitching::save(c, &phone, change) } else { Default::default() });
        });
    });
    let paired = phone.clone();
    shop.on_review(move |version, action, reply| {
        let phone = paired.clone();
        ctx::later(move |c| {
            if reply.is_closed() { return; }
            let valid = c.counter.borrow().iter().any(|s| s.id == id && s.online && s.owner == Some(phone.owner_id));
            let message = if valid { crate::bill::review::answer(c, &phone, version, action) } else { "Request closed".into() };
            let _ = reply.send(message);
        });
    });
    let (grant, data) = (phone.clone(), path.clone());
    shop.on_look(move |q| grant.read_snapshot(&data, |s| books::answer(s, q)).ok());
    shop.on_today(move |key| phone.read_snapshot(&path, |s| today::read_phone(s, &phone, key.as_deref())).ok());
}

/// The owner sent this customer a dues reminder from the phone. An open Dues page says so, and
/// keeps a message or note being typed; the store keeps one message a day whoever says Sent.
pub(crate) fn reminded(c: &Shared, phone: &retail_store::phones::PairedPhone, key: &str) -> bool {
    let saved = c.store.borrow_mut().phone_reminded(phone, books::id_of(key)).is_ok();
    if saved {
        crate::home::refresh_badges(c);
        crate::dues::refresh_if_open(c);
    }
    saved
}

fn start(c: &Shared, demo: bool, saved: Option<(i64, CounterKeys)>, latest: LiveBill) {
    let net = if c.ui().global::<Phones>().get_remote() { Net::Internet } else { Net::LocalOnly };
    let relay = c.ui().global::<Phones>().get_relay().to_string();
    let owner = saved.as_ref().map(|(owner, _)| *owner);
    if owner.is_none() {
        if !c.is_owner() || pending(c).is_some() || c.ui().global::<Phones>().get_editing_relay() {
            return;
        }
        clear_invite(c, "");
        c.ui().global::<Phones>().set_mode("starting".into());
    }
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let (tx, rx) = oneshot::channel();
    let (alerts, changes) = watch::channel(push::Destination::default());
    let expires = Instant::now() + retail_link::INVITE_LIFE;
    let name = c.store.borrow().company().map(|r| r.name).unwrap_or_else(|_| "Local Retail".into());
    c.counter.borrow_mut().push(Session {
        id,
        _stop: tx,
        shop: None,
        expires,
        owner,
        pending_key: None,
        online: false,
        keys: saved.as_ref().map(|(_, keys)| keys.clone()),
        latest,
        alerts,
    });
    let thread = std::thread::Builder::new().name("counter-phone".into()).spawn(move || {
        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|_| ())
            .and_then(|rt| rt.block_on(listen(id, name, demo, net, relay, saved.map(|(_, keys)| keys), expires, rx, changes)));
        if result.is_err() {
            ctx::later(move |c| failed(c, id));
        }
    });
    if thread.is_err() {
        failed(c, id);
    }
}

fn failed(c: &Shared, id: u64) {
    if pending(c) == Some(id) {
        cancel(c, "Could not start. Try again.");
    }
    c.counter.borrow_mut().retain(|s| s.id != id);
    refresh(c);
}

fn event(c: &Shared, id: u64, event: Event) {
    let mut sessions = c.counter.borrow_mut();
    let Some(session) = sessions.iter_mut().find(|s| s.id == id) else {
        return;
    };
    match event {
        Event::Check { number, phone, key } if session.owner.is_none() => {
            session.pending_key = Some(key);
            let ui = c.ui();
            let p = ui.global::<Phones>();
            let name: String = phone
                .chars()
                .filter(|ch| ch.is_alphanumeric() || " .-_()".contains(*ch))
                .take(36)
                .collect();
            p.set_device(if name.trim().is_empty() {
                "Android".into()
            } else {
                name.trim().into()
            });
            p.set_qr(Default::default());
            p.set_invite("".into());
            p.set_number(number.into());
            p.set_mode("check".into());
        }
        Event::Gone { .. } if session.owner.is_none() => {
            drop(sessions);
            cancel(c, "Phone disconnected");
        }
        Event::Connected { .. } | Event::Gone { .. } if session.owner.is_some() => {
            session.online = matches!(event, Event::Connected { .. });
            if session.online {
                c.ui().global::<Phones>().set_message("".into());
            }
            drop(sessions);
            refresh(c);
            if let Some(s) = c.counter.borrow().iter().find(|s| s.id == id && s.online)
                && let Some(shop) = &s.shop
            {
                shop.publish(s.latest.clone());
            }
        }
        _ => {}
    }
}

async fn listen(
    id: u64,
    name: String,
    demo: bool,
    net: Net,
    relay: String,
    keys: Option<CounterKeys>,
    expires: Instant,
    stop_rx: oneshot::Receiver<()>,
    changes: watch::Receiver<push::Destination>,
) -> Result<(), ()> {
    let new = keys.is_none();
    let custom = (!relay.is_empty()).then_some(relay.as_str());
    let (shop, mut events) = Shop::start_counter_with_relay(&name, demo, keys, net, custom).await.map_err(|_| ())?;
    let invite = if new { Some(shop.invite().await) } else { None };
    let listener = shop.clone();
    ctx::later(move |c| {
        let mut sessions = c.counter.borrow_mut();
        let Some(session) = sessions.iter_mut().find(|s| s.id == id) else {
            return;
        };
        session.shop = Some(listener);
        enable_owner(c, session);
        drop(sessions);
        refresh(c);
        if let Some(invite) = invite {
            let ui = c.ui();
            let p = ui.global::<Phones>();
            p.set_wifi_only(invite.addr.relay_urls().next().is_none());
            let text = invite.to_text();
            p.set_qr(crate::cloud::qr_image(&text));
            p.set_invite(text.into());
            p.set_mode("scan".into());
        }
    });
    let receive = async {
        while let Some(e) = events.recv().await {
            if !matches!(e, Event::Pinged { .. } | Event::Refused { .. }) {
                ctx::later(move |c| event(c, id, e));
            }
        }
        ctx::later(move |c| failed(c, id));
    };
    let expire = async {
        tokio::time::sleep_until(expires.into()).await;
        ctx::later(move |c| {
            if pending(c) == Some(id) {
                cancel(c, "Code expired");
            }
        });
        std::future::pending::<()>().await;
    };
    tokio::select! {
        _ = stop_rx => (),
        _ = receive => (),
        _ = expire, if new => (),
        _ = push::deliver(changes), if net == Net::Internet => (),
    }
    shop.close().await;
    Ok(())
}

fn restart_connections(ctx: &Shared, demo: bool) {
    let ui = ctx.ui();
    let p = ui.global::<Phones>();
    // Replace all endpoints, even those still starting. New session IDs
    // invalidate late decisions. Retain the exact preview and its expiry.
    let mut old = std::mem::take(&mut *ctx.counter.borrow_mut());
    let restart: Vec<_> = old.iter_mut().filter_map(|s| {
        Some((s.owner?, s.keys.take()?, std::mem::take(&mut s.latest)))
    }).collect();
    drop(old);
    for (id, keys, latest) in restart {
        start(&ctx, demo, Some((id, keys)), latest);
    }
    refresh(&ctx);
    p.set_message(if ctx.counter.borrow().is_empty() { "" } else { "Reconnect on the phone" }.into());
}

fn cancel_relay(c: &Shared) {
    let ui = c.ui();
    let p = ui.global::<Phones>();
    p.set_relay_check(0);
    p.set_editing_relay(false);
    p.set_relay_draft("".into());
    p.set_relay_error("".into());
}

fn apply_relay(c: &Shared, demo: bool, address: Option<&str>) {
    let owner = c.actor();
    let result = c.store.borrow_mut().set_phone_relay(&owner, address);
    if let Err(e) = result {
        c.error(&e);
        return;
    }
    c.ui().global::<Phones>().set_relay(address.unwrap_or_default().into());
    cancel_relay(c);
    restart_connections(c, demo);
}

fn change_relay(c: &Shared, demo: bool, input: &str) {
    let ui = c.ui();
    let p = ui.global::<Phones>();
    if !c.is_owner() || !p.get_remote() || !p.get_editing_relay() || p.get_relay_check() != 0 || pending(c).is_some() {
        return;
    }
    if input.is_empty() {
        if !p.get_relay().is_empty() {
            apply_relay(c, demo, None);
        }
        return;
    }
    let address = match retail_store::phones::relay_address(input) {
        Ok(address) => address,
        Err(_) => {
            p.set_relay_error("Enter an HTTPS host, like relay.example.org".into());
            return;
        }
    };
    static NEXT_CHECK: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1);
    let ticket = NEXT_CHECK.fetch_add(1, Ordering::Relaxed);
    let owner = c.actor().id;
    p.set_relay_error("".into());
    p.set_relay_check(ticket);
    let task = std::thread::Builder::new().name("relay-check".into()).spawn(move || {
        let ok = tokio::runtime::Builder::new_current_thread().enable_all().build()
            .is_ok_and(|rt| rt.block_on(retail_link::check_relay(&address)).is_ok());
        ctx::later(move |c| {
            let ui = c.ui();
            let p = ui.global::<Phones>();
            if p.get_relay_check() != ticket { return; }
            p.set_relay_check(0);
            if !c.is_owner() || c.actor().id != owner || !p.get_remote() || !p.get_editing_relay()
                || pending(c).is_some() || ui.global::<App>().get_page() != "settings"
                || ui.global::<crate::Admin>().get_settings_section() != 9
            {
                cancel_relay(c);
                return;
            }
            if !ok {
                p.set_relay_error("Couldn’t reach this relay. Check the address.".into());
                return;
            }
            if p.get_relay().as_str() == address {
                cancel_relay(c);
                p.set_message("Relay connected".into());
            } else {
                apply_relay(c, demo, Some(&address));
            }
        });
    });
    if task.is_err() {
        p.set_relay_check(0);
        p.set_relay_error("Couldn’t start the check. Try again.".into());
    }
}

pub fn wire(c: &Shared, demo: bool) {
    let ui = c.ui();
    let p = ui.global::<Phones>();
    p.on_download_qr(|| crate::cloud::qr_image(OWNER_APK));
    let ctx = c.clone();
    p.on_download_app(move || {
        if ctx.is_owner() && crate::paths::open_external(OWNER_APK).is_err() {
            ctx.toast("Couldn’t open browser. Scan the download code.", "warning");
        }
    });
    p.set_remote(c.store.borrow().remote_connection().unwrap_or(false));
    match c.store.borrow().phone_relay() {
        Ok(relay) => p.set_relay(relay.unwrap_or_default().into()),
        Err(_) => {
            p.set_remote(false);
            p.set_message("Check the saved relay".into());
        }
    }
    let ctx = c.clone();
    p.on_cancel_relay(move || cancel_relay(&ctx));
    let ctx = c.clone();
    p.on_save_relay(move |input| change_relay(&ctx, demo, input.as_str()));
    let saved = c.store.borrow().paired_phones().unwrap_or_default();
    for row in saved {
        let keys = c.store.borrow().phone_keys(&row);
        if let Some(keys) = keys {
            let secret = keys[..32].try_into().unwrap();
            let phone = keys[32..].try_into().unwrap();
            start(
                c,
                demo,
                Some((
                    row.owner_id,
                    CounterKeys {
                        secret,
                        phone,
                        port: row.port,
                    },
                )),
                signed_out(),
            );
        }
    }
    refresh(c);
    let ctx = c.clone();
    p.on_start(move || start(&ctx, demo, None, signed_out()));
    let ctx = c.clone();
    p.on_set_remote_access(move |enabled| {
        let ui = ctx.ui();
        let p = ui.global::<Phones>();
        if !ctx.is_owner() || pending(&ctx).is_some() || enabled == p.get_remote() {
            return;
        }
        let owner = ctx.actor();
        let result = ctx.store.borrow_mut().set_remote_connection(&owner, enabled);
        if let Err(e) = result {
            ctx.error(&e);
            return;
        }
        p.set_remote(enabled);
        cancel_relay(&ctx);
        restart_connections(&ctx, demo);
    });
    let ctx = c.clone();
    p.on_stop(move || {
        if ctx.is_owner() {
            cancel(&ctx, "");
        }
    });
    let ctx = c.clone();
    p.on_remove(move |owner_id| {
        if !ctx.is_owner() || pending(&ctx).is_some() {
            return;
        }
        let Some(row) = ctx.ui().global::<Phones>().get_devices().iter().find(|r| r.owner_id == owner_id) else {
            return;
        };
        ctx.ask_owner_pin(&format!("Remove {} · {}", row.device, row.owner), "", move |c, user, _| {
            if !c.is_owner() {
                return;
            }
            let result = c.store.borrow_mut().remove_phone(&user, owner_id.into());
            if let Err(e) = result {
                c.error(&e);
                return;
            }
            refresh(c);
            c.toast("Phone removed", "success");
        });
    });
    let ctx = c.clone();
    p.on_confirm(move || {
        let ui = ctx.ui();
        let p = ui.global::<Phones>();
        if !ctx.is_owner() || p.get_mode() != "check" {
            return;
        }
        let Some(id) = pending(&ctx) else { return };
        ctx.ask_owner_pin(&format!("Pair phone · {}", p.get_number()), "", move |c, user, _| {
            if !c.is_owner() {
                return;
            }
            let mut sessions = c.counter.borrow_mut();
            let Some(s) = sessions.iter_mut().find(|s| s.id == id && s.owner.is_none()) else {
                return;
            };
            if Instant::now() >= s.expires {
                return;
            }
            let (Some(shop), Some(key)) = (&s.shop, s.pending_key) else {
                return;
            };
            let Some(keys) = shop.keys(key) else { return };
            let mut record = [0; 64];
            record[..32].copy_from_slice(&keys.secret);
            record[32..].copy_from_slice(&keys.phone);
            let device = c.ui().global::<Phones>().get_device();
            let result = c.store.borrow_mut().pair_phone(&user, &device, keys.port, &record, !demo);
            if let Err(e) = result {
                c.error(&e);
                return;
            }
            shop.remember(key);
            s.keys = Some(keys);
            s.owner = Some(user.id);
            s.online = true;
            enable_owner(c, s);
            drop(sessions);
            clear_invite(c, "");
            refresh(c);
            ctx::go(c, "bill");
        });
    });
    c.on_page("*", |c| {
        let page = c.ui().global::<App>().get_page();
        if page == "settings" && c.is_owner() {
            refresh(c);
        }
        if page != "settings" || !c.is_owner() {
            cancel_relay(c);
        }
        if page != "settings" && pending(c).is_some() {
            cancel(c, "");
        }
        if page == "signin" {
            send(c, signed_out());
        }
    });
}

pub(crate) fn send(c: &Shared, bill: LiveBill) {
    let mut sessions = c.counter.borrow_mut();
    for s in sessions.iter_mut().filter(|s| s.owner.is_some()) {
        // Reconnecting reads the last till preview, without touching payment fields or focus.
        s.alerts.send_if_modified(|dest| dest.update(bill.review.as_ref()));
        s.latest = bill.clone();
        if s.online
            && let Some(shop) = &s.shop
        {
            shop.publish(bill.clone());
        }
    }
}

pub fn paired(c: &Shared) -> bool {
    c.counter.borrow().iter().any(|s| s.owner.is_some())
}

pub(crate) fn percent(value: Option<i64>) -> String {
    value.map(|n| format!("{}%", crate::admin::signed_pct(n))).unwrap_or_default()
}

pub fn publish(c: &Shared, b: &Bill, preview: Option<&retail_domain::sale::SaleResult>, margins: &[Option<SaleMargin>]) {
    let Some(user) = c.user() else { return };
    send(c, snapshot(user.name, b, preview, margins));
}

pub fn snapshot(cashier: String, b: &Bill, preview: Option<&retail_domain::sale::SaleResult>, margins: &[Option<SaleMargin>]) -> LiveBill {
    let mut bill = LiveBill {
        held: b.get_held_count(),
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
        let aligned = margins.len() == sale.lines.len();
        if aligned {
            bill.margin = percent(SaleMargin::combined_bps(margins));
        }
        bill.items = b.get_item_count().to_string();
        bill.total = b.get_total().to_string();
        bill.lines = b
            .get_rows()
            .iter()
            .zip(&sale.lines)
            .enumerate()
            .map(|(i, (row, line))| {
                let guidance = if aligned { margins[i] } else { None };
                let off = line.total_discount();
                LiveLine {
                    selling: guidance.map(|m| m.selling.format_inr()).unwrap_or_default(),
                    floor: guidance.map(|m| m.floor.format_inr()).unwrap_or_default(),
                    margin: percent(guidance.and_then(|m| m.margin_bps())),
                    below: guidance.is_some_and(|m| m.below),
                    service: row.service,
                    name: row.name.to_string(),
                    detail: row.detail.to_string(),
                    qty: row.qty.to_string(),
                    price: row.price.to_string(),
                    amount: row.amount.to_string(),
                    // The owner view renders price warnings separately, even with a stock warning.
                    note: if guidance.is_some_and(|m| m.below) && row.note.starts_with("Below safe price ")
                    {
                        String::new()
                    } else {
                        row.note.to_string()
                    },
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
