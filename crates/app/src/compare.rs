//! Compare offers… in Plan a sale, and Start from a goal… on Offers (Promotion PRD §6 steps 1
//! and 6, §9.5, §16). The store works the comparison out (`retail_store::what_if`); this module
//! shows it, and turns a goal into a plan filled in from the shop's own numbers.

use std::cell::RefCell;

use retail_domain::{Paise, Qty};
use retail_store::campaigns::{SaleOff, SaleTerms};
use retail_store::clock::{display_date, today};
use retail_store::what_if::{Scenario, WhatIf};
use slint::ComponentHandle;

use crate::{ListRow, Promo, Shared, fmt};

thread_local! {
    static SHOWN: RefCell<Vec<SaleTerms>> = const { RefCell::new(Vec::new()) };
}

fn pct(bps: i64) -> String {
    format!("{}%", (bps + if bps < 0 { -50 } else { 50 }) / 100)
}

fn pieces(q: Qty) -> String {
    match q.milli() {
        m if m % 1000 == 0 => fmt::plural(m / 1000, "piece", "pieces"),
        m if m < 1000 => "less than 1 piece".to_string(),
        m => format!("about {}", fmt::plural((m + 500) / 1000, "piece", "pieces")),
    }
}

/// Lift typed, in basis points (50 is 5000); empty is no rise.
fn lift(p: &Promo) -> Result<i64, String> {
    let v = p.get_cmp_lift();
    let v = v.trim().trim_end_matches('%').trim();
    if v.is_empty() {
        return Ok(0);
    }
    match Paise::parse(v) {
        Ok(x) if (0..=50_000).contains(&x.0) => Ok(x.0),
        _ => Err(format!("'{v}' is not a share between 0% and 500%")),
    }
}

fn rows(w: &WhatIf) -> Vec<ListRow> {
    let col = |f: &dyn Fn(&Scenario) -> String| -> [String; 3] { [0, 1, 2].map(|i| w.scenarios.get(i).map(f).unwrap_or_default()) };
    let row = |title: &str, sub: String, v: [String; 3]| ListRow { title: title.into(), sub: sub.into(), a: v[0].clone().into(), b: v[1].clone().into(), c: v[2].clone().into(), ..Default::default() };
    let mut out = vec![
        row(
            "In the sale",
            "Sizes and colours in stock".into(),
            col(&|s| {
                let left = if s.left_out > 0 { format!("; {} left out", s.left_out) } else { String::new() };
                format!("{} ({}){left}", s.in_sale, pieces(s.pieces))
            }),
        ),
        row("The customer saves", "On the usual piece".into(), col(&|s| format!("{} on a {} piece", fmt::money_short(s.usual_price - s.usual_sale_price), fmt::money_short(s.usual_price)))),
        row(
            "Your margin",
            "Before GST, on the sale's stock".into(),
            col(&|s| match (s.margin_bps, s.normal_margin_bps) {
                (Some(m), Some(n)) => format!("{} (normally {})", pct(m), pct(n)),
                _ => "–".into(),
            }),
        ),
        row(
            "For the same profit",
            "Pieces to sell for each one at full price".into(),
            col(&|s| match s.volume_x100 {
                Some(v) => format!("{}.{:02} times", v / 100, v % 100),
                None => "never: no profit on a piece".into(),
            }),
        ),
    ];
    let titles = ["At the usual pace".to_string(), format!("Sales up {}", pct(w.lift_bps)), format!("Sales up {}", pct(2 * w.lift_bps))];
    for (k, t) in titles.iter().enumerate() {
        if k > 0 && w.lift_bps == 0 {
            break;
        }
        out.push(row(
            t,
            if k == 0 { format!("Over the sale's {}", fmt::plural(w.days, "day", "days")) } else { "Your guess, not a forecast".into() },
            col(&|s| {
                let o = &s.outcomes[k];
                format!("{} sold, {} off, {} profit; {} left", pieces(o.pieces), fmt::money_short(o.off), fmt::money_short(o.profit), pieces(o.left))
            }),
        ));
    }
    out
}

/// Works the comparison out again from the sale dialog and the guess typed.
fn show(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let t = match crate::campaigns::terms(&p) {
        Ok(t) => t,
        Err(e) => {
            p.set_cmp_heads(fmt::strings(vec![]));
            p.set_cmp_note(format!("Fill in the sale first: {e}.").into());
            return;
        }
    };
    let lift_bps = match lift(&p) {
        Ok(l) => l,
        Err(e) => {
            p.set_cmp_note(e.into());
            return;
        }
    };
    let w = match ctx.store.borrow().what_if(&t, lift_bps) {
        Ok(w) => w,
        Err(e) => return p.set_cmp_note(e.to_string().into()),
    };
    if w.scenarios.is_empty() {
        p.set_cmp_heads(fmt::strings(vec![]));
        p.set_cmp_note("Combos and clearance sales have their own planners, which check each set or item.".into());
        return;
    }
    p.set_cmp_heads(fmt::strings(w.scenarios.iter().map(|s| capitalise(&s.words)).collect::<Vec<_>>()));
    p.set_cmp_typed(w.scenarios.iter().position(|s| s.typed).map(|i| i as i32).unwrap_or(-1));
    p.set_cmp_rows(fmt::model(rows(&w)));
    p.set_cmp_intro(
        format!(
            "{} from {} to {}, worked out from today's stock and costs. Without a sale, the usual pace sells {} in those days for {} profit.",
            t.name,
            display_date(t.starts),
            display_date(t.ends),
            pieces(w.normal_pieces),
            fmt::money_short(w.normal_profit)
        )
        .into(),
    );
    let unsold = if w.unsold > 0 { format!(" {} had no sale in 90 days, so the guesses leave them out.", fmt::plural(w.unsold, "size or colour", "sizes and colours")) } else { String::new() };
    p.set_cmp_note(format!("The pace is the last 90 days' sales of these items; the rest is your guess, never a promise. Every offer keeps each piece at or above its safe price, and leaves out what would go below it.{unsold}").into());
    SHOWN.with(|x| *x.borrow_mut() = w.scenarios.into_iter().map(|s| s.terms).collect());
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

pub fn open(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    if p.get_cmp_lift().trim().is_empty() {
        p.set_cmp_lift((retail_store::what_if::FIRST_LIFT_BPS / 100).to_string().into());
    }
    show(ctx);
    p.set_cmp_open(true);
}

/// Puts the chosen offer in the sale dialog.
fn use_offer(ctx: &Shared, i: usize) {
    let Some(t) = SHOWN.with(|x| x.borrow().get(i).cloned()) else { return };
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    match t.off {
        SaleOff::Percent(b) => {
            p.set_off_kind(0);
            p.set_off_value(retail_domain::gst::pct(b).into());
        }
        SaleOff::Amount(a) => {
            p.set_off_kind(1);
            p.set_off_value(a.to_plain().trim_end_matches(".00").to_string().into());
        }
        SaleOff::Free(y) => {
            p.set_off_kind(2);
            p.set_off_value((t.min_pieces - y).to_string().into());
            p.set_free_pieces(y.to_string().into());
        }
        SaleOff::Combo(_) => {}
    }
    p.set_cmp_open(false);
    crate::campaigns::check(ctx);
}

/// The goals (Promotion PRD §6 step 1), each with what it opens.
const GOALS: [(&str, &str); 5] = [
    ("Clear old stock", "Items with no sale in 90 days, each at the most off that keeps it at or above its safe price. You untick any to keep."),
    ("Bring in cash", "A share off everything for a week, to turn stock into money. Compare a lighter and a deeper offer before you approve."),
    ("Bigger bills", "A share off once the bill reaches about one and a half times your usual bill."),
    ("Sell outfits together", "Two to four items for one price, from your items that go together and your own bills."),
    ("A festival or season sale", "A share off an item or brand for the festival days, such as 20% off Sarees for Onam."),
];

fn open_goals(ctx: &Shared) {
    if !ctx.is_owner() {
        return ctx.toast("Only the owner can plan a sale", "danger");
    }
    let usual = ctx.store.borrow().usual_bill().unwrap_or_default();
    let rows = GOALS
        .iter()
        .enumerate()
        .map(|(i, (t, s))| {
            let sub = if i == 2 && (usual.0 > 0) { format!("{s} Your usual bill in the last 90 days: {}.", fmt::money_short(usual)) } else { s.to_string() };
            ListRow { id: i as i32, title: (*t).into(), sub: sub.into(), ..Default::default() }
        })
        .collect();
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    p.set_goal_rows(fmt::model(rows));
    show_templates(ctx);
    p.set_goal_open(true);
}

/// The owner's sale templates (Promotion PRD §11.3) under the goals.
fn show_templates(ctx: &Shared) {
    let rows = ctx
        .store
        .borrow()
        .sale_templates(today())
        .unwrap_or_default()
        .into_iter()
        .map(|t| {
            let days = (t.terms.ends - t.terms.starts).whole_days() + 1;
            let scope_name = match &t.terms.scope {
                retail_store::campaigns::SaleScope::Item(v) | retail_store::campaigns::SaleScope::Brand(v) => v.clone(),
                _ => String::new(),
            };
            let words = retail_store::campaigns::terms_words(&t.terms, &scope_name);
            let what = words.split(',').next().unwrap_or_default().to_string();
            let budget = if t.terms.plan.budget.0 > 0 { format!(" · budget {}", fmt::money_short(t.terms.plan.budget)) } else { String::new() };
            ListRow { id: t.id as i32, title: t.name.into(), sub: format!("{what} · {}{budget}", fmt::plural(days, "day", "days")).into(), ..Default::default() }
        })
        .collect();
    ctx.ui().global::<Promo>().set_tpl_rows(fmt::model(rows));
}

/// Plans a sale from template `id`, from today, checked as any new sale.
pub fn start_template(ctx: &Shared, id: i64) {
    let Some(t) = ctx.store.borrow().sale_templates(today()).unwrap_or_default().into_iter().find(|t| t.id == id) else { return };
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    p.set_goal_open(false);
    crate::campaigns::open_from_terms(ctx, &t.terms, format!("From your template {}. Today's stock and costs are checked again; change the days if you need to.", t.name));
}

/// Opens the planner for goal `i`, filled in.
pub fn pick_goal(ctx: &Shared, i: usize) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    p.set_goal_open(false);
    match i {
        0 => crate::campaigns::open_clearance_for(ctx, 90, None),
        3 => crate::combo_plan::open(ctx),
        _ => {
            crate::campaigns::open_plan(ctx);
            p.set_off_kind(0);
            p.set_off_value("10".into());
            match i {
                1 => {
                    p.set_name("Cash week".into());
                    p.set_scope_kind(0);
                }
                2 => {
                    p.set_name("Big bill offer".into());
                    p.set_scope_kind(0);
                    // About one and a half times the usual bill, in hundreds.
                    let usual = ctx.store.borrow().usual_bill().unwrap_or_default();
                    if usual.0 > 0 {
                        let aim = (usual.0 * 3 / 2 + 9_999) / 10_000 * 100;
                        p.set_min_spend(aim.to_string().into());
                    }
                }
                _ => {
                    // Aimed at the next festival on the calendar, when there is one: the week
                    // up to it.
                    let next = ctx.store.borrow().next_festival(today()).ok().flatten();
                    p.set_off_value("20".into());
                    match next {
                        Some(f) => {
                            p.set_name(format!("{} sale", f.name).into());
                            p.set_starts(display_date((f.day - time::Duration::days(6)).max(today())).into());
                            p.set_ends(display_date(f.day).into());
                        }
                        None => {
                            p.set_name("Festival sale".into());
                            p.set_ends(display_date(today() + time::Duration::days(9)).into());
                        }
                    }
                }
            }
            crate::campaigns::check(ctx);
            if i == 1 {
                open(ctx);
            }
        }
    }
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let c = ctx.clone();
    p.on_compare(move || open(&c));
    let c = ctx.clone();
    p.on_cmp_changed(move || show(&c));
    let c = ctx.clone();
    p.on_cmp_use(move |i| use_offer(&c, i.max(0) as usize));
    let c = ctx.clone();
    p.on_open_goals(move || open_goals(&c));
    let c = ctx.clone();
    p.on_goal_pick(move |i| pick_goal(&c, i.max(0) as usize));
    let c = ctx.clone();
    p.on_tpl_start(move |id| start_template(&c, id as i64));
    let c = ctx.clone();
    p.on_tpl_remove(move |id| {
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return };
        if let Err(e) = c.store.borrow_mut().remove_sale_template(&owner, id as i64) {
            c.error(&e);
        }
        show_templates(&c);
    });
}

/// For the self-test: the offers shown.
pub fn shown() -> Vec<SaleOff> {
    SHOWN.with(|x| x.borrow().iter().map(|t| t.off).collect())
}
