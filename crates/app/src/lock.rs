//! Locking (Users and Access PRD §8, built 2026-11-22): after a set time without use the app
//! locks itself (the owner's session after 5 minutes, counter staff after 30, both owner-set in
//! Settings → People who use the app); the lock button locks at once. Either way a bill being
//! made is held under the person's name, never lost, and given back to them, with the page they
//! were on, when they sign in again.
//!
//! "Use" is any key, click, wheel, touch, or pointer movement in the window, seen through
//! Slint's winit window events (which pass every event on to the screens untouched).

use std::rc::Rc;
use std::time::{Duration, Instant};

use retail_store::people::LockTimes;
use slint::ComponentHandle;
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};

use crate::ctx::go;
use crate::{Admin, App, Shared, SignIn, fmt};

/// Pages whose form starts again when opened: given back as they were, without opening afresh.
const KEEP_AS_IS: [&str; 1] = ["tailoring-new"];

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let w = Rc::downgrade(ctx);
    ui.window().on_winit_window_event(move |_, e| {
        let used = matches!(
            e,
            WindowEvent::KeyboardInput { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::CursorMoved { .. }
                | WindowEvent::Touch(_)
                | WindowEvent::Ime(_)
        );
        if used && let Some(c) = w.upgrade() {
            c.note_use();
        }
        // Moved to a screen with another scale: the shop's Screen size is put back on it once
        // the window has taken the new scale.
        if matches!(e, WindowEvent::ScaleFactorChanged { .. }) && let Some(c) = w.upgrade() {
            let w2 = Rc::downgrade(&c);
            slint::Timer::single_shot(Duration::from_millis(50), move || {
                if let Some(c) = w2.upgrade() {
                    crate::admin::apply_zoom(&c);
                }
            });
        }
        EventResult::Propagate
    });
    // The self-test and snapshots run with nobody at the window; they check the lock directly.
    if !crate::paths::dry_run() {
        let w = Rc::downgrade(ctx);
        ctx.lock_timer.start(slint::TimerMode::Repeated, Duration::from_secs(5), move || {
            if let Some(c) = w.upgrade() {
                let idle = c.idle();
                check(&c, idle);
            }
        });
    }

    let admin = ui.global::<Admin>();
    admin.set_lock_choices(fmt::strings(LockTimes::CHOICES.iter().map(|m| minutes(*m))));
    let c = ctx.clone();
    admin.on_save_lock_times(move || save_times(&c));
    ctx.on_page("settings", refresh_settings);
}

fn minutes(m: u32) -> String {
    fmt::plural(m as i64, "minute", "minutes")
}

fn index_of(m: u32) -> i32 {
    LockTimes::CHOICES.iter().position(|c| *c == m).unwrap_or(0) as i32
}

pub fn refresh_settings(ctx: &Shared) {
    let t = ctx.store.borrow().lock_times().unwrap_or_default();
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    a.set_lock_owner(index_of(t.owner));
    a.set_lock_counter(index_of(t.counter));
}

fn save_times(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let pick = |i: i32| LockTimes::CHOICES[(i.max(0) as usize).min(LockTimes::CHOICES.len() - 1)];
    let times = LockTimes { owner: pick(a.get_lock_owner()), counter: pick(a.get_lock_counter()) };
    let r = ctx.store.borrow_mut().set_lock_times(&ctx.actor(), times);
    match r {
        Ok(()) => ctx.toast(format!("The app locks by itself after {} for you and {} for counter staff", minutes(times.owner), minutes(times.counter)), "success"),
        Err(e) => {
            ctx.error(&e);
            refresh_settings(ctx);
        }
    }
}

/// Locks when the signed-in person has not used the app for their time. Returns whether it
/// locked.
pub fn check(ctx: &Shared, idle: Duration) -> bool {
    let Some(u) = ctx.user() else { return false };
    let page = ctx.ui().global::<App>().get_page();
    if matches!(page.as_str(), "signin" | "onboarding" | "loading") {
        return false;
    }
    let m = ctx.store.borrow().lock_times().unwrap_or_default().for_user(&u);
    if idle < Duration::from_secs(m as u64 * 60) {
        return false;
    }
    lock(ctx, Some(m));
    true
}

/// Locks the app: the bill being made is held under the person's name, open windows close, and
/// the sign-in screen asks for a PIN. `idle_minutes` is set when it locked by itself.
pub fn lock(ctx: &Shared, idle_minutes: Option<u32>) {
    let ui = ctx.ui();
    let app = ui.global::<App>();
    let mut note = String::new();
    if let Some(u) = ctx.user() {
        let st = ctx.bill_state.borrow().clone();
        let held = st.is_some_and(|st| crate::bill::hold_at_lock(ctx, &st, &u));
        *ctx.locked_from.borrow_mut() = Some((u.id, app.get_page().to_string()));
        note = match (idle_minutes, held) {
            (Some(m), true) => format!("Locked after {} without use. {}'s bill is held for them.", minutes(m), u.name),
            (Some(m), false) => format!("Locked after {} without use.", minutes(m)),
            (None, true) => format!("{}'s bill is held for them.", u.name),
            (None, false) => String::new(),
        };
    }
    // The owner's PIN window is never left open for the next person, and Collect and Change
    // customer lie over every page, the sign-in screen too: nobody takes money or looks up a
    // customer there.
    app.set_pin_open(false);
    ui.global::<crate::People>().set_collect_open(false);
    ui.global::<crate::Whose>().set_open(false);
    ctx.drop_pin_callback();
    ctx.product_by_owner.borrow_mut().take();
    app.set_cp_open(false);
    // A vendor bill being entered is saved as a draft while its person is still signed in.
    let page = app.get_page();
    if page == "stock-new" || page == "product-new" {
        crate::stock::leaving(ctx);
    }
    *ctx.user.borrow_mut() = None;
    ctx.store.borrow_mut().set_read_only(false);
    ctx.store.borrow_mut().set_counter_only(false);
    app.set_is_accountant(false);
    let si = ui.global::<SignIn>();
    si.set_pin("".into());
    si.set_error("".into());
    si.set_note(note.into());
    go(ctx, "signin");
}

/// After a sign-in: someone else's open windows close; a bill held when the app locked on this
/// person comes back to the counter, or else the page they were on.
pub fn give_back(ctx: &Shared) {
    let Some(u) = ctx.user() else { return };
    let ui = ctx.ui();
    ui.global::<SignIn>().set_note("".into());
    let from = ctx.locked_from.borrow_mut().take();
    let same = from.as_ref().is_some_and(|(id, _)| *id == u.id);
    if !same {
        close_windows(ctx);
    }
    if u.is_accountant() {
        return;
    }
    let held = ctx.store.borrow().bill_held_at_lock(u.id).ok().flatten();
    if let Some(id) = held {
        let st = ctx.bill_state.borrow().clone();
        let cart = ctx.store.borrow_mut().resume_bill(id);
        if let (Some(st), Ok(cart)) = (st, cart) {
            crate::bill::load_cart(ctx, &st, cart);
            go(ctx, "bill");
            ctx.toast("Your bill is back as you left it", "success");
            return;
        }
    }
    let Some((_, page)) = from.filter(|_| same) else { return };
    if matches!(page.as_str(), "home" | "signin" | "onboarding" | "loading") {
        return;
    }
    if KEEP_AS_IS.contains(&page.as_str()) {
        ui.global::<App>().set_page(page.into());
        crate::home::refresh_badges(ctx);
    } else {
        // Through the menu's checks, so a page this person may not open stays closed.
        ui.global::<App>().invoke_navigate(page.into());
    }
}

/// Closes the windows that sit over every page (UPI, customers), so the next person never
/// sees what the last one had open.
fn close_windows(ctx: &Shared) {
    let ui = ctx.ui();
    // Page-local dialogs may contain pricing details from the previous session.
    ui.global::<Admin>().set_ex_open(false);
    let people = ui.global::<crate::People>();
    people.set_vh_open(false);
    people.set_vc_open(false);
    crate::dues::clear(ctx);
    let u = ui.global::<crate::Upi>();
    for set in [
        crate::Upi::set_bank_open,
        crate::Upi::set_id_open,
        crate::Upi::set_move_open,
        crate::Upi::set_settle_open,
        crate::Upi::set_qr_open,
        crate::Upi::set_waiting_open,
        crate::Upi::set_recv_open,
        crate::Upi::set_np_open,
    ] {
        set(&u, false);
    }
    let c = ui.global::<crate::Crm>();
    for set in [crate::Crm::set_ed_open, crate::Crm::set_more_open, crate::Crm::set_skip_open, crate::Crm::set_offer_open, crate::Crm::set_msg_open] {
        set(&c, false);
    }
}

/// How long since the window was last used.
pub fn since(at: Instant) -> Duration {
    Instant::now().saturating_duration_since(at)
}
