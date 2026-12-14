//! Create My Company and PIN sign-in.

use retail_domain::gst::validate_gstin;
use retail_store::setup::{CompanySetup, STATES};
use slint::{ComponentHandle, Model};

use crate::ctx::go;
use crate::{Onboard, Shared, SignIn, SignInPerson, fmt, paths};

fn state_options() -> Vec<String> {
    // The name only (the user, 2026-11-24): the GST state code is read from the choice.
    STATES.iter().map(|(_, n)| n.to_string()).collect()
}

fn validate_step(ob: &Onboard, step: i32) -> Result<(), String> {
    match step {
        0 => {
            if ob.get_shop_name().trim().is_empty() {
                return Err("Enter the shop name. It is printed at the top of every bill.".into());
            }
        }
        1 => {
            if ob.get_gst_registered() {
                let gstin = ob.get_gstin().trim().to_ascii_uppercase();
                let state = validate_gstin(&gstin).map_err(|e| e.to_string())?;
                let idx = STATES.iter().position(|(c, _)| *c == state).map(|i| i as i32).unwrap_or(-1);
                if idx < 0 {
                    return Err("The GSTIN's state code is not recognised".into());
                }
                if ob.get_state_index() >= 0 && ob.get_state_index() != idx {
                    return Err(format!("The GSTIN is from {}, but the state chosen is different. Choose {} or check the GSTIN.", STATES[idx as usize].1, STATES[idx as usize].1));
                }
                ob.set_state_index(idx);
                ob.set_gstin(gstin.into());
            } else if ob.get_state_index() < 0 {
                return Err("Choose the state where the shop is".into());
            }
        }
        2 => {
            if ob.get_owner_name().trim().is_empty() {
                return Err("Enter the owner's name".into());
            }
            let pin = ob.get_pin();
            if pin.len() < 4 || pin.len() > 8 || !pin.chars().all(|c| c.is_ascii_digit()) {
                return Err("The PIN must be 4 to 8 digits, numbers only".into());
            }
            if pin != ob.get_pin2() {
                return Err("The two PINs are different. Type them again".into());
            }
            if ["1234", "0000", "1111", "12345678"].contains(&pin.as_str()) {
                return Err("This PIN is too easy to guess. Choose another".into());
            }
        }
        _ => {}
    }
    Ok(())
}

/// The people who may sign in, with one picked (Users and Access PRD §8a): the person whose
/// session locked, or else the last to sign in, so the usual case is only the PIN.
fn show_people(ctx: &Shared) {
    let store = ctx.store.borrow();
    let first_owner = store.owner().ok().map(|o| o.id);
    // The owner first, then a second owner, the counter staff, and the accountant.
    let mut people: Vec<_> = store.people().unwrap_or_default().into_iter().filter(|p| p.active).collect();
    people.sort_by_key(|p| (if Some(p.user.id) == first_owner { 0 } else if p.user.is_owner() { 1 } else if p.user.is_accountant() { 3 } else { 2 }, p.user.name.clone()));
    let locked = ctx.locked_from.borrow().as_ref().map(|(id, _)| *id);
    let last = people.iter().filter(|p| p.last_sign_in.is_some()).max_by(|a, b| a.last_sign_in.cmp(&b.last_sign_in)).map(|p| p.user.id);
    let chosen = locked.or(last).and_then(|id| people.iter().position(|p| p.user.id == id)).unwrap_or(0);
    let rows: Vec<SignInPerson> = people
        .iter()
        .map(|p| {
            let u = &p.user;
            let role = if u.is_owner() && Some(u.id) != first_owner {
                "Second owner"
            } else if u.is_owner() {
                "Owner"
            } else if u.is_accountant() {
                "Accountant"
            } else {
                store.allowances(u).map(|a| a.preset_name()).unwrap_or("Counter staff")
            };
            SignInPerson { id: u.id as i32, name: u.name.clone().into(), role: role.into(), owner: u.is_owner() }
        })
        .collect();
    let ui = ctx.ui();
    let si = ui.global::<SignIn>();
    si.set_people(fmt::model(rows));
    si.set_chosen(chosen as i32);
}

pub fn wire(ctx: &Shared) {
    ctx.on_page("signin", show_people);
    let ui = ctx.ui();
    let ob = ui.global::<Onboard>();
    ob.set_states(fmt::strings(state_options()));
    ob.set_backup_dir(paths::default_backup_dir().display().to_string().into());

    let c = ctx.clone();
    ob.on_next(move || {
        let ui = c.ui();
        let ob = ui.global::<Onboard>();
        match validate_step(&ob, ob.get_step()) {
            Ok(()) => {
                ob.set_error("".into());
                ob.set_step((ob.get_step() + 1).min(3));
            }
            Err(e) => ob.set_error(e.into()),
        }
    });

    let c = ctx.clone();
    ob.on_back(move || {
        let ui = c.ui();
        let ob = ui.global::<Onboard>();
        ob.set_error("".into());
        ob.set_step((ob.get_step() - 1).max(0));
    });

    let c = ctx.clone();
    ob.on_choose_folder(move || {
        let ui = c.ui();
        let ob = ui.global::<Onboard>();
        if let Some(dir) = rfd::FileDialog::new().set_title("Choose where backups are saved").set_directory(ob.get_backup_dir().as_str()).pick_folder() {
            ob.set_backup_dir(dir.display().to_string().into());
        }
    });

    let c = ctx.clone();
    ob.on_create(move || {
        let ui = c.ui();
        let ob = ui.global::<Onboard>();
        for step in 0..3 {
            if let Err(e) = validate_step(&ob, step) {
                ob.set_step(step);
                ob.set_error(e.into());
                return;
            }
        }
        let backup_dir = ob.get_backup_dir().trim().to_string();
        if backup_dir.is_empty() {
            ob.set_error("Choose a backup folder".into());
            return;
        }
        ob.set_busy(true);
        let setup = CompanySetup {
            name: ob.get_shop_name().to_string(),
            legal_name: ob.get_legal_name().to_string(),
            gst_registered: ob.get_gst_registered(),
            composition: ob.get_gst_registered() && ob.get_gst_scheme() == 0,
            gstin: ob.get_gstin().to_string(),
            state_code: STATES.get(ob.get_state_index().max(0) as usize).map(|s| s.0.to_string()).unwrap_or_default(),
            address: ob.get_address().to_string(),
            phone: ob.get_phone().to_string(),
            email: String::new(),
            owner_name: ob.get_owner_name().to_string(),
            owner_pin: ob.get_pin().to_string(),
            invoice_prefix: "INV".into(),
            backup_dir: backup_dir.clone(),
        };
        let created = c.store.borrow_mut().create_company(&setup);
        match created {
            Ok(owner) => {
                // The shop takes no returns for a refund, only exchanges; the owner can change
                // it in Settings (Returns PRD §2).
                let _ = c.store.borrow_mut().set_refund_returns(&owner, false);
                *c.user.borrow_mut() = Some(owner);
                let backup = c.store.borrow_mut().backup_now(std::path::Path::new(&backup_dir), "first");
                ob.set_busy(false);
                ob.set_pin("".into());
                ob.set_pin2("".into());
                c.refresh_company();
                crate::home::apply_user(&c);
                go(&c, crate::home::start_page(&c));
                // The owner's recovery code, to keep at home (Users and Access PRD §15 Q7).
                crate::owners::make_and_show(&c);
                match backup {
                    Ok(b) if b.verified => c.toast("Your shop is ready. The first backup is saved and checked.", "success"),
                    Ok(b) => c.toast(format!("Shop created, but the first backup could not be checked: {}", b.error), "danger"),
                    Err(e) => c.toast(format!("Shop created, but the backup failed: {e}. Open Backup to try another folder."), "danger"),
                }
            }
            Err(e) => {
                ob.set_busy(false);
                ob.set_error(e.to_string().into());
            }
        }
    });

    let si = ui.global::<SignIn>();
    let c = ctx.clone();
    si.on_submit(move |pin| {
        let ui = c.ui();
        let si = ui.global::<SignIn>();
        let Some(person) = si.get_people().row_data(si.get_chosen().max(0) as usize) else { return };
        if let Some(msg) = c.pin_paused(person.id as i64, &person.name) {
            si.set_pin("".into());
            si.set_error(msg.into());
            return;
        }
        let result = c.store.borrow().sign_in(person.id as i64, &pin);
        match result {
            Ok(user) => {
                *c.user.borrow_mut() = Some(user);
                si.set_pin("".into());
                si.set_error("".into());
                crate::home::apply_user(&c);
                go(&c, crate::home::start_page(&c));
                crate::home::signed_in(&c, &pin);
                // A first PIN is replaced before anything is given back.
                if !ui.global::<crate::App>().get_cp_open() {
                    crate::lock::give_back(&c);
                }
            }
            Err(_) => {
                let _ = c.store.borrow().note_wrong_pin(person.id as i64);
                si.set_pin("".into());
                si.set_error("That PIN is not correct. Try again.".into());
            }
        }
    });
}
