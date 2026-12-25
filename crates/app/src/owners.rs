//! Users and access 4c (Users and Access PRD §15 Q3, Q7, Q8; built 2026-11-22): adding a
//! second owner from Settings, each owner's recovery code (shown once when it is made, printed
//! on the bill printer if wanted) and Forgot your PIN? on the sign-in screen, and the shop's
//! hours so sign-ins outside them are marked.

use retail_store::owners::{ShopHours, time_words};
use slint::{ComponentHandle, Model};

use crate::ctx::go;
use crate::{Admin, App, Shared, SignIn, fmt};

thread_local! {
    /// The code on screen, kept only while its window is open, for printing.
    static SHOWN: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let app = ui.global::<App>();
    let c = ctx.clone();
    app.on_rc_print(move || print_code(&c));

    let si = ui.global::<SignIn>();
    let c = ctx.clone();
    si.on_fg_submit(move || recover(&c));

    let admin = ui.global::<Admin>();
    let mut choices = vec!["Not set".to_string()];
    choices.extend(ShopHours::choices().into_iter().map(time_words));
    admin.set_sh_choices(fmt::strings(choices));
    let c = ctx.clone();
    admin.on_save_shop_hours(move || save_hours(&c));
    let c = ctx.clone();
    admin.on_rc_make(move || {
        make_and_show(&c);
        refresh_settings(&c);
    });
}

/// Makes a new recovery code for the signed-in owner and shows it.
pub fn make_and_show(ctx: &Shared) {
    let Some(u) = ctx.user().filter(|u| u.is_owner()) else { return };
    let r = ctx.store.borrow_mut().make_recovery_code(&u);
    match r {
        Ok(code) => {
            let ui = ctx.ui();
            let app = ui.global::<App>();
            SHOWN.with(|s| *s.borrow_mut() = code.clone());
            app.set_rc_code(code.into());
            app.set_rc_who(u.name.into());
            app.set_rc_open(true);
        }
        Err(e) => ctx.error(&e),
    }
}

/// After an owner signs in (their own PIN chosen): a recovery code is made when they have none.
pub fn offer_if_missing(ctx: &Shared) {
    let Some(u) = ctx.user().filter(|u| u.is_owner()) else { return };
    if ctx.ui().global::<App>().get_cp_open() {
        return;
    }
    if ctx.store.borrow().recovery_code_made(u.id).ok().flatten().is_none() {
        make_and_show(ctx);
    }
}

fn print_code(ctx: &Shared) {
    let code = SHOWN.with(|s| s.borrow().clone());
    if code.is_empty() {
        return;
    }
    let ui = ctx.ui();
    let who = ui.global::<App>().get_rc_who().to_string();
    let store = ctx.store.borrow();
    let shop = store.company().map(|c| c.name).unwrap_or_default();
    let width = store.setting("printer.thermal_width").ok().flatten().unwrap_or_else(|| "80".into());
    drop(store);
    let note = retail_docs::NoteData {
        shop_name: shop,
        title: "Owner's recovery code".into(),
        big: code,
        lines: vec![format!("For {who}"), format!("Made on {}", retail_store::clock::display_date(retail_store::clock::today()))],
        footer: "If you forget your PIN: on the sign-in screen choose Forgot your PIN? and type this code. It works once. Keep this at home, away from the shop.".into(),
        width: width.clone(),
        ..Default::default()
    };
    print_secret_note(ctx, note, "recovery-code", "the recovery code", "Write the code down instead");
}

/// Prints a note that carries a secret (an owner's recovery code, the backup recovery key) on
/// the bill printer, and removes the copies made for the printer a minute later, so the
/// secret is never left in a file.
pub fn print_secret_note(ctx: &Shared, note: retail_docs::NoteData, name: &'static str, what: &'static str, fallback: &'static str) {
    let store = ctx.store.borrow();
    let printer = store.setting("printer.thermal").ok().flatten().unwrap_or_default();
    let width = note.width.clone();
    drop(store);
    let dots = crate::print::thermal_as_dots(ctx);
    let job = crate::print::Job { doc: crate::print::Doc::Note(note), printer: printer.clone(), name: name.into(), thermal: Some((width, dots)), tspl: None };
    crate::print::print_later(ctx, job, move |c, sent| {
        // The code is never left in a file: the copies made for the printer (its PDF, and
        // the printer dots or page pictures sent) go after a minute.
        let file = match &sent {
            Ok(f) => f.clone(),
            Err(u) => u.file.clone(),
        };
        if !file.as_os_str().is_empty() {
            slint::Timer::single_shot(std::time::Duration::from_secs(60), move || {
                let _ = std::fs::remove_file(&file);
                let dir = file.parent().map(std::path::Path::to_path_buf).unwrap_or_default();
                let _ = std::fs::remove_file(dir.join(format!("{name}.bin")));
                for i in 1..=4 {
                    let _ = std::fs::remove_file(dir.join(format!("{name}-{i}.png")));
                }
            });
        }
        match sent {
            Ok(_) => c.toast(format!("Sent {what} to {}", if printer.is_empty() { "the default printer" } else { printer.as_str() }), "success"),
            Err(u) if u.trouble.started => c.toast(format!("It may not have printed fully ({}). {fallback}", u.trouble.why), "danger"),
            Err(u) => c.toast(format!("Printing did not start ({}). {fallback}", u.trouble.why), "danger"),
        }
    });
}

/// Forgot your PIN?: the owner picked types their recovery code and a new PIN, which signs
/// them in, and a new code is made.
fn recover(ctx: &Shared) {
    let ui = ctx.ui();
    let si = ui.global::<SignIn>();
    let Some(owner) = si.get_people().row_data(si.get_chosen().max(0) as usize) else { return };
    if let Some(msg) = ctx.pin_paused(owner.id as i64, &owner.name) {
        return si.set_fg_error(msg.into());
    }
    let (code, pin) = (si.get_fg_code().to_string(), si.get_fg_pin().to_string());
    if pin != si.get_fg_pin2().as_str() {
        return si.set_fg_error("The two new PINs are not the same".into());
    }
    let r = ctx.store.borrow_mut().recover_owner_pin(owner.id as i64, &code, &pin);
    match r {
        Ok(user) => {
            si.set_fg_open(false);
            si.set_fg_code("".into());
            si.set_fg_pin("".into());
            si.set_fg_pin2("".into());
            *ctx.user.borrow_mut() = Some(user);
            crate::home::apply_user(ctx);
            go(ctx, crate::home::start_page(ctx));
            crate::home::signed_in(ctx, &pin);
            crate::lock::give_back(ctx);
            ctx.toast("Your new PIN is saved. Keep the new recovery code at home", "success");
        }
        Err(e) => si.set_fg_error(e.to_string().into()),
    }
}

pub fn refresh_settings(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let store = ctx.store.borrow();
    let owners = store.people().unwrap_or_default().into_iter().filter(|p| p.user.is_owner() && p.active).count();
    a.set_can_add_owner(owners < 2);
    if owners >= 2 && a.get_user_role() == 2 {
        a.set_user_role(0);
    }
    let made = ctx.user().and_then(|u| store.recovery_code_made(u.id).ok().flatten());
    a.set_rc_missing(made.is_none());
    a.set_rc_status(
        match made {
            Some(at) => format!("Your recovery code was made on {}. Keep it at home: it lets you choose a new PIN if you forget yours.", fmt::date_text(&at[..10.min(at.len())])),
            None => "You have no recovery code. Without it, a forgotten PIN means restoring a backup. Make one and keep it at home.".into(),
        }
        .into(),
    );
    let index = |m: u32| ShopHours::choices().iter().position(|c| *c == m).map(|i| i as i32 + 1).unwrap_or(0);
    match store.shop_hours().ok().flatten() {
        Some(h) => {
            a.set_sh_open(index(h.open));
            a.set_sh_close(index(h.close));
        }
        None => {
            a.set_sh_open(0);
            a.set_sh_close(0);
        }
    }
}

fn save_hours(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let pick = |i: i32| if i <= 0 { None } else { ShopHours::choices().get(i as usize - 1).copied() };
    let hours = match (pick(a.get_sh_open()), pick(a.get_sh_close())) {
        (Some(open), Some(close)) => Some(ShopHours { open, close }),
        (None, None) => None,
        // Half chosen: wait for the other.
        _ => return,
    };
    let r = ctx.store.borrow_mut().set_shop_hours(&ctx.actor(), hours);
    match r {
        Ok(()) => ctx.toast(hours.map(|h| format!("Shop hours: {}", h.words())).unwrap_or_else(|| "Shop hours cleared".into()), "success"),
        Err(e) => {
            ctx.error(&e);
            refresh_settings(ctx);
        }
    }
}
