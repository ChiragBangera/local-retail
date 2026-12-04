//! Settings → Opening balances (PRD §16.3, §20.1).

use std::cell::RefCell;
use std::rc::Rc;

use retail_domain::Paise;
use retail_store::clock::{display_date, parse_date};
use slint::ComponentHandle;

use crate::{ListRow, Opening, OpeningRow, Shared, fmt};

/// What is typed in each line, by account code.
type St = Rc<RefCell<Vec<(String, String)>>>;

fn plain(p: Paise) -> String {
    if p.is_zero() { String::new() } else { p.to_plain().trim_end_matches(".00").to_string() }
}

pub fn refresh(ctx: &Shared, st: &St) {
    let ui = ctx.ui();
    let o = ui.global::<Opening>();
    let Ok(ob) = ctx.store.borrow().opening_balances() else { return };
    o.set_date(display_date(ob.date).into());
    o.set_date_fixed(ob.date_fixed);
    o.set_date_help(if ob.date_fixed { "Opening balances are dated on this day; it stays once saved.".into() } else { "The day before your first bill in the app, or that morning.".into() });
    *st.borrow_mut() = ob.lines.iter().map(|l| (l.code.clone(), plain(l.amount))).collect();
    o.set_rows(fmt::model(
        ob.lines
            .iter()
            .map(|l| OpeningRow {
                code: l.code.clone().into(),
                label: l.name.clone().into(),
                help: match l.kind {
                    retail_store::opening::OpeningKind::Cash => "Counted in the drawer before the first bill.".into(),
                    retail_store::opening::OpeningKind::Bank => "From the passbook or statement on that day. Overdrawn: type it with a minus sign.".into(),
                    retail_store::opening::OpeningKind::Deposits => "Money paid that comes back later, such as the shop's rent deposit.".into(),
                    retail_store::opening::OpeningKind::Loans => "Bank loans and money borrowed for the shop, still to repay.".into(),
                },
                amount: plain(l.amount).into(),
            })
            .collect(),
    ));
    o.set_elsewhere(
        format!(
            "Also from before the app: opening stock {} at cost, customers owed {}, and the shop owed vendors {}.",
            ob.stock.format_inr(),
            ob.customer_dues.format_inr(),
            ob.vendor_dues.format_inr()
        )
        .into(),
    );
    o.set_share(
        if ob.owner_share.is_negative() {
            format!("The shop owed {} more than it had at the start (the owner's share in the opening balances).", (-ob.owner_share).format_inr())
        } else {
            format!("The owner's share at the start: {} (what the shop had less what it owed).", ob.owner_share.format_inr())
        }
        .into(),
    );
    o.set_saved(match ob.vouchers { 0 => "Not saved yet.".into(), 1 => "Saved once.".into(), n => format!("Saved {n} times; each change is kept in the day book.").into() });
    o.set_error("".into());
}

/// The amounts typed, or what to correct.
fn entered(st: &St) -> Result<Vec<(String, Paise)>, String> {
    st.borrow()
        .iter()
        .map(|(code, text)| {
            let t = text.trim().replace(',', "");
            if t.is_empty() {
                return Ok((code.clone(), Paise::ZERO));
            }
            Paise::parse(&t).map(|p| (code.clone(), p)).map_err(|_| format!("'{}' is not an amount. Type rupees, for example 25000", text.trim()))
        })
        .collect()
}

fn review(ctx: &Shared, st: &St) {
    let ui = ctx.ui();
    let o = ui.global::<Opening>();
    o.set_error("".into());
    let amounts = match entered(st) {
        Ok(a) => a,
        Err(e) => return o.set_error(e.into()),
    };
    let date = match parse_date(&o.get_date()) {
        Ok(d) => d,
        Err(e) => return o.set_error(e.to_string().into()),
    };
    let store = ctx.store.borrow();
    let changes = match store.opening_changes(&amounts) {
        Ok(c) => c,
        Err(e) => return o.set_error(e.to_string().into()),
    };
    if changes.is_empty() {
        return o.set_error("Nothing has changed. Type the amounts first.".into());
    }
    let ob = store.opening_balances().ok();
    o.set_changes(fmt::model(
        changes
            .iter()
            .map(|c| ListRow { title: c.name.clone().into(), a: fmt::money(c.from), c: fmt::money(c.to), ..Default::default() })
            .collect(),
    ));
    let cash_changes = changes.iter().any(|c| c.name == "Cash in the drawer");
    let mut note = String::new();
    if !ob.as_ref().is_some_and(|o| o.date_fixed) {
        note.push_str(&format!("They are dated {}, and that day stays once saved. ", display_date(date)));
    }
    if let (true, Some(day)) = (cash_changes, ob.as_ref().and_then(|o| o.first_closing)) {
        note.push_str(&format!(
            "The day was already closed on {}. If the drawer counted then held this cash, the difference was booked as cash short or over that day; ask your accountant before changing it.",
            display_date(day)
        ));
    }
    o.set_confirm_note(note.trim().to_string().into());
    o.set_confirm_error("".into());
    o.set_note("".into());
    o.set_confirm_open(true);
}

fn save(ctx: &Shared, st: &St) {
    let ui = ctx.ui();
    let o = ui.global::<Opening>();
    let Some(owner) = ctx.user().filter(|u| u.is_owner()) else {
        return o.set_confirm_error("Only the owner can change opening balances".into());
    };
    let amounts = match entered(st) {
        Ok(a) => a,
        Err(e) => return o.set_confirm_error(e.into()),
    };
    let date = match parse_date(&o.get_date()) {
        Ok(d) => d,
        Err(e) => return o.set_confirm_error(e.to_string().into()),
    };
    let result = ctx.store.borrow_mut().save_opening_balances(&owner, date, &amounts, &o.get_note());
    match result {
        Ok(number) => {
            o.set_confirm_open(false);
            refresh(ctx, st);
            ctx.toast(format!("Opening balances saved as {number}"), "success");
        }
        Err(e) => o.set_confirm_error(e.to_string().into()),
    }
}

pub fn wire(ctx: &Shared) {
    let st: St = Rc::new(RefCell::new(Vec::new()));
    let ui = ctx.ui();
    let o = ui.global::<Opening>();
    let s = st.clone();
    ctx.on_page("settings", move |c| refresh(c, &s));
    let s = st.clone();
    o.on_set_amount(move |code, text| {
        if let Some(slot) = s.borrow_mut().iter_mut().find(|(c, _)| c.as_str() == code.as_str()) {
            slot.1 = text.to_string();
        }
    });
    let (c, s) = (ctx.clone(), st.clone());
    o.on_review(move || review(&c, &s));
    let (c, s) = (ctx.clone(), st.clone());
    o.on_save(move || save(&c, &s));
}
