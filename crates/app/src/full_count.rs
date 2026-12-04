//! Stock count of one item (every Saree) or the whole shop (PRD §10.5): the screen shows the list the app
//! expects, takes scans and typed counts, and reviews what one correction will do. The store
//! keeps the count, so it survives the app closing, and does all the stock and accounting.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use retail_domain::{Paise, Qty};
use retail_store::full_count::{CountItem, CountScope, CountState, FullCount, FullCountResult, ScopeChoice, items};
use slint::{ComponentHandle, Model, VecModel};

use crate::{Count, FullRow, Shared, fmt};

/// The Show switch.
const TO_COUNT: i32 = 0;
const DIFFERENT: i32 = 1;

#[derive(Default)]
pub struct State {
    count: Option<FullCount>,
    scopes: Vec<ScopeChoice>,
    /// What was typed on a row that is not a count yet ("2." or "abc"), by item.
    typing: HashMap<i64, String>,
    /// Words typed in the scan field to find items on the list.
    filter: String,
    /// The items on screen, in order, so typing updates rows in place.
    shown: Vec<i64>,
    model: Rc<VecModel<FullRow>>,
}

pub type St = Rc<RefCell<State>>;

fn qty_text(q: Qty, metres: bool) -> String {
    if metres { format!("{q} m") } else { q.to_string() }
}

fn detail(it: &CountItem, whole_shop: bool) -> String {
    let mut parts: Vec<String> = [it.size.clone(), it.color.clone(), it.sku.clone()].into_iter().filter(|x| !x.is_empty()).collect();
    if whole_shop {
        parts.insert(0, CountScope::Item(it.item.clone()).title());
    }
    parts.join(" · ")
}

fn row(it: &CountItem, typing: Option<&String>, whole_shop: bool) -> FullRow {
    let m = it.by_metre();
    let (kind, change, value, note, counted) = match (typing, it.state, it.change()) {
        (Some(t), _, _) => ("bad", "Check number".to_string(), String::new(), "Type a number, for example 4 or 2.5".to_string(), t.clone()),
        (None, CountState::Changed, _) => (
            "again",
            "Count again".to_string(),
            String::new(),
            format!("You counted {}, then a bill, return, or vendor bill changed the app's stock", qty_text(it.counted.unwrap_or_default(), m)),
            String::new(),
        ),
        (None, CountState::NotCounted, _) => {
            let note = if it.on_hand.0 < 0 { "Below zero in the app".to_string() } else { String::new() };
            ("not", "Not counted".to_string(), String::new(), note, String::new())
        }
        (None, CountState::Counted, Some(d)) if d.is_zero() => ("same", "Same".to_string(), "–".to_string(), String::new(), it.counted.unwrap_or_default().to_string()),
        (None, CountState::Counted, Some(d)) if d.is_positive() => (
            "up",
            format!("{} more", qty_text(d, m)),
            format!("+{}", d.times(it.unit_cost).format_inr()),
            if it.unit_cost.is_zero() { "No cost price yet, so found pieces cannot be valued".to_string() } else { String::new() },
            it.counted.unwrap_or_default().to_string(),
        ),
        (None, CountState::Counted, Some(d)) => (
            "down",
            format!("{} {}", qty_text(-d, m), if m { "less" } else { "fewer" }),
            format!("−{}", (-d).times(it.unit_cost).format_inr()),
            String::new(),
            it.counted.unwrap_or_default().to_string(),
        ),
        (None, CountState::Counted, None) => ("same", "Same".to_string(), String::new(), String::new(), String::new()),
    };
    FullRow {
        id: it.variant_id as i32,
        name: it.product_name.clone().into(),
        detail: detail(it, whole_shop).into(),
        note: note.into(),
        expected: qty_text(it.on_hand, m).into(),
        counted: counted.into(),
        kind: kind.into(),
        change: change.into(),
        value: value.into(),
    }
}

fn matches(it: &CountItem, filter: &str) -> bool {
    let hay = format!("{} {} {} {} {}", it.product_name, it.size, it.color, it.sku, it.item).to_lowercase();
    filter.split_whitespace().all(|w| hay.contains(&w.to_lowercase()))
}

fn is_different(it: &CountItem, st: &State) -> bool {
    st.typing.contains_key(&it.variant_id) || it.change().is_some_and(|d| !d.is_zero())
}

/// Loads the open count and the start choices again, then redraws. `rebuild` re-filters the
/// rows; without it, rows on screen are updated in place so a count field keeps its cursor.
fn refresh(ctx: &Shared, st: &mut State, rebuild: bool) {
    let (count, scopes) = {
        let store = ctx.store.borrow();
        (store.open_full_count(), store.count_scopes())
    };
    st.count = count.unwrap_or_else(|e| {
        ctx.error(&e);
        None
    });
    st.scopes = scopes.unwrap_or_default();
    let ui = ctx.ui();
    let c = ui.global::<Count>();
    c.set_f_scopes(fmt::model(
        st.scopes.iter().map(|s| format!("{} · {}, {} at cost", s.scope.title(), items(s.items), s.value.format_inr()).into()).collect(),
    ));
    if c.get_f_scope() >= st.scopes.len() as i32 {
        c.set_f_scope(0);
    }
    let Some(count) = &st.count else {
        c.set_f_open(false);
        st.shown.clear();
        st.model.set_vec(vec![]);
        return;
    };
    c.set_f_open(true);
    let whole_shop = count.scope == CountScope::Shop;
    let review = count.review(None);
    c.set_f_title(format!("Counting {}", count.scope.phrase()).into());
    let at = &count.started_at;
    c.set_f_sub(
        format!(
            "Started {} at {}{} · {} of {} counted",
            fmt::date_text(at.get(..10).unwrap_or("")),
            at.get(11..16).unwrap_or(""),
            if count.started_by.is_empty() { String::new() } else { format!(" by {}", count.started_by) },
            review.counted,
            items(review.items)
        )
        .into(),
    );
    let to_count = count.items.iter().filter(|it| it.state != CountState::Counted).count();
    let different = count.items.iter().filter(|it| is_different(it, st)).count();
    c.set_f_views(fmt::model(vec![format!("To count ({to_count})").into(), format!("Different ({different})").into(), format!("All ({})", count.items.len()).into()]));
    c.set_f_summary(summary(count, st).into());

    if rebuild {
        let view = c.get_f_view();
        let mut list: Vec<&CountItem> = count
            .items
            .iter()
            .filter(|it| match view {
                TO_COUNT => it.state != CountState::Counted || st.typing.contains_key(&it.variant_id),
                DIFFERENT => is_different(it, st),
                _ => true,
            })
            .filter(|it| st.filter.is_empty() || matches(it, &st.filter))
            .collect();
        // Items to count again first: they were counted once and need another look.
        if view == TO_COUNT {
            list.sort_by_key(|it| it.state != CountState::Changed);
        }
        st.shown = list.iter().map(|it| it.variant_id).collect();
        st.model.set_vec(list.iter().map(|it| row(it, st.typing.get(&it.variant_id), whole_shop)).collect::<Vec<_>>());
        c.set_f_rows(st.model.clone().into());
        let (title, text) = match (view, st.filter.is_empty()) {
            (_, false) => ("Nothing here matches".to_string(), "Try another word, or show all items.".to_string()),
            (TO_COUNT, _) => ("Everything is counted".to_string(), "Review the count, then correct stock.".to_string()),
            (DIFFERENT, _) => ("No differences yet".to_string(), "Every count so far matches the app.".to_string()),
            _ => ("Nothing on the list".to_string(), String::new()),
        };
        c.set_f_empty_title(title.into());
        c.set_f_empty(text.into());
        c.set_f_filter(if st.filter.is_empty() { "".into() } else { format!("Showing items matching \"{}\"", st.filter).into() });
    } else {
        let by_id: HashMap<i64, &CountItem> = count.items.iter().map(|it| (it.variant_id, it)).collect();
        for (i, id) in st.shown.iter().enumerate() {
            let Some(it) = by_id.get(id) else { continue };
            let new = row(it, st.typing.get(id), whole_shop);
            if st.model.row_data(i).is_some_and(|old| old != new) {
                st.model.set_row_data(i, new);
            }
        }
    }
}

fn summary(count: &FullCount, st: &State) -> String {
    let r = count.review(None);
    if r.counted == 0 && r.count_again.is_empty() {
        return format!("Nothing counted yet. {} on the list.", items(r.items));
    }
    let mut s = format!("{} of {} counted.", r.counted, items(r.items));
    if r.fewer == 0 && r.more == 0 {
        s.push_str(" Every count so far matches the app.");
    } else {
        let mut parts = vec![];
        if r.fewer > 0 {
            parts.push(format!("{} with fewer", items(r.fewer)));
        }
        if r.more > 0 {
            parts.push(format!("{} with more", items(r.more)));
        }
        s.push_str(&format!(" So far {}: stock value {}.", parts.join(" and "), value_change(r.value_up - r.value_down)));
    }
    if !r.count_again.is_empty() {
        s.push_str(&format!(" {} to count again.", items(r.count_again.len())));
    }
    if !st.typing.is_empty() {
        s.push_str(" Check the numbers marked on the list.");
    }
    s
}

fn value_change(v: Paise) -> String {
    if v.is_negative() {
        format!("goes down by {} at cost", (-v).format_inr())
    } else if v.is_zero() {
        "stays the same".into()
    } else {
        format!("goes up by {} at cost", v.format_inr())
    }
}

fn message(ctx: &Shared, text: impl Into<String>, kind: &str) {
    let ui = ctx.ui();
    let c = ui.global::<Count>();
    c.set_f_msg(text.into().into());
    c.set_f_msg_kind(kind.into());
}

fn missing_choice(c: &Count) -> Option<bool> {
    match c.get_fr_missing() {
        0 => Some(true),
        1 => Some(false),
        _ => None,
    }
}

/// Fills the review dialog for the owner's current choice about items not counted.
fn review_texts(ctx: &Shared, st: &State) {
    let Some(count) = &st.count else { return };
    let ui = ctx.ui();
    let c = ui.global::<Count>();
    let missing = missing_choice(&c);
    let r = count.review(missing);
    let phrase = count.scope.phrase();
    c.set_fr_title(if r.changes_stock() || missing.is_none() && r.not_counted > 0 { format!("Correct stock from the count of {phrase}?") } else { format!("Finish the count of {phrase}?") }.into());
    let missing_value = if r.missing > 0 { r.not_counted_value } else { Paise::ZERO };
    let (fewer, down) = (r.fewer - r.missing, r.value_down - missing_value);
    let matched = r.counted - fewer - r.more;
    let mut lines = vec![format!("You counted {} of {}.", r.counted, items(r.items))];
    if fewer > 0 {
        lines.push(format!("{} with fewer on the shelf than the app says: {} at cost.", items(fewer), down.format_inr()));
    }
    if r.more > 0 {
        lines.push(format!("{} with more on the shelf: {} at cost.", items(r.more), r.value_up.format_inr()));
    }
    if matched > 0 {
        lines.push(format!("{} {} the app.", items(matched), if matched == 1 { "matches" } else { "match" }));
    }
    if r.below_zero > 0 {
        lines.push(format!("{} below zero in the app {} not counted and {} as {} {}.", items(r.below_zero), if r.below_zero == 1 { "was" } else { "were" }, if r.below_zero == 1 { "stays" } else { "stay" }, if r.below_zero == 1 { "it" } else { "they" }, if r.below_zero == 1 { "is" } else { "are" }));
    }
    c.set_fr_text(lines.join("\n").into());
    c.set_fr_ask(r.not_counted > 0);
    c.set_fr_ask_label(format!("{} on the list {} not counted, worth {} at cost. What should happen to {}?", items(r.not_counted), if r.not_counted == 1 { "was" } else { "were" }, r.not_counted_value.format_inr(), if r.not_counted == 1 { "it" } else { "them" }).into());
    let effect = if r.changes_stock() {
        let mut parts = vec![];
        if r.qty_down.is_positive() {
            parts.push(format!("{} fewer", r.qty_down));
        }
        if r.qty_up.is_positive() {
            parts.push(format!("{} more", r.qty_up));
        }
        format!("One stock correction (Shelf count) goes in: {}. Stock value {}.", parts.join(", "), value_change(r.value_up - r.value_down))
    } else if r.not_counted == 0 || missing.is_some() {
        "Every count matches the app. Finishing closes the count; stock does not change.".to_string()
    } else {
        String::new()
    };
    c.set_fr_effect(effect.into());
    c.set_fr_error(r.blocker(true).unwrap_or_default().into());
    c.set_fr_can_post(r.blocker(missing.is_some()).is_none());
    c.set_fr_button(if r.changes_stock() || missing.is_none() && r.not_counted > 0 { "Correct stock" } else { "Finish count" }.into());
}

fn result_text(r: &FullCountResult) -> (String, String) {
    let phrase = r.scope.phrase();
    let mut text = format!("Count of {phrase}: {} of {} counted.", r.counted, items(r.items));
    if r.missing > 0 {
        text.push_str(&format!(" {} not counted went to zero as missing.", items(r.missing)));
    }
    if r.left > 0 {
        text.push_str(&format!(" {} not counted {} left as {} {}.", items(r.left), if r.left == 1 { "was" } else { "were" }, if r.left == 1 { "it" } else { "they" }, if r.left == 1 { "was" } else { "were" }));
    }
    match &r.adjustment {
        Some(a) => {
            text.push(' ');
            text.push_str(&crate::count::result_text(a, retail_store::adjust::AdjustReason::Count));
            ("Stock corrected".into(), text)
        }
        None => {
            text.push_str(" Everything counted matched the app, so stock did not change.");
            ("Count finished".into(), text)
        }
    }
}

/// Runs when the Stock count page opens: an open count shows straight away.
pub fn open(ctx: &Shared, st: &St) {
    let mut s = st.borrow_mut();
    refresh(ctx, &mut s, true);
    let ui = ctx.ui();
    let c = ui.global::<Count>();
    c.set_f_result("".into());
    c.set_f_start_error("".into());
    if s.count.is_some() {
        c.set_mode(1);
        if c.get_f_msg().is_empty() {
            message(ctx, "Scan the next piece, or type how many on an item's row.", "info");
        }
    }
}

pub fn wire(ctx: &Shared) -> St {
    let st: St = Rc::new(RefCell::new(State::default()));
    let ui = ctx.ui();
    let c = ui.global::<Count>();

    let (cx, s) = (ctx.clone(), st.clone());
    c.on_mode_changed(move || {
        refresh(&cx, &mut s.borrow_mut(), true);
    });

    let (cx, s) = (ctx.clone(), st.clone());
    c.on_f_start(move || {
        let ui = cx.ui();
        let c = ui.global::<Count>();
        let Some(scope) = s.borrow().scopes.get(c.get_f_scope() as usize).map(|x| x.scope.clone()) else { return };
        let res = cx.store.borrow_mut().start_full_count(&cx.actor(), &scope);
        match res {
            Ok(count) => {
                c.set_f_start_error("".into());
                c.set_f_result("".into());
                c.set_f_view(TO_COUNT);
                c.set_f_search("".into());
                {
                    let mut st = s.borrow_mut();
                    st.typing.clear();
                    st.filter.clear();
                }
                message(&cx, format!("{} on the list. Scan the first piece, or type how many on an item's row.", items(count.items.len())), "info");
                refresh(&cx, &mut s.borrow_mut(), true);
            }
            Err(e) => c.set_f_start_error(e.to_string().into()),
        }
    });

    // Enter in the scan field: a tag counts one piece; words find items on the list.
    let (cx, s) = (ctx.clone(), st.clone());
    c.on_f_scan(move |t| {
        let text = t.trim().to_string();
        let ui = cx.ui();
        let c = ui.global::<Count>();
        c.set_f_search("".into());
        let Some(id) = s.borrow().count.as_ref().map(|c| c.id) else { return };
        if text.is_empty() {
            return;
        }
        let code = cx.store.borrow().find_by_code(&text).ok().flatten();
        match code {
            Some(v) => {
                let res = cx.store.borrow_mut().count_piece(&cx.actor(), id, v.variant_id);
                match res {
                    Ok(it) => {
                        let m = it.by_metre();
                        message(&cx, format!("{}: {} counted, the app says {}.", it.display_name(), qty_text(it.counted.unwrap_or_default(), m), qty_text(it.on_hand, m)), "success");
                    }
                    Err(e) => {
                        // Goods by the metre are typed: show the item's row.
                        if v.unit == "MTR" {
                            s.borrow_mut().filter = v.sku.clone();
                        }
                        message(&cx, e.to_string(), "warning");
                    }
                }
                refresh(&cx, &mut s.borrow_mut(), true);
            }
            None => {
                let found = s.borrow().count.as_ref().map(|c| c.items.iter().filter(|it| matches(it, &text)).count()).unwrap_or(0);
                if found == 0 {
                    message(&cx, format!("Nothing on this count matches \"{text}\". If it is a tag, check the item in Products; if it is a name, try another word."), "danger");
                    return;
                }
                c.set_f_view(2);
                s.borrow_mut().filter = text.clone();
                message(&cx, format!("{} {} \"{text}\". Type how many you count on {} row.", items(found), if found == 1 { "matches" } else { "match" }, if found == 1 { "its" } else { "each" }), "info");
                refresh(&cx, &mut s.borrow_mut(), true);
            }
        }
    });

    let (cx, s) = (ctx.clone(), st.clone());
    c.on_f_clear_filter(move || {
        s.borrow_mut().filter.clear();
        refresh(&cx, &mut s.borrow_mut(), true);
    });

    let (cx, s) = (ctx.clone(), st.clone());
    c.on_f_view_changed(move || {
        refresh(&cx, &mut s.borrow_mut(), true);
    });

    // Typing a count saves it at once (against the app's stock at that moment); text that is
    // not a number yet stays on the row, marked, until it is.
    let (cx, s) = (ctx.clone(), st.clone());
    c.on_f_edit(move |vid, text| {
        let vid = vid as i64;
        let Some(id) = s.borrow().count.as_ref().map(|c| c.id) else { return };
        let t = text.trim();
        let value = if t.is_empty() { Some(None) } else { Qty::parse(t).ok().filter(|q| q.0 >= 0).map(Some) };
        match value {
            Some(q) => {
                let res = cx.store.borrow_mut().set_count(&cx.actor(), id, vid, q);
                match res {
                    Ok(_) => {
                        s.borrow_mut().typing.remove(&vid);
                    }
                    Err(e) => {
                        s.borrow_mut().typing.insert(vid, text.to_string());
                        message(&cx, e.to_string(), "warning");
                    }
                }
            }
            None => {
                s.borrow_mut().typing.insert(vid, text.to_string());
            }
        }
        refresh(&cx, &mut s.borrow_mut(), false);
    });

    let (cx, s) = (ctx.clone(), st.clone());
    c.on_f_review(move || {
        let ui = cx.ui();
        let c = ui.global::<Count>();
        let bad = {
            let st = s.borrow();
            st.count.as_ref().and_then(|count| count.items.iter().find(|it| st.typing.contains_key(&it.variant_id)).map(|it| it.display_name()))
        };
        if let Some(name) = bad {
            message(&cx, format!("Type a number for {name}, for example 4 or 2.5, or clear it."), "danger");
            c.set_f_view(DIFFERENT);
            refresh(&cx, &mut s.borrow_mut(), true);
            return;
        }
        refresh(&cx, &mut s.borrow_mut(), false);
        c.set_fr_missing(-1);
        c.set_fr_note("".into());
        review_texts(&cx, &s.borrow());
        c.set_fr_open(true);
    });

    let (cx, s) = (ctx.clone(), st.clone());
    c.on_fr_changed(move || review_texts(&cx, &s.borrow()));

    let (cx, s) = (ctx.clone(), st.clone());
    c.on_fr_post(move || {
        let ui = cx.ui();
        let c = ui.global::<Count>();
        let Some(id) = s.borrow().count.as_ref().map(|c| c.id) else { return };
        let res = cx.store.borrow_mut().post_full_count(&cx.actor(), id, missing_choice(&c), &c.get_fr_note());
        match res {
            Ok(r) => {
                let (title, text) = result_text(&r);
                c.set_fr_open(false);
                c.set_f_result_title(title.into());
                c.set_f_result(text.into());
                c.set_f_msg("".into());
                {
                    let mut st = s.borrow_mut();
                    st.typing.clear();
                    st.filter.clear();
                }
                refresh(&cx, &mut s.borrow_mut(), true);
            }
            Err(e) => {
                // The app's stock may have changed since the review opened: show it again.
                refresh(&cx, &mut s.borrow_mut(), true);
                review_texts(&cx, &s.borrow());
                c.set_fr_error(e.to_string().into());
            }
        }
    });

    let (cx, s) = (ctx.clone(), st.clone());
    c.on_f_discard(move || {
        let ui = cx.ui();
        let c = ui.global::<Count>();
        let Some((id, phrase)) = s.borrow().count.as_ref().map(|c| (c.id, c.scope.phrase())) else { return };
        let res = cx.store.borrow_mut().discard_full_count(&cx.actor(), id);
        c.set_fd_open(false);
        match res {
            Ok(_) => {
                c.set_f_result_title("Count discarded".into());
                c.set_f_result(format!("The count of {phrase} was thrown away. Stock did not change.").into());
                c.set_f_msg("".into());
                {
                    let mut st = s.borrow_mut();
                    st.typing.clear();
                    st.filter.clear();
                }
                refresh(&cx, &mut s.borrow_mut(), true);
            }
            Err(e) => cx.error(&e),
        }
    });

    // The discard dialog says what is thrown away.
    let (cx, s2) = (ctx.clone(), st.clone());
    c.on_f_open_discard(move || {
        let ui = cx.ui();
        let c = ui.global::<Count>();
        let text = match s2.borrow().count.as_ref() {
            Some(count) => {
                let n = count.items.iter().filter(|it| it.counted.is_some()).count();
                if n == 0 {
                    format!("Nothing in {} has been counted yet. Stock does not change.", count.scope.phrase())
                } else {
                    format!("The counts of {} in {} are thrown away. Stock does not change, and you can start a new count.", items(n), count.scope.phrase())
                }
            }
            None => String::new(),
        };
        c.set_fd_text(text.into());
        c.set_fd_open(true);
    });
    st
}
