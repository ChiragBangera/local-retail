//! Home: today's figures and the attention worklist; shell badges.

use slint::ComponentHandle;

use crate::ctx::go;
use crate::{App, Home, Shared, WorkItem, fmt};

pub fn apply_user(ctx: &Shared) {
    let ui = ctx.ui();
    let app = ui.global::<App>();
    if let Some(u) = ctx.user() {
        app.set_user_name(u.name.clone().into());
        app.set_is_owner(u.is_owner());
        app.set_is_accountant(u.is_accountant());
        // The accountant's session changes nothing, whatever is pressed (PRD §3.3); an
        // employee's reads no reports or books (Users and Access PRD §5.2).
        ctx.store.borrow_mut().set_read_only(u.is_accountant());
        ctx.store.borrow_mut().set_counter_only(!u.is_owner() && !u.is_accountant());
        if !u.is_owner() {
            crate::dues::clear(ctx);
        }
    }
    crate::access::apply(ctx);
}

thread_local! {
    /// Whose PIN the dialog sets: None for one's own.
    static PIN_FOR: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

/// Opens the PIN dialog (Users and Access PRD §8): 0 change my own, 1 choose my own at the
/// first sign-in, 2 the owner gives `target` a new first PIN.
pub fn open_pin_change(ctx: &Shared, mode: i32, target: Option<i64>) {
    let ui = ctx.ui();
    let app = ui.global::<App>();
    let who = target.and_then(|id| ctx.store.borrow().people().ok()?.into_iter().find(|p| p.user.id == id).map(|p| p.user.name)).unwrap_or_default();
    PIN_FOR.with(|p| p.set(if mode == 2 { target } else { None }));
    app.set_cp_mode(mode);
    app.set_cp_who(who.into());
    app.set_cp_current("".into());
    app.set_cp_new("".into());
    app.set_cp_again("".into());
    app.set_cp_error("".into());
    app.set_cp_open(true);
}

fn save_pin(ctx: &Shared) {
    let ui = ctx.ui();
    let app = ui.global::<App>();
    let Some(me) = ctx.user() else { return };
    let mode = app.get_cp_mode();
    let new = app.get_cp_new().to_string();
    if mode != 2 && new != app.get_cp_again().as_str() {
        app.set_cp_error("The two new PINs are not the same".into());
        return;
    }
    let r = match mode {
        2 => match PIN_FOR.with(|p| p.get()) {
            Some(id) => ctx.store.borrow_mut().reset_pin(&me, id, &new),
            None => return,
        },
        // At the first sign-in the PIN just typed is the current one.
        1 => {
            let current: String = FIRST_PIN.with(|f| f.borrow().clone());
            ctx.store.borrow_mut().change_own_pin(&me, &current, &new)
        }
        _ => ctx.store.borrow_mut().change_own_pin(&me, &app.get_cp_current(), &new),
    };
    match r {
        Ok(()) => {
            app.set_cp_open(false);
            FIRST_PIN.with(|f| f.borrow_mut().clear());
            match mode {
                2 => {
                    ctx.toast(format!("{} has a new first PIN; they choose their own when they next sign in.", app.get_cp_who()), "success");
                    crate::ctx::go(ctx, "settings");
                }
                1 => {
                    ctx.toast("Your PIN is saved. Use it from now on.", "success");
                    crate::ctx::go(ctx, start_page(ctx));
                    crate::owners::offer_if_missing(ctx);
                }
                _ => ctx.toast("Your PIN is changed. Use the new one from now on.", "success"),
            }
        }
        Err(e) => app.set_cp_error(e.to_string().into()),
    }
}

thread_local! {
    /// The temporary PIN just typed at the sign-in screen, until its owner chooses their own.
    static FIRST_PIN: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// After a sign-in: recorded in the activity log; a temporary PIN from the owner is replaced
/// by the person's own before anything else (Users and Access PRD §8).
pub fn signed_in(ctx: &Shared, pin: &str) {
    let Some(u) = ctx.user() else { return };
    if u.is_owner() {
        let before = ctx.store.borrow().people().ok().and_then(|p| p.into_iter().find(|p| p.user.id == u.id)).and_then(|p| p.last_sign_in);
        OWNER_SEEN.with(|o| *o.borrow_mut() = before);
    }
    let _ = ctx.store.borrow().note_sign_in(&u);
    if ctx.store.borrow().must_change_pin(u.id).unwrap_or(false) {
        FIRST_PIN.with(|f| *f.borrow_mut() = pin.to_string());
        open_pin_change(ctx, 1, None);
    } else if u.is_owner() {
        // Wrong PINs since the owner last signed in: Home lists them, but the app opens on
        // New bill, so they are said at once too.
        let wrong = before_wrong_pins(ctx);
        if wrong > 0 {
            ctx.toast(format!("{} typed at the sign-in screen since you last signed in. Home has the details.", fmt::plural(wrong, "wrong PIN was", "wrong PINs were")), "warning");
        }
        crate::owners::offer_if_missing(ctx);
    }
}

/// The page the app opens on after signing in: New bill, always (the user, 2026-12-12: "Do
/// not open it on Home"). The accountant makes no bills and opens on Home.
pub fn start_page(ctx: &Shared) -> &'static str {
    if ctx.user().is_some_and(|u| u.is_accountant()) { "home" } else { "bill" }
}

/// Wrong PINs typed at the sign-in screen since the owner's sign-in before this one.
fn before_wrong_pins(ctx: &Shared) -> i64 {
    let since = OWNER_SEEN.with(|o| o.borrow().clone());
    since.as_deref().and_then(|t| ctx.store.borrow().wrong_pins_since(t).ok()).unwrap_or(0)
}

pub fn wire_pins(ctx: &Shared) {
    let ui = ctx.ui();
    let app = ui.global::<App>();
    let c = ctx.clone();
    app.on_change_my_pin(move || open_pin_change(&c, 0, None));
    let c = ctx.clone();
    app.on_cp_save(move || save_pin(&c));
    let c = ctx.clone();
    app.on_cp_cancel(move || {
        let ui = c.ui();
        let app = ui.global::<App>();
        app.set_cp_open(false);
        // A first PIN must be replaced: cancelling locks the app again.
        if app.get_cp_mode() == 1 {
            FIRST_PIN.with(|f| f.borrow_mut().clear());
            app.invoke_sign_out();
        }
    });
}

/// Backup freshness in plain words, and whether it needs attention.
pub fn backup_state(ctx: &Shared) -> (String, bool) {
    let last = ctx.store.borrow().last_verified_backup().ok().flatten();
    match last {
        None => ("No backup yet".into(), true),
        Some(b) => {
            let day = b.at.get(..10).unwrap_or("").to_string();
            let today = retail_store::clock::fmt_date(retail_store::clock::today());
            let stale = retail_store::clock::parse_date(&day)
                .map(|d| (retail_store::clock::today() - d).whole_days() > 1)
                .unwrap_or(true);
            let when = if day == today { format!("today at {}", b.at.get(11..16).unwrap_or("")) } else { fmt::date_text(&day) };
            (format!("Last backup {when}"), stale)
        }
    }
}

pub fn refresh_badges(ctx: &Shared) {
    let ui = ctx.ui();
    let app = ui.global::<App>();
    let (tailoring, drafts) = ctx.store.borrow().attention_counts().unwrap_or_default();
    app.set_tailoring_attention(tailoring as i32);
    app.set_drafts_attention(drafts as i32);
    app.set_dues_attention(crate::dues::to_remind(ctx) as i32);
    app.set_backup_attention(backup_state(ctx).1);
}

fn refresh(ctx: &Shared) {
    let ui = ctx.ui();
    let home = ui.global::<Home>();
    let s = match ctx.store.borrow().today_summary() {
        Ok(s) => s,
        Err(e) => {
            ctx.error(&e);
            return;
        }
    };
    // No takings or dues here: the screen faces the counter (the user, 2026-12-12). Today's
    // sales, cash, and UPI are on Money; what customers and vendors owe on their own pages.

    let mut work = Vec::new();
    if ctx.user().is_some_and(|u| u.is_accountant()) {
        home.set_work(fmt::model(work));
        return;
    }
    // A computer date earlier than the last bill (PRD §24 Release hardening R4): bills wait for it.
    let behind = ctx.store.borrow().clock_behind().ok().flatten();
    if let Some((now, last)) = behind {
        work.push(WorkItem {
            kind: "danger".into(),
            title: "The computer's date is wrong".into(),
            detail: format!("It says {}, but the last bill was made on {}. Bills cannot be made until the date and time are corrected in the computer's settings.", fmt::date_text(&now), fmt::date_text(&last)).into(),
            action: "".into(),
            target: "clock".into(),
        });
    }
    let waits = ctx.store.borrow().upi_waiting().unwrap_or_default();
    if !waits.is_empty() {
        let total: retail_domain::Paise = waits.iter().map(|w| w.left).sum();
        work.push(WorkItem {
            kind: "warning".into(),
            title: format!("{} for UPI, {}", fmt::plural(waits.len() as i64, "bill is waiting", "bills are waiting"), total.format_inr()).into(),
            detail: "Check the shop's phone, then mark each one received or not paid.".into(),
            action: "Check".into(),
            target: "upi-waiting".into(),
        });
    }
    // Money left to pay has its own page (UI/UX foundation §5.4): how many to ask, not how much.
    let dues = crate::dues::to_remind(ctx);
    if dues > 0 {
        work.push(WorkItem {
            kind: "info".into(),
            title: format!("Dues to remind today: {dues}").into(),
            detail: "Customers with money left to pay, to ask on WhatsApp or by phone.".into(),
            action: "Open dues".into(),
            target: "dues".into(),
        });
    }
    let reminders = crate::crm::reminder_count(ctx);
    if reminders > 0 {
        work.push(WorkItem {
            kind: "info".into(),
            title: format!("Reminders today: {reminders}").into(),
            detail: "Stitching, wishes, and offers, ready to send from the shop's WhatsApp or by phone.".into(),
            action: "Open reminders".into(),
            target: "reminders".into(),
        });
    }
    if ctx.is_owner() {
        // A section or whole-shop count left open, so it is not forgotten (PRD §10.5).
        if let Ok(Some(count)) = ctx.store.borrow().open_full_count() {
            let r = count.review(None);
            work.push(WorkItem {
                kind: "info".into(),
                title: format!("Stock count of {} is open", count.scope.phrase()).into(),
                detail: format!("{} of {} counted since {}. Finish it or discard it; stock changes only when you finish.", r.counted, retail_store::full_count::items(r.items), fmt::date_text(count.started_at.get(..10).unwrap_or(""))).into(),
                action: "Open count".into(),
                target: "stock-count".into(),
            });
        }
        // Composition tax (GST Composition module): the quarter just ended, until it is paid, and
        // a warning as the year's sales near the ₹1.5 crore limit of the scheme.
        let today = retail_store::clock::today();
        if let Ok(Some(q)) = ctx.store.borrow().composition_due(today) {
            let late = today > q.due;
            // The amount and the quarter's sales are behind Open, not on Home (customers can
            // read the screen).
            work.push(WorkItem {
                kind: if late { "danger" } else { "warning" }.into(),
                title: format!("CMP-08 for {} {}", q.label(), if late { "was due" } else { "is due" }).into(),
                detail: format!("Due by {}. Open it for the amount, file it on the GST portal, pay it, then record it here.", retail_store::clock::display_date(q.due)).into(),
                action: "Open".into(),
                target: "cmp08".into(),
            });
        }
        let is_comp = ctx.store.borrow().company().map(|c| c.scheme == retail_domain::gst::GstScheme::Composition).unwrap_or(false);
        if is_comp {
            let year = ctx.store.borrow().composition_year_turnover(today).unwrap_or_default();
            if year >= retail_domain::Paise::from_rupees(1_20_00_000) {
                work.push(WorkItem {
                    kind: "warning".into(),
                    title: "This year's sales are near the Composition limit".into(),
                    detail: "The scheme is for shops selling up to ₹1.5 crore a year; Reports shows the year's sales. Talk to your CA before they cross it.".into(),
                    action: "".into(),
                    target: "".into(),
                });
            }
        }
        // Pieces added as already in the shop that need a new tag (switch-over module §3).
        let waiting = crate::tags::waiting_pieces(ctx);
        if waiting > 0 {
            work.push(WorkItem {
                kind: "info".into(),
                title: format!("{} for a tag", fmt::plural(waiting, "piece waits", "pieces wait")).into(),
                detail: "New pieces from vendor bills, or pieces whose old tag was missing. Print the QR tags and put them on.".into(),
                action: "Print tags".into(),
                target: "print-tags".into(),
            });
        }
        // A sale whose review day has come (Promotion PRD §11.2): keep it, change it, or end it.
        let due: Vec<_> = ctx.store.borrow().sale_campaigns().unwrap_or_default().into_iter().filter(|s| s.review_due()).collect();
        for sale in due {
            let progress = ctx.store.borrow().clearance_progress(sale.id).ok().flatten();
            work.push(WorkItem {
                kind: "info".into(),
                title: format!("Time to review the {}", sale.terms.name).into(),
                detail: match progress {
                    Some(p) => format!("Old stock: {}. Keep it as it is, go deeper, or end it.", crate::campaigns::cleared_words(&p)),
                    None => "See how it is going, then keep it as it is, change it, or end it.".to_string(),
                }
                .into(),
                action: "Open sales".into(),
                target: "sales".into(),
            });
        }
        let item = crate::budget::home_item(&ctx.store.borrow());
        if let Some((item, _)) = item {
            work.push(item);
        }
        work.extend(crate::budget::category_home_items(&ctx.store.borrow()));
    }
    let (second, second_note, second_ok) = crate::admin::second_backup_state(ctx);
    if second.is_some() && !second_ok {
        work.push(WorkItem {
            kind: "warning".into(),
            title: "The second backup folder is behind".into(),
            detail: second_note.into(),
            action: "Open Backup".into(),
            target: "backup".into(),
        });
    }
    if let Some((cb, cloud_note, cloud_ok)) = crate::cloud::state(ctx) {
        if !cloud_ok {
            work.push(WorkItem {
                kind: "warning".into(),
                title: "The cloud backup is behind".into(),
                detail: cloud_note.into(),
                action: "Open Backup".into(),
                target: "backup".into(),
            });
        }
        if crate::cloud::key_due(&cb) {
            work.push(WorkItem {
                kind: "info".into(),
                title: "Check your backup recovery key".into(),
                detail: "It is three months since it was last checked. In Backup, scan the slip you keep at home to show it still opens the cloud copies.".into(),
                action: "Open Backup".into(),
                target: "backup".into(),
            });
        }
    }
    let (note, stale) = backup_state(ctx);
    if stale {
        work.push(WorkItem {
            kind: "danger".into(),
            title: "Backup is out of date".into(),
            detail: format!("{note}. Make a backup so a computer problem cannot lose your bills.").into(),
            action: "Back up now".into(),
            target: "backup".into(),
        });
    }
    if s.tailoring_overdue > 0 {
        work.push(WorkItem {
            kind: "danger".into(),
            title: format!("{} past the promised date", fmt::plural(s.tailoring_overdue, "stitching order is", "stitching orders are")).into(),
            detail: "Finish it soon, or tell the customer a new date.".into(),
            action: "Open tailoring".into(),
            target: "tailoring".into(),
        });
    }
    if s.tailoring_due_today > 0 {
        work.push(WorkItem {
            kind: "warning".into(),
            title: format!("{} for today", fmt::plural(s.tailoring_due_today, "stitching order is promised", "stitching orders are promised")).into(),
            detail: "Mark it ready when the stitching is done.".into(),
            action: "Open tailoring".into(),
            target: "tailoring".into(),
        });
    }
    if s.tailoring_ready > 0 {
        work.push(WorkItem {
            kind: "info".into(),
            title: format!("{} ready to hand over", fmt::plural(s.tailoring_ready, "stitching order", "stitching orders")).into(),
            detail: "You can tell the customer it is ready.".into(),
            action: "Open tailoring".into(),
            target: "tailoring-ready".into(),
        });
    }
    if s.purchase_drafts > 0 {
        work.push(WorkItem {
            kind: "warning".into(),
            title: format!("{} not yet added to stock", fmt::plural(s.purchase_drafts, "vendor bill is", "vendor bills are")).into(),
            detail: "Drafts do not change stock until the owner checks and adds them.".into(),
            action: "Review".into(),
            target: "stock".into(),
        });
    }
    if s.negative_stock > 0 {
        work.push(WorkItem {
            kind: "warning".into(),
            title: format!("{} sold without enough stock", fmt::plural(s.negative_stock, "item was", "items were")).into(),
            detail: "Enter the vendor bill for these items so stock is correct again.".into(),
            action: "See stock".into(),
            target: "reports".into(),
        });
    }
    if s.low_stock > 0 {
        work.push(WorkItem {
            kind: "info".into(),
            title: format!("{} running low", fmt::plural(s.low_stock, "item is", "items are")).into(),
            detail: "At or below the reorder level you set.".into(),
            action: if ctx.is_owner() { "What to order".into() } else { "See stock".into() },
            target: if ctx.is_owner() { "reorder".into() } else { "reports".into() },
        });
    }
    // An employee's Home (Users and Access PRD §7): counter work only, their own bills today,
    // and a backup problem said as "tell the owner".
    if let Some(u) = ctx.user().filter(|u| !u.is_owner() && !u.is_accountant()) {
        // Their own count and total only with the allowance (§6.1).
        let note = if ctx.store.borrow().allowed(&u, retail_store::people::Allow::OwnTotal) {
            let (n, total) = ctx.store.borrow().my_bills_today(u.id).unwrap_or_default();
            if n == 0 { "Your bills today: none yet.".to_string() } else { format!("Your bills today: {}, {}.", fmt::plural(n, "bill", "bills"), fmt::money_short(total)) }
        } else {
            String::new()
        };
        home.set_counter_note(note.into());
        let backup_problem = work.iter().any(|w| w.target == "backup");
        let stitching = ctx.store.borrow().allowed(&u, retail_store::people::Allow::Stitching);
        work.retain(|w| w.target == "upi-waiting" || w.target == "clock" || (stitching && w.target.starts_with("tailoring")));
        if backup_problem {
            work.push(WorkItem { kind: "warning".into(), title: "The backup needs the owner".into(), detail: "Tell the owner when they are in.".into(), action: "".into(), target: "".into() });
        }
    } else if ctx.is_owner() {
        // The app closed unexpectedly, or did not close properly (PRD §24 Release hardening), first.
        if let Some(dir) = ctx.data_dir.borrow().clone() {
            if let Some((_, when)) = crate::crash::unseen(&dir).first() {
                let at = when.get(..10).map(fmt::date_text).unwrap_or_default();
                work.insert(0, WorkItem {
                    kind: "warning".into(),
                    title: format!("Local Retail closed unexpectedly on {at} at {}", when.get(11..16).unwrap_or("")).into(),
                    detail: "Saved bills, stock, and money are safe. A bill being made then may need to be made again. If it happens again, tell whoever looks after the app.".into(),
                    action: "Got it".into(),
                    target: "crash-seen".into(),
                });
            } else if ctx.unclean_start.get() {
                work.insert(0, WorkItem {
                    kind: "info".into(),
                    title: "Local Retail did not close properly last time".into(),
                    detail: "Perhaps the power went or the computer was switched off. The shop's data was checked and is fine. A bill being made then may need to be made again.".into(),
                    action: "Got it".into(),
                    target: "crash-seen".into(),
                });
            }
        }
        // Wrong PINs typed at the sign-in screen since the owner last signed in (§8).
        let wrong = before_wrong_pins(ctx);
        if wrong > 0 {
            work.push(WorkItem {
                kind: "warning".into(),
                title: format!("{} typed at the sign-in screen since you last signed in", fmt::plural(wrong, "wrong PIN was", "wrong PINs were")).into(),
                detail: "If that was not you or your staff mistyping, change your PIN (the key at the top of the menu).".into(),
                action: "".into(),
                target: "".into(),
            });
        }
    }
    home.set_work(fmt::model(work));
}

thread_local! {
    /// When the owner last signed in before this session, for the wrong-PIN count.
    static OWNER_SEEN: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

pub fn wire(ctx: &Shared) {
    ctx.on_page("home", refresh);
    let ui = ctx.ui();
    let c = ctx.clone();
    ui.global::<Home>().on_open(move |target| {
        if target == "upi-waiting" {
            c.ui().global::<crate::Upi>().invoke_open_waiting();
        } else if target == "discount-budget" {
            crate::budget::open_from_home(&c);
        } else if let Some(key) = target.strip_prefix("discount-category:") {
            crate::budget::open_category_from_home(&c, key);
        } else if target == "cmp08" {
            // The window sits on Reports.
            go(&c, "reports");
            crate::composition::open(&c);
        } else if target == "print-tags" {
            crate::tags::print_waiting(&c);
            go(&c, "home");
        } else if target == "sales" {
            // Offers, where the sales are.
            go(&c, "offers");
        } else if target == "tailoring-ready" {
            crate::tailoring::open_list(&c, crate::tailoring::READY);
        } else if target == "crash-seen" {
            if let Some(dir) = c.data_dir.borrow().clone() {
                crate::crash::mark_seen(&dir);
            }
            c.unclean_start.set(false);
            go(&c, "home");
        } else if target == "reminders" {
            c.ui().global::<crate::Crm>().set_tab(1);
            go(&c, "customers");
        } else {
            go(&c, &target);
        }
    });
}
