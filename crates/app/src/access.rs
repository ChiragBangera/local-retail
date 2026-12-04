//! Allowances (Users and Access PRD §6, built 2026-11-22): what the owner lets each employee do
//! beyond billing, from the Counter staff or Senior staff starting point, in Settings → People
//! who use the app → What they may do…. The store checks them in each command; the screens
//! follow so nothing is offered that would then refuse.

use std::cell::Cell;

use retail_store::people::{Allow, Allowances, share_words};
use slint::ComponentHandle;

use crate::{Admin, App, Shared, fmt};

thread_local! {
    /// Whose allowances the window is changing.
    static EDITING: Cell<i64> = const { Cell::new(0) };
}

/// Sets the session's switches for the signed-in person.
pub fn apply(ctx: &Shared) {
    let ui = ctx.ui();
    let app = ui.global::<App>();
    let a = ctx.user().and_then(|u| ctx.store.borrow().allowances(&u).ok()).unwrap_or(Allowances::ALL);
    app.set_can_stitch(a.stitching);
    app.set_can_collect_dues(a.collect_dues);
    app.set_can_add_products(a.add_products);
    app.set_can_print_tags(a.print_tags);
    app.set_can_count_drawer(a.count_drawer);
    app.set_can_small_expenses(ctx.user().is_some_and(|u| !u.is_owner()) && a.expense_limit.0 > 0);
    let employee = ctx.user().is_some_and(|u| !u.is_owner() && !u.is_accountant());
    app.set_discount_note(
        if !employee {
            String::new()
        } else if a.discount_bps == 0 {
            "Any discount needs the owner's approval when you finish the bill.".into()
        } else {
            format!("You may give up to {}% off without the owner; more needs their approval.", share_words(a.discount_bps))
        }
        .into(),
    );
}

/// Whether the signed-in person may do `a` (always, for the owner).
pub fn may(ctx: &Shared, a: Allow) -> bool {
    ctx.user().is_some_and(|u| ctx.store.borrow().allowed(&u, a))
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let admin = ui.global::<Admin>();
    admin.set_al_discounts(fmt::strings(Allowances::DISCOUNT_CHOICES.iter().map(|b| if *b == 0 { "None: every discount asks you".to_string() } else { format!("{}%", share_words(*b)) })));
    let c = ctx.clone();
    admin.on_open_allowances(move |id| open(&c, id as i64));
    let c = ctx.clone();
    admin.on_al_preset_picked(move |i| {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        match i {
            0 => show(&a, Allowances::COUNTER_STAFF),
            1 => show(&a, Allowances::SENIOR_STAFF),
            _ => {}
        }
    });
    let c = ctx.clone();
    admin.on_al_changed(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        a.set_al_preset(preset_index(&read(&a)));
    });
    let c = ctx.clone();
    admin.on_save_allowances(move || save(&c));

    let home = ui.global::<crate::Home>();
    home.set_se_heads(fmt::strings(retail_store::money::SMALL_EXPENSE_HEADS.iter().map(|(_, n)| n.to_string())));
    let c = ctx.clone();
    home.on_dc_save(move || save_drawer_count(&c));
    let c = ctx.clone();
    home.on_se_open_now(move || {
        let ui = c.ui();
        let h = ui.global::<crate::Home>();
        h.set_se_amount("".into());
        h.set_se_note("".into());
        h.set_se_error("".into());
        h.set_se_left(expense_left(&c).into());
        h.set_se_open(true);
    });
    let c = ctx.clone();
    home.on_se_save(move || save_small_expense(&c));
    let c = ctx.clone();
    home.on_pt_changed(move || find_for_tags(&c));
    let c = ctx.clone();
    home.on_pt_print(move |vid| {
        if !may(&c, Allow::PrintTags) {
            return c.toast("Printing price tags is not switched on for you. Ask the owner", "danger");
        }
        crate::print::print_tags(&c, vid as i64);
    });
}

/// Items for the employee's Print price tags window: a scanned code, or up to six by name (the window fits 768 px).
fn find_for_tags(ctx: &Shared) {
    let ui = ctx.ui();
    let home = ui.global::<crate::Home>();
    let text = home.get_pt_search().trim().to_string();
    let found = if text.is_empty() {
        vec![]
    } else {
        let store = ctx.store.borrow();
        match store.find_by_code(&text) {
            Ok(Some(v)) => vec![v],
            _ => store.search_variants(&text, 6).unwrap_or_default(),
        }
    };
    home.set_pt_results(fmt::model(
        found
            .into_iter()
            .map(|v| {
                let pieces = (v.on_hand.milli() / 1000).max(0);
                let tags = pieces.clamp(1, 200);
                crate::ListRow {
                    id: v.variant_id as i32,
                    title: v.display_name().into(),
                    sub: format!("{} · {} in the shop", v.price.format_inr(), pieces).into(),
                    a: format!("Print {}", fmt::plural(tags, "tag", "tags")).into(),
                    ..Default::default()
                }
            })
            .collect(),
    ));
}

fn preset_index(a: &Allowances) -> i32 {
    match a.preset_name() {
        "Counter staff" => 0,
        "Senior staff" => 1,
        _ => 2,
    }
}

fn show(ui: &Admin, a: Allowances) {
    ui.set_al_discount(Allowances::DISCOUNT_CHOICES.iter().position(|b| *b == a.discount_bps).unwrap_or(0) as i32);
    ui.set_al_dues(a.collect_dues);
    ui.set_al_stitching(a.stitching);
    ui.set_al_products(a.add_products);
    ui.set_al_tags(a.print_tags);
    ui.set_al_all_bills(a.all_bills_today);
    ui.set_al_own_total(a.own_total);
    ui.set_al_drawer(a.count_drawer);
    ui.set_al_expense(if a.expense_limit.is_zero() { String::new() } else { a.expense_limit.to_plain().trim_end_matches(".00").to_string() }.into());
    ui.set_al_preset(preset_index(&a));
}

/// The switches as set; an amount that cannot be read counts as none until it is fixed.
fn read(ui: &Admin) -> Allowances {
    read_checked(ui).unwrap_or_else(|_| read_switches(ui))
}

fn read_checked(ui: &Admin) -> Result<Allowances, String> {
    let text = ui.get_al_expense().trim().to_string();
    let limit = if text.is_empty() { retail_domain::Paise::ZERO } else { retail_domain::Paise::parse(&text).map_err(|e| format!("Small expenses: {e}"))? };
    Ok(Allowances { expense_limit: limit, ..read_switches(ui) })
}

fn read_switches(ui: &Admin) -> Allowances {
    let i = (ui.get_al_discount().max(0) as usize).min(Allowances::DISCOUNT_CHOICES.len() - 1);
    Allowances {
        discount_bps: Allowances::DISCOUNT_CHOICES[i],
        collect_dues: ui.get_al_dues(),
        stitching: ui.get_al_stitching(),
        add_products: ui.get_al_products(),
        print_tags: ui.get_al_tags(),
        all_bills_today: ui.get_al_all_bills(),
        own_total: ui.get_al_own_total(),
        count_drawer: ui.get_al_drawer(),
        expense_limit: retail_domain::Paise::ZERO,
    }
}

pub fn open(ctx: &Shared, id: i64) {
    let person = ctx.store.borrow().people().ok().and_then(|p| p.into_iter().find(|p| p.user.id == id));
    let Some(p) = person else { return };
    let a = ctx.store.borrow().allowances(&p.user).unwrap_or(Allowances::COUNTER_STAFF);
    let ui = ctx.ui();
    let admin = ui.global::<Admin>();
    EDITING.with(|e| e.set(id));
    admin.set_al_who(p.user.name.into());
    show(&admin, a);
    admin.set_al_open(true);
}

fn save(ctx: &Shared) {
    let ui = ctx.ui();
    let admin = ui.global::<Admin>();
    let a = match read_checked(&admin) {
        Ok(a) => a,
        Err(e) => return ctx.toast(e, "danger"),
    };
    let id = EDITING.with(|e| e.get());
    let r = ctx.store.borrow_mut().set_allowances(&ctx.actor(), id, a);
    match r {
        Ok(()) => {
            admin.set_al_open(false);
            ctx.toast(format!("Saved: {} may do this from their next action", admin.get_al_who()), "success");
            crate::admin::refresh_settings(ctx);
        }
        Err(e) => ctx.error(&e),
    }
}

/// "You may pay up to ₹200 a day from the drawer; ₹140 is left today."
fn expense_left(ctx: &Shared) -> String {
    let Some(u) = ctx.user() else { return String::new() };
    let (limit, spent) = ctx.store.borrow().small_expenses_today(&u).unwrap_or_default();
    format!("You may pay up to {} a day from the drawer; {} is left today. The owner sees each one under your name.", limit.format_inr(), (limit - spent).max(retail_domain::Paise::ZERO).format_inr())
}

fn save_small_expense(ctx: &Shared) {
    let ui = ctx.ui();
    let h = ui.global::<crate::Home>();
    let amount = match retail_domain::Paise::parse(&h.get_se_amount()) {
        Ok(a) => a,
        Err(_) => return h.set_se_error("Enter the amount spent".into()),
    };
    let heads = retail_store::money::SMALL_EXPENSE_HEADS;
    let head = heads[(h.get_se_head().max(0) as usize).min(heads.len() - 1)].0;
    let r = ctx.store.borrow_mut().record_small_expense(&ctx.actor(), head, amount, &h.get_se_note());
    match r {
        Ok(_) => {
            h.set_se_open(false);
            ctx.toast(format!("Paid {} from the drawer", amount.format_inr()), "success");
        }
        Err(e) => h.set_se_error(e.to_string().into()),
    }
}

fn save_drawer_count(ctx: &Shared) {
    let ui = ctx.ui();
    let h = ui.global::<crate::Home>();
    let counted = match retail_domain::Paise::parse(&h.get_dc_amount()) {
        Ok(a) => a,
        Err(_) => return h.set_dc_error("Enter the cash counted in the drawer, like 4250".into()),
    };
    let r = ctx.store.borrow_mut().count_drawer(&ctx.actor(), counted, &h.get_dc_note());
    match r {
        Ok(()) => {
            h.set_dc_open(false);
            ctx.toast(format!("Counted {}. The owner sees it when closing the day", counted.format_inr()), "success");
        }
        Err(e) => h.set_dc_error(e.to_string().into()),
    }
}
