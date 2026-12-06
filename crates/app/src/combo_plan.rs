//! Settings → Sales for customers → Plan a combo… (Promotion PRD §5.3): the owner picks two to
//! four parts and a price; the planner shows, from what the pieces cost and sell for, what the
//! set normally comes to, the safe price, what the customer saves and the shop keeps, a
//! suggested price, and what does not make sense, with ideas from the shop's own bills. The
//! store works it all out (`retail_store::combos`); this module only shows it.

use std::cell::RefCell;

use retail_domain::Paise;
use retail_store::campaigns::{SaleOff, SaleScope, SaleTerms};
use retail_store::clock::{display_date, parse_date, today};
use retail_store::combos::{ComboCheck, ComboIdea, ComboPart, PartKind, parts_words};
use slint::{ComponentHandle, Model};

use crate::{ComboPartRow, ListRow, Promo, Shared, SizeLine, SizeTick, fmt};

/// A part being planned: what it is chosen by and its name ("" until one is picked); for
/// chosen sizes, the product and the sizes and colours ticked.
#[derive(Default, Clone)]
struct PlanPart {
    kind: PartKind,
    name: String,
    product: Option<i64>,
    ticked: Vec<i64>,
}

impl PlanPart {
    fn of(kind: PartKind, name: &str) -> PlanPart {
        PlanPart { kind, name: name.to_string(), ..Default::default() }
    }
}

#[derive(Default)]
struct Plan {
    parts: Vec<PlanPart>,
    ideas: Vec<ComboIdea>,
    suggested: Paise,
    /// The name the planner made from the parts, kept in step until the owner types one.
    auto_name: String,
}

thread_local! {
    static PLAN: RefCell<Plan> = RefCell::new(Plan::default());
}

/// The values a part can take: the shop's list for its kind, or its products for chosen sizes
/// (with their ids).
fn values(ctx: &Shared, kind: PartKind) -> Vec<(Option<i64>, String)> {
    let s = ctx.store.borrow();
    match kind.detail() {
        Some(d) => s.detail_values(d).unwrap_or_default().into_iter().map(|v| (None, v.name)).collect(),
        None => s.products("").unwrap_or_default().into_iter().filter(|p| p.variant_count > 0).map(|p| (Some(p.id), p.name)).collect(),
    }
}

/// A product's sizes and colours: (variant id, "M · Red").
fn sizes(ctx: &Shared, product: i64) -> Vec<(i64, String)> {
    ctx.store
        .borrow()
        .product_variants(product)
        .unwrap_or_default()
        .into_iter()
        // Pieces at an older price while they last, each price named (PRD §28).
        .filter(|v| v.active && (!v.older() || v.on_hand.is_positive()))
        .map(|v| {
            let label = [v.size.as_str(), v.color.as_str()].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
            let label = if label.is_empty() { "One size".to_string() } else { label };
            (v.variant_id, if v.other_prices { format!("{label} · {}", v.price.format_inr_short()) } else { label })
        })
        .collect()
}

/// A set part's name: the product's, with the sizes when not all are in it ("Biba Kurti (M, L)").
fn set_name(ctx: &Shared, part: &PlanPart) -> String {
    let Some(pid) = part.product else { return part.name.clone() };
    let all = sizes(ctx, pid);
    if part.ticked.len() == all.len() {
        return part.name.clone();
    }
    let chosen: Vec<String> = all.iter().filter(|(id, _)| part.ticked.contains(id)).map(|(_, l)| l.clone()).collect();
    format!("{} ({})", part.name, chosen.join(", "))
}

fn chosen(ctx: &Shared, plan: &Plan) -> Vec<ComboPart> {
    plan.parts
        .iter()
        .filter(|p| !p.name.is_empty() && (p.kind != PartKind::Pieces || !p.ticked.is_empty()))
        .map(|p| match p.kind {
            PartKind::Pieces => ComboPart { kind: PartKind::Pieces, name: set_name(ctx, p), pieces: p.ticked.clone() },
            k => ComboPart::of(k, &p.name),
        })
        .collect()
}

/// The owner's pairs as one-click starts.
fn pair_rows(ctx: &Shared) -> Vec<ListRow> {
    ctx.store
        .borrow()
        .item_pairs()
        .unwrap_or_default()
        .into_iter()
        .map(|p| ListRow { id: p.id as i32, title: format!("{} + {}", p.lead, p.companion).into(), sub: p.note.into(), ..Default::default() })
        .collect()
}

fn range(low: Paise, high: Paise) -> String {
    let s = |p: Paise| fmt::money_short(p).to_string();
    if low == high { s(low) } else { format!("{}–{}", s(low), s(high).trim_start_matches('₹')) }
}

pub fn open(ctx: &Shared) {
    let ideas = ctx.store.borrow().combo_ideas().unwrap_or_default();
    PLAN.with(|p| *p.borrow_mut() = Plan { ideas, ..Default::default() });
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    p.set_cb_name("".into());
    p.set_cb_starts(display_date(today()).into());
    p.set_cb_ends(display_date(today() + time::Duration::days(13)).into());
    p.set_cb_price("".into());
    p.set_cb_stack(false);
    p.set_cb_error("".into());
    p.set_cb_note("".into());
    p.set_cb_set_note("".into());
    show(ctx);
    p.set_cb_open(true);
}

/// Shows the planner again after the dialog's fields were set from outside (Run again…).
pub fn refresh(ctx: &Shared) {
    show(ctx);
}

/// Shows the parts and everything the planner says about them at the price typed.
fn show(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let mut lines_total = 0;
    let (rows, parts, ideas, has_set) = PLAN.with(|x| {
        let x = x.borrow();
        let rows: Vec<ComboPartRow> = x
            .parts
            .iter()
            .map(|part| {
                let list = values(ctx, part.kind);
                let at = list.iter().position(|(id, v)| if part.kind == PartKind::Pieces { *id == part.product } else { *v == part.name }).map(|i| i as i32).unwrap_or(-1);
                let mut lines = Vec::new();
                if let Some(pid) = part.product.filter(|_| part.kind == PartKind::Pieces) {
                    let ticks: Vec<SizeTick> = sizes(ctx, pid).into_iter().enumerate().map(|(i, (id, label))| SizeTick { index: i as i32, label: label.into(), ticked: part.ticked.contains(&id) }).collect();
                    for chunk in ticks.chunks(6) {
                        lines.push(SizeLine { ticks: fmt::model(chunk.to_vec()) });
                    }
                }
                lines_total += lines.len() as i32;
                ComboPartRow {
                    kind: PartKind::OFFERED.iter().position(|a| *a == part.kind).unwrap_or(0) as i32,
                    value: at,
                    values: fmt::strings(list.into_iter().map(|(_, v)| v).collect::<Vec<String>>()),
                    lines: fmt::model(lines),
                }
            })
            .collect();
        (rows, chosen(ctx, &x), x.ideas.clone(), x.parts.iter().any(|p| p.kind == PartKind::Pieces))
    });
    p.set_cb_parts(fmt::model(rows));
    p.set_cb_size_lines(lines_total);
    p.set_cb_has_set(has_set);
    p.set_cb_pairs(fmt::model(pair_rows(ctx).into_iter().take(3).collect()));
    p.set_cb_ideas(fmt::model(
        ideas
            .iter()
            .enumerate()
            .map(|(i, idea)| ListRow { id: i as i32, title: parts_words(&idea.parts).into(), sub: idea.why.clone().into(), ..Default::default() })
            .collect(),
    ));
    // The name follows the parts until the owner types their own.
    let auto = parts_words(&parts);
    let typed = p.get_cb_name().to_string();
    let was = PLAN.with(|x| x.borrow().auto_name.clone());
    if typed.trim().is_empty() || typed == was {
        p.set_cb_name(auto.clone().into());
    }
    PLAN.with(|x| x.borrow_mut().auto_name = auto);

    let price = Paise::parse(p.get_cb_price().trim().replace(',', "").as_str()).unwrap_or(Paise::ZERO);
    let check = if parts.is_empty() { None } else { ctx.store.borrow().combo_check(&parts, price).ok() };
    let Some(c) = check else {
        for set in [Promo::set_cb_normal, Promo::set_cb_safe, Promo::set_cb_at, Promo::set_cb_suggested] {
            set(&p, "".into());
        }
        p.set_cb_facts(fmt::model(vec![]));
        p.set_cb_advice(fmt::model(vec![]));
        p.set_cb_can_approve(false);
        return;
    };
    show_check(&p, &c, parts.len(), price);
    PLAN.with(|x| x.borrow_mut().suggested = c.suggested);
    // Another sale on the same pieces and days (Promotion PRD §11.3): the combo's sets go first.
    if let (Ok(starts), Ok(ends)) = (parse_date(&p.get_cb_starts()), parse_date(&p.get_cb_ends())) {
        let t = SaleTerms { name: String::new(), starts, ends, off: SaleOff::Combo(price), scope: SaleScope::Combo(parts.clone()), stack: false, review: None, min_pieces: 1, min_spend: Paise::ZERO, plan: Default::default() };
        let clash = ctx.store.borrow().sale_overlaps(&t, None).unwrap_or_default();
        if parts.len() >= 2 && !clash.is_empty() {
            let mut rows: Vec<ListRow> = (0..p.get_cb_advice().row_count()).filter_map(|i| p.get_cb_advice().row_data(i)).collect();
            rows.push(ListRow { title: format!("{}: a complete set takes the combo price first; its pieces get no other sale.", crate::campaigns::clash_words(&clash)).into(), kind: "info".into(), ..Default::default() });
            p.set_cb_advice(fmt::model(rows));
        }
    }
}

fn show_check(p: &Promo, c: &ComboCheck, parts: usize, price: Paise) {
    p.set_cb_facts(fmt::model(
        c.parts
            .iter()
            .map(|f| {
                let stock = if f.in_stock == 0 { "none in stock".to_string() } else { format!("{} in stock", f.pieces) };
                ListRow {
                    id: -1,
                    title: f.name.clone().into(),
                    sub: format!("{} · {} sold in 90 days", stock, f.sold_90).into(),
                    a: if f.variants == 0 { "–".into() } else { format!("{} (usually {})", range(f.price_low, f.price_high), fmt::money_short(f.price_usual)).into() },
                    b: if f.cost_high.is_zero() { "not known".into() } else { range(f.cost_low, f.cost_high).into() },
                    c: if f.safe_high.is_zero() { "–".into() } else { fmt::money_short(f.safe_high) },
                    ..Default::default()
                }
            })
            .collect(),
    ));
    if parts < 2 {
        p.set_cb_normal("".into());
        p.set_cb_safe("".into());
        p.set_cb_at("".into());
        p.set_cb_suggested("".into());
        p.set_cb_advice(fmt::model(vec![ListRow { title: "Add another part: a combo has at least two.".into(), kind: "info".into(), ..Default::default() }]));
        p.set_cb_can_approve(false);
        return;
    }
    p.set_cb_normal(format!("One of each bought separately: {} (usually {}).", range(c.normal_low, c.normal_high), fmt::money_short(c.normal_usual)).into());
    p.set_cb_safe(
        if c.safe_any.is_zero() {
            "No cost is known yet, so the safe price cannot be worked out.".to_string()
        } else {
            format!("Lowest safe combo price: {} for any choice ({} for the usual pieces). {} sets in stock.", fmt::money_short(c.safe_any), fmt::money_short(c.safe_usual), c.sets_in_stock)
        }
        .into(),
    );
    p.set_cb_suggested(if c.suggested.is_zero() || c.suggested == price { "".into() } else { format!("suggested {}", fmt::money_short(c.suggested)).into() });
    p.set_cb_at(if price.is_zero() {
        "".into()
    } else {
        let margin = match (c.margin_low_bps, c.margin_high_bps) {
            (Some(lo), Some(hi)) if lo == hi => format!("{}%", (lo + 50).div_euclid(100)),
            (Some(lo), Some(hi)) => format!("{}% to {}%", (lo + 50).div_euclid(100), (hi + 50).div_euclid(100)),
            _ => "not known".into(),
        };
        let save = if c.save_high.0 <= 0 { "nothing".to_string() } else { range(c.save_low.max(Paise::ZERO), c.save_high) };
        format!("At {}: the customer saves {save}; your margin is {margin} before GST.", fmt::money_short(price)).into()
    });
    p.set_cb_advice(fmt::model(c.advice.iter().map(|(k, w)| ListRow { title: w.clone().into(), kind: k.clone().into(), ..Default::default() }).collect()));
    p.set_cb_can_approve(!price.is_zero() && c.can_approve());
}

/// The combo as typed in the dialog, or what to correct.
pub(crate) fn terms(ctx: &Shared, p: &Promo) -> Result<SaleTerms, String> {
    let parts = PLAN.with(|x| chosen(ctx, &x.borrow()));
    let (starts, ends) = match (parse_date(&p.get_cb_starts()), parse_date(&p.get_cb_ends())) {
        (Ok(a), Ok(b)) => (a, b),
        _ => return Err("Type the first and last days like 21-11-2026".into()),
    };
    let price = match Paise::parse(p.get_cb_price().trim().replace(',', "").as_str()) {
        Ok(x) if x.0 > 0 => x,
        _ => return Err("Type the combo price".into()),
    };
    let plan = retail_store::campaigns::SalePlan { note: p.get_cb_set_note().trim().to_string(), ..Default::default() };
    Ok(SaleTerms { name: p.get_cb_name().trim().to_string(), starts, ends, off: SaleOff::Combo(price), scope: SaleScope::Combo(parts), stack: p.get_cb_stack(), review: None, min_pieces: 1, min_spend: Paise::ZERO, plan })
}

fn approve(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let Some(owner) = ctx.user().filter(|u| u.is_owner()) else { return p.set_cb_error("Only the owner can approve a combo".into()) };
    let t = match terms(ctx, &p) {
        Ok(t) => t,
        Err(e) => return p.set_cb_error(e.into()),
    };
    let r = ctx.store.borrow_mut().approve_sale(&owner, &t);
    match r {
        Ok(id) => {
            p.set_cb_open(false);
            let words = ctx.store.borrow().sale_campaign(id).map(|c| c.words).unwrap_or_default();
            ctx.toast(format!("{} approved: {words}.", t.name), "success");
            crate::campaigns::refresh(ctx);
        }
        Err(e) => p.set_cb_error(e.to_string().into()),
    }
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let c = ctx.clone();
    p.on_plan_combo(move || open(&c));
    let c = ctx.clone();
    p.on_cb_add_part(move || {
        PLAN.with(|x| {
            let mut x = x.borrow_mut();
            if x.parts.len() < 4 {
                x.parts.push(PlanPart::default());
            }
        });
        show(&c);
    });
    let c = ctx.clone();
    p.on_cb_remove_part(move |i| {
        PLAN.with(|x| {
            let mut x = x.borrow_mut();
            if (i as usize) < x.parts.len() {
                x.parts.remove(i as usize);
            }
        });
        show(&c);
    });
    let c = ctx.clone();
    p.on_cb_part_kind(move |i, k| {
        let kind = PartKind::OFFERED.get(k.max(0) as usize).copied().unwrap_or(PartKind::Item);
        PLAN.with(|x| {
            if let Some(part) = x.borrow_mut().parts.get_mut(i as usize) {
                *part = PlanPart { kind, ..Default::default() };
            }
        });
        show(&c);
    });
    let c = ctx.clone();
    p.on_cb_part_value(move |i, v| {
        let kind = PLAN.with(|x| x.borrow().parts.get(i as usize).map(|p| p.kind));
        if let Some(kind) = kind {
            let (product, name) = values(&c, kind).get(v.max(0) as usize).cloned().unwrap_or_default();
            // A set starts with every size of the product ticked; the owner unticks the rest.
            let ticked = product.map(|pid| sizes(&c, pid).into_iter().map(|(id, _)| id).collect()).unwrap_or_default();
            PLAN.with(|x| {
                if let Some(part) = x.borrow_mut().parts.get_mut(i as usize) {
                    *part = PlanPart { kind, name, product, ticked };
                }
            });
        }
        show(&c);
    });
    let c = ctx.clone();
    p.on_cb_size_toggle(move |i, k| {
        let product = PLAN.with(|x| x.borrow().parts.get(i as usize).and_then(|p| p.product));
        if let Some((id, _)) = product.and_then(|pid| sizes(&c, pid).get(k.max(0) as usize).cloned()) {
            PLAN.with(|x| {
                if let Some(part) = x.borrow_mut().parts.get_mut(i as usize) {
                    if let Some(at) = part.ticked.iter().position(|t| *t == id) {
                        part.ticked.remove(at);
                    } else {
                        part.ticked.push(id);
                    }
                }
            });
        }
        show(&c);
    });
    let c = ctx.clone();
    p.on_cb_changed(move || show(&c));
    let c = ctx.clone();
    p.on_cb_use_suggested(move || {
        let s = PLAN.with(|x| x.borrow().suggested);
        c.ui().global::<Promo>().set_cb_price(s.to_plain().trim_end_matches(".00").to_string().into());
        show(&c);
    });
    let c = ctx.clone();
    p.on_cb_use_idea(move |i| {
        PLAN.with(|x| {
            let mut x = x.borrow_mut();
            if let Some(idea) = x.ideas.get(i.max(0) as usize).cloned() {
                x.parts = idea.parts.into_iter().map(|p| PlanPart::of(p.kind, &p.name)).collect();
            }
        });
        show(&c);
    });
    let c = ctx.clone();
    p.on_cb_approve(move || approve(&c));
    let c = ctx.clone();
    p.on_cb_use_pair(move |id| use_pair(&c, id as i64));
    let c = ctx.clone();
    p.on_open_pairs(move || open_pairs(&c));
    let c = ctx.clone();
    p.on_pr_add(move || {
        let ui = c.ui();
        let p = ui.global::<Promo>();
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return p.set_pr_error("Only the owner can change the items that go together".into()) };
        let items = item_names(&c);
        let pick = |i: i32| items.get(i.max(0) as usize).cloned().unwrap_or_default();
        let r = c.store.borrow_mut().add_item_pair(&owner, &pick(p.get_pr_lead()), &pick(p.get_pr_companion()), &p.get_pr_note());
        match r {
            Ok(_) => {
                p.set_pr_lead(-1);
                p.set_pr_companion(-1);
                p.set_pr_note("".into());
                show_pairs(&c);
            }
            Err(e) => p.set_pr_error(e.to_string().into()),
        }
    });
    let c = ctx.clone();
    p.on_pr_remove(move |id| {
        let Some(owner) = c.user().filter(|u| u.is_owner()) else { return };
        if let Err(e) = c.store.borrow_mut().remove_item_pair(&owner, id as i64) {
            c.ui().global::<Promo>().set_pr_error(e.to_string().into());
        }
        show_pairs(&c);
    });
}

fn item_names(ctx: &Shared) -> Vec<String> {
    values(ctx, PartKind::Item).into_iter().map(|(_, n)| n).collect()
}

fn show_pairs(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    p.set_pr_rows(fmt::model(pair_rows(ctx)));
    p.set_pr_items(fmt::strings(item_names(ctx)));
    p.set_pr_error("".into());
    if p.get_cb_open() {
        show(ctx);
    }
}

/// Opens Items that go together.
pub fn open_pairs(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    p.set_pr_lead(-1);
    p.set_pr_companion(-1);
    p.set_pr_note("".into());
    show_pairs(ctx);
    p.set_pr_open(true);
}

/// Starts Plan a combo from one of the owner's pairs (opening it if needed).
fn use_pair(ctx: &Shared, id: i64) {
    let Some(pair) = ctx.store.borrow().item_pairs().unwrap_or_default().into_iter().find(|p| p.id == id) else { return };
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    p.set_pr_open(false);
    if !p.get_cb_open() {
        open(ctx);
    }
    PLAN.with(|x| x.borrow_mut().parts = vec![PlanPart::of(PartKind::Item, &pair.lead), PlanPart::of(PartKind::Item, &pair.companion)]);
    show(ctx);
}

/// For the self-test and demo: plans a combo of `parts` at `price` without clicking.
pub fn plan(ctx: &Shared, parts: &[(PartKind, &str)], price: &str) {
    open(ctx);
    PLAN.with(|x| x.borrow_mut().parts = parts.iter().map(|(k, n)| PlanPart::of(*k, n)).collect());
    ctx.ui().global::<Promo>().set_cb_price(price.into());
    show(ctx);
}

/// Plans a combo of `parts` (from an earlier combo: Run again…), a set's sizes ticked as they were.
pub fn plan_parts(ctx: &Shared, parts: &[ComboPart], price: &str) {
    open(ctx);
    let plan: Vec<PlanPart> = parts
        .iter()
        .map(|part| match part.kind {
            PartKind::Pieces => {
                let product = part.pieces.first().and_then(|v| ctx.store.borrow().variant(*v).ok()).map(|v| (v.product_id, v.product_name));
                match product {
                    Some((pid, name)) => PlanPart { kind: PartKind::Pieces, name, product: Some(pid), ticked: part.pieces.clone() },
                    None => PlanPart { kind: PartKind::Pieces, ..Default::default() },
                }
            }
            k => PlanPart::of(k, &part.name),
        })
        .collect();
    PLAN.with(|x| x.borrow_mut().parts = plan);
    ctx.ui().global::<Promo>().set_cb_price(price.into());
    show(ctx);
}

/// For the self-test and demo: a set of chosen sizes of `product` (those whose labels are in
/// `keep`) with `others`, at `price`.
pub fn plan_set(ctx: &Shared, product: i64, keep: &[&str], others: &[(PartKind, &str)], price: &str) {
    open(ctx);
    let name = ctx.store.borrow().product_summary(product).ok().flatten().map(|p| p.name).unwrap_or_default();
    let ticked = sizes(ctx, product).into_iter().filter(|(_, l)| keep.iter().any(|k| l == k)).map(|(id, _)| id).collect();
    let mut parts = vec![PlanPart { kind: PartKind::Pieces, name, product: Some(product), ticked }];
    parts.extend(others.iter().map(|(k, n)| PlanPart::of(*k, n)));
    PLAN.with(|x| x.borrow_mut().parts = parts);
    ctx.ui().global::<Promo>().set_cb_price(price.into());
    show(ctx);
}
