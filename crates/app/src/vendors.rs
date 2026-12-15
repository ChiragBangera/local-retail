//! A vendor's history and the vendor comparison (Stock and Vendor Intelligence PRD §15 Stage A,
//! built 2026-11-22), from Vendors and tailors: a vendor's row opens what they supplied, sent
//! back and claimed, the margin it should make at today's prices, and how their rates moved;
//! Compare vendors shows items bought from more than one vendor side by side. The owner and the
//! accountant see them; the owner notes the vendor's terms.

use std::cell::Cell;

use retail_domain::{Paise, Qty};
use retail_store::vendor_history::VendorTerms;
use slint::ComponentHandle;
use time::{Date, Duration, Month};

use crate::{People, Shared, fmt};

thread_local! {
    static OPEN: Cell<i64> = const { Cell::new(0) };
    /// The other record picked to join into the open vendor.
    static OTHER: Cell<i64> = const { Cell::new(0) };
}

/// "Karnataka · GSTIN 29… · 98…", under a vendor's name.
fn vendor_sub(v: &retail_store::parties::Vendor) -> String {
    [retail_store::setup::state_name(&v.state_code).to_string(), if v.gstin.is_empty() { String::new() } else { format!("GSTIN {}", v.gstin) }, v.phone.clone()]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn join_row(v: &retail_store::parties::Vendor, why: &str) -> crate::ListRow {
    crate::ListRow {
        id: v.id as i32,
        title: v.name.clone().into(),
        sub: vendor_sub(v).into(),
        c: format!("You owe {}", v.payable.format_inr()).into(),
        tag: why.into(),
        ..Default::default()
    }
}

/// The rows of Same vendor twice?: the vendors that look the same, or those found by name.
fn join_rows(ctx: &Shared, search: &str) {
    let id = OPEN.with(|o| o.get());
    let store = ctx.store.borrow();
    let (title, rows) = if search.trim().chars().count() < 2 {
        let found = store.same_vendor_suggestions(id).unwrap_or_default();
        let rows: Vec<_> = found.iter().map(|(v, why)| join_row(v, why.words())).collect();
        (if rows.is_empty() { "" } else { "Looks the same" }, rows)
    } else {
        let found = store.vendors(search).unwrap_or_default();
        let rows: Vec<_> = found.iter().filter(|v| v.id != id).take(8).map(|v| join_row(v, "")).collect();
        (if rows.is_empty() { "" } else { "Found" }, rows)
    };
    drop(store);
    let ui = ctx.ui();
    let p = ui.global::<People>();
    p.set_vj_rows_title(title.into());
    p.set_vj_rows(fmt::model(rows));
}

/// The period picked: the last 12 months, this financial year, or everything.
fn period(range: i32) -> (Date, Date) {
    let t = retail_store::clock::today();
    let from = match range {
        0 => t - Duration::days(364),
        1 => retail_domain::numbering::financial_year(t, Month::April).1,
        _ => Date::from_calendar_date(2000, Month::January, 1).unwrap_or(Date::MIN),
    };
    (from, t)
}

/// `8%`, `10.4%`.
pub fn pct(bps: i64) -> String {
    let s = format!("{:.1}", bps as f64 / 100.0);
    format!("{}%", s.trim_end_matches(".0"))
}

fn units(q: Qty, metres: bool) -> String {
    if metres { format!("{q} m") } else { q.to_string() }
}

fn rate_range(low: Paise, high: Paise) -> String {
    if low == high { fmt::money_short(low).to_string() } else { format!("{}–{}", fmt::money_short(low), fmt::money_short(high)) }
}

/// "Pays within 30 days · Goods arrive in about 7 days · Smallest order ₹10,000".
pub fn terms_words(t: &VendorTerms) -> String {
    let mut known = vec![];
    let mut missing = vec![];
    if t.credit_days > 0 {
        known.push(format!("The shop pays within {}", fmt::plural(t.credit_days, "day", "days")));
    } else {
        missing.push("days to pay");
    }
    if t.lead_days > 0 {
        known.push(format!("goods arrive in about {}", fmt::plural(t.lead_days, "day", "days")));
    } else {
        missing.push("days to arrive");
    }
    if t.min_order.0 > 0 {
        known.push(format!("smallest order {}", fmt::money_short(t.min_order)));
    } else {
        missing.push("smallest order");
    }
    let mut out = String::new();
    if !known.is_empty() {
        let k = known.join(" · ");
        out = k[..1].to_uppercase() + &k[1..] + ".";
    }
    if !missing.is_empty() {
        let m = match missing.as_slice() {
            [a] => a.to_string(),
            [a, b] => format!("{a} and {b}"),
            _ => "days to pay, days to arrive, and smallest order".into(),
        };
        out = format!("{out}{}Not noted yet: {m}.", if out.is_empty() { "" } else { " " });
    }
    out
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<People>();
    let c = ctx.clone();
    p.on_open_vendor(move |id| {
        OPEN.with(|o| o.set(id as i64));
        c.ui().global::<People>().set_vh_open(true);
        refresh_vendor(&c);
    });
    let c = ctx.clone();
    p.on_vh_range_changed(move || refresh_vendor(&c));
    let c = ctx.clone();
    p.on_ve_open_now(move || {
        let id = OPEN.with(|o| o.get());
        let Ok(v) = c.store.borrow().vendor(id) else { return };
        let ui = c.ui();
        let p = ui.global::<People>();
        p.set_ve_states(fmt::strings(retail_store::setup::STATES.iter().map(|(_, n)| n.to_string())));
        p.set_ve_name(v.name.into());
        p.set_ve_phone(v.phone.into());
        p.set_ve_gstin(v.gstin.into());
        p.set_ve_state(retail_store::setup::STATES.iter().position(|(c, _)| *c == v.state_code).map(|i| i as i32).unwrap_or(-1));
        p.set_ve_notes(v.notes.into());
        p.set_dialog_error("".into());
        p.set_ve_open(true);
    });
    let c = ctx.clone();
    p.on_ve_save(move || {
        let id = OPEN.with(|o| o.get());
        let Ok(v) = c.store.borrow().vendor(id) else { return };
        let ui = c.ui();
        let p = ui.global::<People>();
        let input = retail_store::parties::VendorInput {
            name: p.get_ve_name().to_string(),
            phone: p.get_ve_phone().to_string(),
            gstin: p.get_ve_gstin().to_string(),
            state_code: retail_store::setup::STATES.get(p.get_ve_state().max(0) as usize).filter(|_| p.get_ve_state() >= 0).map(|x| x.0.to_string()).unwrap_or_default(),
            payment_terms_days: v.payment_terms_days,
            notes: p.get_ve_notes().to_string(),
        };
        let user = c.actor();
        let r = c.store.borrow_mut().save_vendor(&user, Some(id), &input);
        match r {
            Ok(_) => {
                p.set_ve_open(false);
                refresh_vendor(&c);
                crate::people::refresh_vendors_pub(&c);
                c.toast("Vendor saved", "success");
            }
            Err(e) => p.set_dialog_error(e.to_string().into()),
        }
    });
    // Same vendor twice? (the user, 2026-12-06): another record of this vendor joins it.
    let c = ctx.clone();
    p.on_vj_open_now(move || {
        let ui = c.ui();
        let p = ui.global::<People>();
        p.set_vj_search("".into());
        p.set_dialog_error("".into());
        join_rows(&c, "");
        p.set_vj_open(true);
    });
    let c = ctx.clone();
    p.on_vj_search_changed(move |t| join_rows(&c, &t));
    let c = ctx.clone();
    p.on_vj_pick(move |other| {
        let id = OPEN.with(|o| o.get());
        let other = other as i64;
        let store = c.store.borrow();
        let (Ok(keep), Ok(o), Ok(rec)) = (store.vendor(id), store.vendor(other), store.vendor_records(other)) else { return };
        let twice = store.bill_numbers_on_both(id, other).unwrap_or_default();
        drop(store);
        OTHER.with(|x| x.set(other));
        let mut has = vec![fmt::plural(rec.bills, "vendor bill", "vendor bills")];
        if rec.drafts > 0 {
            has.push(fmt::plural(rec.drafts, "draft", "drafts"));
        }
        if rec.returns > 0 {
            has.push(fmt::plural(rec.returns, "return", "returns"));
        }
        has.push(fmt::plural(rec.payments, "payment", "payments"));
        let text = format!(
            "{} ({}, you owe {}) joins {}. Its vendor bills, goods sent back, payments, old dues, and item codes become {}'s, and its record goes. What you owe adds up the same: {}.",
            o.name,
            has.join(", "),
            rec.payable.format_inr(),
            keep.name,
            keep.name,
            (keep.payable + rec.payable).format_inr()
        );
        let warn = match twice.as_slice() {
            [] => String::new(),
            [n] => format!("Both have a bill numbered {n}. It may be one bill entered twice: look at both after joining."),
            many => format!("Both have bills numbered {}. They may be bills entered twice: look at them after joining.", many.join(", ")),
        };
        let ui = c.ui();
        let p = ui.global::<People>();
        p.set_vj_text(text.into());
        p.set_vj_warn(warn.into());
        p.set_dialog_error("".into());
        p.set_vj_confirm(true);
    });
    let c = ctx.clone();
    p.on_vj_join(move || {
        let (id, other) = (OPEN.with(|o| o.get()), OTHER.with(|x| x.get()));
        let user = c.actor();
        let r = c.store.borrow_mut().join_vendors(&user, id, other);
        let ui = c.ui();
        let p = ui.global::<People>();
        match r {
            Ok(()) => {
                p.set_vj_confirm(false);
                p.set_vj_open(false);
                refresh_vendor(&c);
                crate::people::refresh_vendors_pub(&c);
                c.toast("Joined into one vendor", "success");
            }
            Err(e) => p.set_dialog_error(e.to_string().into()),
        }
    });
    // Delete vendor (the user, 2026-12-06): one added by mistake goes, after a question; one
    // with records is kept, saying what it has.
    let c = ctx.clone();
    p.on_vd_ask(move || {
        let id = OPEN.with(|o| o.get());
        let store = c.store.borrow();
        let (Ok(v), Ok(has)) = (store.vendor(id), store.vendor_in_use(id)) else { return };
        drop(store);
        let text = if has.is_empty() {
            format!("{} has no vendor bills, payments, or dues. Its record goes, and it is no longer in the list of vendors.", v.name)
        } else {
            let list = match has.as_slice() {
                [one] => one.clone(),
                [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
                [] => String::new(),
            };
            format!(
                "{} has {list}. A vendor's bills, payments, and dues stay for your books and GST, so it cannot be deleted. If it is another vendor's record twice, join the two with Same vendor twice?",
                v.name
            )
        };
        let ui = c.ui();
        let p = ui.global::<People>();
        p.set_vd_text(text.into());
        p.set_vd_can(has.is_empty());
        p.set_dialog_error("".into());
        p.set_vd_open(true);
    });
    let c = ctx.clone();
    p.on_vd_delete(move || {
        let id = OPEN.with(|o| o.get());
        let user = c.actor();
        let r = c.store.borrow_mut().delete_vendor(&user, id);
        let ui = c.ui();
        let p = ui.global::<People>();
        match r {
            Ok(()) => {
                p.set_vd_open(false);
                p.set_vh_open(false);
                crate::people::refresh_vendors_pub(&c);
                c.toast("Vendor deleted", "success");
            }
            Err(e) => p.set_dialog_error(e.to_string().into()),
        }
    });
    let c = ctx.clone();
    p.on_vt_open_now(move || {
        let id = OPEN.with(|o| o.get());
        let t = c.store.borrow().vendor_terms(id).unwrap_or_default();
        let ui = c.ui();
        let p = ui.global::<People>();
        let n = |v: i64| if v > 0 { v.to_string() } else { String::new() };
        p.set_vt_credit(n(t.credit_days).into());
        p.set_vt_lead(n(t.lead_days).into());
        p.set_vt_min(if t.min_order.0 > 0 { fmt::money_short(t.min_order).trim_start_matches('₹').replace(',', "") } else { String::new() }.into());
        p.set_dialog_error("".into());
        p.set_vt_open(true);
    });
    let c = ctx.clone();
    p.on_save_terms(move || save_terms(&c));
    let c = ctx.clone();
    p.on_open_compare(move || {
        c.ui().global::<People>().set_vc_open(true);
        refresh_compare(&c);
    });
    let c = ctx.clone();
    p.on_vc_range_changed(move || refresh_compare(&c));
}

fn days(text: &str, what: &str) -> Result<i64, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(0);
    }
    t.parse::<i64>().map_err(|_| format!("{what}: type a number of days, like 30"))
}

fn save_terms(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<People>();
    let read = || -> Result<VendorTerms, String> {
        let min = p.get_vt_min().trim().to_string();
        Ok(VendorTerms {
            credit_days: days(&p.get_vt_credit(), "Days to pay")?,
            lead_days: days(&p.get_vt_lead(), "Days to arrive")?,
            min_order: if min.is_empty() { Paise::ZERO } else { Paise::parse(&min).map_err(|e| format!("Smallest order: {e}"))? },
        })
    };
    let t = match read() {
        Ok(t) => t,
        Err(e) => return p.set_dialog_error(e.into()),
    };
    let id = OPEN.with(|o| o.get());
    let r = ctx.store.borrow_mut().set_vendor_terms(&ctx.actor(), id, t);
    match r {
        Ok(()) => {
            p.set_vt_open(false);
            ctx.toast("Terms saved", "success");
            refresh_vendor(ctx);
        }
        Err(e) => p.set_dialog_error(e.to_string().into()),
    }
}

fn margin(owner: bool, bps: Option<i64>) -> slint::SharedString {
    if owner { bps.map(pct).unwrap_or_else(|| "—".into()).into() } else { Default::default() }
}

pub fn refresh_vendor(ctx: &Shared) {
    let owner = ctx.is_owner();
    let id = OPEN.with(|o| o.get());
    let ui = ctx.ui();
    let p = ui.global::<People>();
    let (from, to) = period(p.get_vh_range());
    let store = ctx.store.borrow();
    let Ok(v) = store.vendor(id) else { return };
    let h = match store.vendor_history(id, from, to) {
        Ok(h) => h,
        Err(e) => {
            drop(store);
            p.set_vh_open(false);
            return ctx.error(&e);
        }
    };
    // A shop that cannot claim the vendor's GST pays it as part of what the goods cost, so
    // what was bought and each cost include it.
    let claims = store.company().map(|c| c.scheme.charges_gst()).unwrap_or(true);
    let gst_words = if claims { "before GST" } else { "with GST" };
    p.set_vh_id(id as i32);
    p.set_vh_title(v.name.clone().into());
    let info = [retail_store::setup::state_name(&v.state_code).to_string(), if v.gstin.is_empty() { String::new() } else { format!("GSTIN {}", v.gstin) }, v.phone.clone(), if v.payable.0 > 0 { format!("You owe {}", fmt::money_short(v.payable)) } else { String::new() }];
    p.set_vh_info(info.into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ").into());
    p.set_vh_terms(terms_words(&h.terms).into());
    p.set_vh_bought(fmt::money_short(h.bought));
    p.set_vh_bought_note(if h.bills == 0 { "No bills in this period".into() } else { format!("On {}, {gst_words}", fmt::plural(h.bills, "bill", "bills")).into() });
    p.set_vh_back(fmt::money_short(h.sent_back));
    p.set_vh_back_note(
        match (h.returns, h.sent_back_bps()) {
            (0, _) => "Nothing sent back".to_string(),
            (n, Some(b)) => format!("{} of what was bought · {}", pct(b), fmt::plural(n, "debit note", "debit notes")),
            (n, None) => fmt::plural(n, "debit note", "debit notes"),
        }
        .into(),
    );
    p.set_vh_claims(h.claims.to_string().into());
    p.set_vh_claims_note(
        if h.claims == 0 { "No claims for faulty pieces".to_string() } else if h.claims_open > 0 { format!("{} still open · {} in all", h.claims_open, fmt::money_short(h.claims_value)) } else { format!("All settled · {} in all", fmt::money_short(h.claims_value)) }.into(),
    );
    p.set_vh_margin(margin(owner, h.margin_bps));
    p.set_vh_margin_note(if !owner { "".into() } else if h.margin_bps.is_some() { if claims { "At today's prices, before GST".into() } else { "At today's prices".into() } } else { "No selling prices yet".into() });
    let repeated = h.items.iter().filter(|i| i.change_bps.is_some()).count() as i64;
    p.set_vh_rates(
        if repeated == 0 {
            String::new()
        } else if h.went_up + h.went_down == 0 {
            format!("Our cost stayed the same on the {} bought again.", fmt::plural(repeated, "item", "items"))
        } else {
            let part = |n: i64, dir: &str| (n > 0).then(|| format!("{dir} on {}", fmt::plural(n, "item", "items")));
            let parts: Vec<String> = [part(h.went_up, "went up"), part(h.went_down, "came down")].into_iter().flatten().collect();
            format!("Our cost {} on the latest bill, against the bill before it.", parts.join(" and "))
        }
        .into(),
    );
    p.set_vh_items(fmt::model(
        h.items
            .iter()
            .map(|i| {
                let mut sub = vec![format!("{} · last on {}", fmt::plural(i.bills, "bill", "bills"), fmt::date_text(&i.last_date))];
                if i.change_bps.is_some_and(|c| c != 0) {
                    sub.push(format!("was {}", fmt::money_short(i.was)));
                }
                if i.sent_back.is_positive() {
                    sub.push(format!("{} sent back", units(i.sent_back, i.metres)));
                }
                let (tag, kind) = match i.change_bps {
                    Some(c) if c > 0 => (format!("Up {}", pct(c)), "warning"),
                    Some(c) if c < 0 => (format!("Down {}", pct(-c)), "success"),
                    Some(_) => ("Same".to_string(), "neutral"),
                    None => (String::new(), ""),
                };
                crate::ListRow {
                    id: i.product_id as i32,
                    title: fmt::item_name(&i.name, &i.brand).into(),
                    sub: sub.join(" · ").into(),
                    a: units(i.qty, i.metres).into(),
                    b: rate_range(i.last_low, i.last_high).into(),
                    c: margin(owner, i.margin_bps),
                    tag: tag.into(),
                    kind: kind.into(),
                    ..Default::default()
                }
            })
            .collect(),
    ));
}

pub fn refresh_compare(ctx: &Shared) {
    let owner = ctx.is_owner();
    let ui = ctx.ui();
    let p = ui.global::<People>();
    let (from, to) = period(p.get_vc_range());
    let items = match ctx.store.borrow().vendor_comparison(from, to) {
        Ok(i) => i,
        Err(e) => {
            p.set_vc_open(false);
            return ctx.error(&e);
        }
    };
    let claims = ctx.store.borrow().company().map(|c| c.scheme.charges_gst()).unwrap_or(true);
    let gst_words = if claims { "before GST, which you claim back" } else { "with the GST you cannot claim back" };
    p.set_vc_summary(
        if items.is_empty() {
            format!("Our cost is what one piece or metre cost the shop, after the vendor's discount, {gst_words}.")
        } else {
            format!(
                "{} came from more than one vendor. Each cost is the average for one piece or metre over the sizes and colours bought, after the vendor's discount, {gst_words}. Biggest difference first.",
                fmt::plural(items.len() as i64, "item", "items")
            )
        }
        .into(),
    );
    let mut rows = vec![];
    for it in &items {
        rows.push(crate::ListRow {
            id: -1,
            title: fmt::item_name(&it.name, &it.brand).into(),
            sub: if it.gap_bps > 0 { format!("{} apart, cheapest to dearest", pct(it.gap_bps)) } else { "The same cost from each vendor".into() }.into(),
            kind: "group".into(),
            ..Default::default()
        });
        for (n, v) in it.vendors.iter().enumerate() {
            let mut sub = vec![format!("Last bill {} at {}", fmt::date_text(&v.last_date), rate_range(v.last_low, v.last_high))];
            if v.sent_back.is_positive() {
                sub.push(format!("{} sent back", units(v.sent_back, it.metres)));
            }
            if v.claims > 0 {
                sub.push(fmt::plural(v.claims, "claim", "claims"));
            }
            rows.push(crate::ListRow {
                id: -1,
                title: v.vendor.clone().into(),
                sub: sub.join(" · ").into(),
                a: units(v.qty, it.metres).into(),
                b: margin(owner, v.margin_bps),
                c: fmt::money_short(v.avg_rate),
                tag: if n == 0 && it.gap_bps > 0 { "Cheapest".into() } else { "".into() },
                kind: "success".into(),
                ..Default::default()
            });
        }
    }
    p.set_vc_rows(fmt::model(rows));
}
