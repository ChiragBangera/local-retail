//! Stock count: the owner scans items, types what is really on the shelf, and the app posts
//! one stock correction (PRD §9.4, §10.1). The screen only shows consequences; the store
//! command does the stock, accounting, and audit work.

use std::cell::RefCell;
use std::rc::Rc;

use retail_domain::{Paise, Qty};
use retail_store::adjust::{AdjustReason, AdjustResult, CountLine};
use retail_store::catalog::VariantInfo;
use slint::{ComponentHandle, Model, VecModel};

use crate::{Count, CountRow, SearchRow, Shared, fmt};

const REASONS: [AdjustReason; 3] = [AdjustReason::Count, AdjustReason::Lost, AdjustReason::Damaged];

struct Item {
    variant_id: i64,
    name: String,
    detail: String,
    /// The app's stock when the item was added; the store refuses the correction if it
    /// changed in the meantime.
    expected: Qty,
    unit_cost: Paise,
    counted: String,
}

impl Item {
    fn from_variant(v: &VariantInfo) -> Item {
        let detail = [v.size.clone(), v.color.clone(), v.sku.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
        Item { variant_id: v.variant_id, name: v.product_name.clone(), detail, expected: v.on_hand, unit_cost: v.unit_cost, counted: v.on_hand.max(Qty::ZERO).to_string() }
    }

    fn change(&self) -> Option<Qty> {
        Qty::parse(&self.counted).ok().filter(|q| q.0 >= 0).map(|q| q - self.expected)
    }
}

#[derive(Default)]
struct State {
    items: Vec<Item>,
    model: Rc<VecModel<CountRow>>,
}

type St = Rc<RefCell<State>>;

fn row(i: usize, it: &Item) -> CountRow {
    let (kind, change, value) = match it.change() {
        None => ("bad", "Check number".to_string(), String::new()),
        Some(d) if d.is_zero() => ("same", "Same".to_string(), "–".to_string()),
        Some(d) if d.is_positive() => ("up", format!("{d} more"), format!("+{}", d.times(it.unit_cost).format_inr())),
        Some(d) => ("down", format!("{} fewer", -d), format!("−{}", (-d).times(it.unit_cost).format_inr())),
    };
    CountRow {
        index: i as i32,
        name: it.name.clone().into(),
        detail: it.detail.clone().into(),
        expected: it.expected.to_string().into(),
        counted: it.counted.clone().into(),
        kind: kind.into(),
        change: change.into(),
        value: value.into(),
    }
}

/// Rebuilds the rows (after add/remove) or updates them in place (while typing, so the
/// count field keeps its cursor), then the summary and whether saving is possible.
fn refresh(ctx: &Shared, st: &State, rebuild: bool) {
    let ui = ctx.ui();
    let c = ui.global::<Count>();
    if rebuild {
        st.model.set_vec(st.items.iter().enumerate().map(|(i, it)| row(i, it)).collect::<Vec<_>>());
        c.set_lines(st.model.clone().into());
    } else {
        for (i, it) in st.items.iter().enumerate() {
            let new = row(i, it);
            if st.model.row_data(i).is_some_and(|old| old != new) {
                st.model.set_row_data(i, new);
            }
        }
    }
    let reason = REASONS[c.get_reason().clamp(0, 2) as usize];
    let (summary, ok) = summary(&st.items, reason);
    c.set_summary(summary.into());
    c.set_can_save(ok);
}

fn summary(items: &[Item], reason: AdjustReason) -> (String, bool) {
    if items.is_empty() {
        return (String::new(), false);
    }
    if let Some(bad) = items.iter().find(|it| it.change().is_none()) {
        return (format!("Type how many {} are on the shelf, for example 4 or 2.5.", bad.name), false);
    }
    let (mut down, mut up, mut value) = (Qty::ZERO, Qty::ZERO, Paise::ZERO);
    for it in items {
        let d = it.change().unwrap_or_default();
        if d.is_positive() {
            up += d;
        } else {
            down += -d;
        }
        value += d.times(it.unit_cost);
    }
    if down.is_zero() && up.is_zero() {
        return ("Every count matches the app. Change the number where the shelf is different.".into(), false);
    }
    if reason != AdjustReason::Count && up.is_positive() {
        return ("Lost or damaged items can only go down. Choose Shelf count for items that were found.".into(), false);
    }
    let mut parts = vec![];
    if down.is_positive() {
        parts.push(format!("{down} fewer"));
    }
    if up.is_positive() {
        parts.push(format!("{up} more"));
    }
    let effect = if value.is_negative() {
        format!("stock value goes down by {}", (-value).format_inr())
    } else if value.is_zero() {
        "stock value stays the same".to_string()
    } else {
        format!("stock value goes up by {}", value.format_inr())
    };
    (format!("{}: {effect} at cost.", parts.join(", ")), true)
}

pub(crate) fn result_text(r: &AdjustResult, reason: AdjustReason) -> String {
    let mut s = format!("{} ({}).", r.number, reason.label());
    if r.qty_down.is_positive() {
        s.push_str(&format!(" {} fewer, worth {} at cost.", r.qty_down, r.value_down.format_inr()));
    }
    if r.qty_up.is_positive() {
        s.push_str(&format!(" {} more found, worth {}.", r.qty_up, r.value_up.format_inr()));
    }
    if !r.itc_to_reverse.is_zero() {
        s.push_str(&format!(" Purchase GST on the missing items to check with your accountant: {}.", r.itc_to_reverse.format_inr()));
    }
    s
}

fn add(ctx: &Shared, st: &St, v: &VariantInfo) {
    let ui = ctx.ui();
    let c = ui.global::<Count>();
    c.set_search("".into());
    c.set_results(fmt::model(vec![]));
    c.set_result("".into());
    c.set_error("".into());
    if st.borrow().items.iter().any(|it| it.variant_id == v.variant_id) {
        ctx.toast(format!("{} is already in the list", v.display_name()), "info");
        return;
    }
    st.borrow_mut().items.push(Item::from_variant(v));
    refresh(ctx, &st.borrow(), true);
}

pub fn wire(ctx: &Shared) {
    let st: St = Rc::new(RefCell::new(State::default()));
    let s2 = st.clone();
    let full = crate::full_count::wire(ctx);
    // Counted items stay in the list when the owner looks at another screen, and an open
    // section or whole-shop count opens straight away.
    ctx.on_page("stock-count", move |c| {
        let ui = c.ui();
        let count = ui.global::<Count>();
        count.set_result("".into());
        count.set_error("".into());
        refresh(c, &s2.borrow(), true);
        crate::full_count::open(c, &full);
    });

    let ui = ctx.ui();
    let c = ui.global::<Count>();

    let cx = ctx.clone();
    c.on_search_changed(move |t| {
        let store = cx.store.borrow();
        let found = match store.find_by_code(&t).ok().flatten() {
            Some(v) => vec![v],
            None if t.trim().chars().count() >= 2 => store.search_variants(&t, 60).unwrap_or_default(),
            None => vec![],
        };
        cx.ui().global::<Count>().set_results(fmt::model(
            found
                .iter()
                .map(|v| SearchRow {
                    id: v.variant_id as i32,
                    name: v.product_name.clone().into(),
                    detail: [v.size.clone(), v.color.clone(), v.sku.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ").into(),
                    stock: v.on_hand.to_string().into(),
                    price: fmt::money_short(v.price),
                    low: false,
                })
                .collect(),
        ));
    });

    // Enter in the search field: a scanned tag adds its item straight away; typed text adds
    // an item only when exactly one matches, so the wrong item is never picked.
    let (cx, s) = (ctx.clone(), st.clone());
    c.on_scan(move |t| {
        let text = t.trim();
        if text.is_empty() {
            return;
        }
        let found = {
            let store = cx.store.borrow();
            match store.find_by_code(text).ok().flatten() {
                Some(v) => vec![v],
                None => store.search_variants(text, 2).unwrap_or_default(),
            }
        };
        match found.as_slice() {
            [v] => add(&cx, &s, v),
            [] => cx.ui().global::<Count>().set_error(format!("No item matches \"{text}\". Check the tag, or search by name.").into()),
            _ => cx.ui().global::<Count>().set_error("Several items match. Click the right one below, or type more of the name.".into()),
        }
    });

    let (cx, s) = (ctx.clone(), st.clone());
    c.on_add(move |vid| {
        let Ok(v) = cx.store.borrow().variant(vid as i64) else { return };
        add(&cx, &s, &v);
    });

    let (cx, s) = (ctx.clone(), st.clone());
    c.on_edit(move |i, text| {
        if let Some(it) = s.borrow_mut().items.get_mut(i as usize) {
            it.counted = text.to_string();
        }
        cx.ui().global::<Count>().set_result("".into());
        refresh(&cx, &s.borrow(), false);
    });

    let (cx, s) = (ctx.clone(), st.clone());
    c.on_remove(move |i| {
        {
            let mut st = s.borrow_mut();
            if (i as usize) < st.items.len() {
                st.items.remove(i as usize);
            }
        }
        refresh(&cx, &s.borrow(), true);
    });

    let (cx, s) = (ctx.clone(), st.clone());
    c.on_reason_changed(move || refresh(&cx, &s.borrow(), false));

    let (cx, s) = (ctx.clone(), st);
    c.on_save(move || {
        let ui = cx.ui();
        let c = ui.global::<Count>();
        let reason = REASONS[c.get_reason().clamp(0, 2) as usize];
        let lines: Option<Vec<CountLine>> = s
            .borrow()
            .items
            .iter()
            .map(|it| Some(CountLine { variant_id: it.variant_id, expected: it.expected, counted: it.expected + it.change()? }))
            .collect();
        let Some(lines) = lines else { return };
        let user = cx.actor();
        let res = cx.store.borrow_mut().post_stock_adjustment(&user, &lines, reason, &c.get_note());
        match res {
            Ok(r) => {
                s.borrow_mut().items.clear();
                c.set_note("".into());
                c.set_error("".into());
                refresh(&cx, &s.borrow(), true);
                c.set_result(result_text(&r, reason).into());
            }
            Err(e) => {
                // The app's figures may be out of date (a bill was made while counting):
                // show the current ones so the owner can count those items again.
                {
                    let store = cx.store.borrow();
                    for it in s.borrow_mut().items.iter_mut() {
                        if let Ok(v) = store.variant(it.variant_id) {
                            it.expected = v.on_hand;
                            it.unit_cost = v.unit_cost;
                        }
                    }
                }
                refresh(&cx, &s.borrow(), true);
                c.set_error(e.to_string().into());
            }
        }
    });
}
