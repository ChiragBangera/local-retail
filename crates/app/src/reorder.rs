//! What should I order? (Stock and Vendor Intelligence PRD, Stage A): fills the page and turns
//! the chosen items into a vendor bill draft.

use std::cell::RefCell;

use retail_domain::Qty;
use retail_store::reorder::{ReorderDays, ReorderLine, ReorderReason, VendorPrice};
use slint::ComponentHandle;

use crate::{Reorder, ReorderRow, Shared, fmt};

const LOOKBACK: [i64; 4] = [15, 30, 60, 90];
const COVER: [i64; 4] = [15, 30, 45, 60];

#[derive(Default)]
struct State {
    lines: Vec<ReorderLine>,
    /// The quantity to order and whether it is ticked, per line.
    order: Vec<(Qty, bool)>,
    /// Where each line is in the list on screen (headings come between them).
    at: Vec<usize>,
    vendors: Vec<i64>,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

fn day(p: &VendorPrice) -> String {
    retail_store::clock::parse_date(&p.date).map(retail_store::clock::display_date).unwrap_or_else(|_| p.date.clone())
}

fn item_name(l: &ReorderLine) -> String {
    let mut parts = vec![crate::fmt::item_name(&l.name, &l.brand)];
    let detail: Vec<&str> = [l.size.as_str(), l.color.as_str()].into_iter().filter(|x| !x.is_empty()).collect();
    if !detail.is_empty() {
        parts.push(detail.join(" · "));
    }
    parts.join(" · ")
}

fn show(ctx: &Shared) {
    let ui = ctx.ui();
    let r = ui.global::<Reorder>();
    let days = ctx.store.borrow().reorder_days();
    let (rows, summary) = STATE.with(|s| {
        let mut s = s.borrow_mut();
        let (rows, at) = list_rows(&s.lines, &s.order);
        s.at = at;
        let count = |reason: ReorderReason| s.lines.iter().filter(|l| l.reason == reason).count() as i64;
        let summary = if s.lines.is_empty() {
            String::new()
        } else {
            format!(
                "{} out of stock, {} running low, {} selling fast. Suggested amounts last about {} days at the last {} days' rate and stay above the reorder level; change any of them. Tick the items to order from one vendor.",
                count(ReorderReason::Out),
                count(ReorderReason::Low),
                count(ReorderReason::Fast),
                days.cover,
                days.lookback
            )
        };
        (rows, summary)
    });
    r.set_rows(fmt::model(rows));
    r.set_summary(summary.into());
    show_chosen(ctx);
}

/// How many items are ticked with an amount, on the draft button.
fn show_chosen(ctx: &Shared) {
    let chosen = STATE.with(|s| s.borrow().order.iter().filter(|(q, s)| *s && q.is_positive()).count());
    ctx.ui().global::<Reorder>().set_chosen(chosen as i32);
}

/// Changes one line's row as the list keeps it, without making the list again: the box being
/// typed in keeps the focus, and a row made again after scrolling shows the same.
fn update_row(ctx: &Shared, i: usize, change: impl FnOnce(&mut ReorderRow)) {
    use slint::Model;
    let Some(at) = STATE.with(|s| s.borrow().at.get(i).copied()) else { return };
    let rows = ctx.ui().global::<Reorder>().get_rows();
    if let Some(mut row) = rows.row_data(at) {
        change(&mut row);
        rows.set_row_data(at, row);
    }
}

/// The rows on screen, grouped by why, and where each line's row is.
fn list_rows(lines: &[ReorderLine], order: &[(Qty, bool)]) -> (Vec<ReorderRow>, Vec<usize>) {
    let mut rows = Vec::new();
    let mut at = vec![0; lines.len()];
    for reason in [ReorderReason::Out, ReorderReason::Low, ReorderReason::Fast] {
        let of: Vec<usize> = (0..lines.len()).filter(|i| lines[*i].reason == reason).collect();
        if of.is_empty() {
            continue;
        }
        rows.push(ReorderRow { index: -1, group: true, title: format!("{} ({})", reason.title(), of.len()).into(), ..Default::default() });
        for i in of {
            let l = &lines[i];
            let (qty, selected) = order[i];
            at[i] = rows.len();
            let unit = |q: Qty| if l.metres { format!("{q} m") } else { q.to_string() };
            rows.push(ReorderRow {
                index: i as i32,
                group: false,
                title: item_name(l).into(),
                sub: l.why.clone().into(),
                left: unit(l.on_hand).into(),
                sold: unit(l.sold).into(),
                order: if qty.is_positive() { qty.to_string().into() } else { "".into() },
                price: l.last.as_ref().map(|p| format!("{} from {}", p.net_rate.format_inr(), p.vendor)).unwrap_or_else(|| "Not bought on a vendor bill yet".into()).into(),
                price_sub: match (&l.last, &l.cheapest) {
                    (Some(p), Some(c)) => format!("{} · cheaper: {} from {} on {}", day(p), c.net_rate.format_inr(), c.vendor, day(c)),
                    (Some(p), None) => format!("on {}, before GST", day(p)),
                    _ => String::new(),
                }
                .into(),
                warn: if l.mostly_discounted { "Most of it sold at 20% off or more; check it sells at a fair price before ordering more.".into() } else { "".into() },
                selected,
            });
        }
    }
    (rows, at)
}

pub fn refresh(ctx: &Shared) {
    let lines = ctx.store.borrow().reorder_suggestions().unwrap_or_default();
    let vendors = ctx.store.borrow().recent_vendors().unwrap_or_default();
    let days = ctx.store.borrow().reorder_days();
    let ui = ctx.ui();
    let r = ui.global::<Reorder>();
    r.set_lookback(LOOKBACK.iter().position(|d| *d == days.lookback).unwrap_or(1) as i32);
    r.set_cover(COVER.iter().position(|d| *d == days.cover).unwrap_or(1) as i32);
    r.set_vendors(fmt::strings(vendors.iter().map(|(_, n)| n.clone())));
    // Start on the vendor the most urgent item was bought from last.
    let first_vendor = lines.iter().find_map(|l| l.last.as_ref().map(|p| p.vendor_id));
    r.set_vendor(first_vendor.and_then(|v| vendors.iter().position(|(id, _)| *id == v)).unwrap_or(0) as i32);
    r.set_error("".into());
    show_earlier(ctx);
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        s.order = lines.iter().map(|l| (l.suggested, false)).collect();
        s.lines = lines;
        s.vendors = vendors.into_iter().map(|(id, _)| id).collect();
    });
    show(ctx);
}

/// Earlier orders from the suggestions (outcome records, Stock PRD §13): what was suggested
/// against what was ordered, whether the bill came in, and how the item sold since.
fn show_earlier(ctx: &Shared) {
    let rows = ctx.store.borrow().reorder_outcomes(100).unwrap_or_default();
    let ui = ctx.ui();
    let r = ui.global::<Reorder>();
    let more = rows.iter().filter(|o| o.ordered > o.suggested && o.suggested.is_positive()).count() as i64;
    let less = rows.iter().filter(|o| o.ordered < o.suggested).count() as i64;
    r.set_earlier_summary(if rows.is_empty() {
        String::new()
    } else {
        format!(
            "The last {} ordered from these suggestions, newest first: {} ordered more than suggested and {} fewer. Sold since counts bills after the order; Left now is today's stock.",
            fmt::plural(rows.len() as i64, "item", "items"),
            more,
            less
        )
    }
    .into());
    r.set_earlier(fmt::model(
        rows.into_iter()
            .map(|o| {
                let name = fmt::item_name(&o.name, &o.brand);
                let title = if o.detail.is_empty() { name } else { format!("{name} · {}", o.detail) };
                let bill = match o.bill_status.as_str() {
                    "posted" => format!("bill {} added to stock, {} came in", if o.bill_no.is_empty() { "—".to_string() } else { o.bill_no.clone() }, o.received),
                    "draft" => "still a draft".to_string(),
                    _ => "draft deleted".to_string(),
                };
                let sub = format!(
                    "{} · {} · suggested {}, {} left then, {} sold in {} days · {bill}",
                    fmt::date_text(o.made_at.get(..10).unwrap_or("")),
                    if o.reason.is_empty() { "Added by hand".to_string() } else { o.reason.clone() },
                    o.suggested,
                    o.on_hand_then,
                    o.sold_before,
                    o.lookback_days
                );
                let (tag, kind) = if !o.on_hand.is_positive() { ("Sold out", "warning") } else { ("", "") };
                crate::ListRow { title: title.into(), sub: sub.into(), a: o.ordered.to_string().into(), b: o.sold_since.to_string().into(), c: o.on_hand.to_string().into(), tag: tag.into(), kind: kind.into(), ..Default::default() }
            })
            .collect(),
    ));
}

pub fn wire(ctx: &Shared) {
    ctx.on_page("reorder", refresh);
    let ui = ctx.ui();
    let r = ui.global::<Reorder>();

    let c = ctx.clone();
    r.on_changed(move || {
        let ui = c.ui();
        let r = ui.global::<Reorder>();
        if r.get_view() == 1 {
            return show_earlier(&c);
        }
        let days = ReorderDays { lookback: LOOKBACK[r.get_lookback().clamp(0, 3) as usize], cover: COVER[r.get_cover().clamp(0, 3) as usize] };
        let user = c.actor();
        let res = c.store.borrow_mut().set_reorder_days(&user, days);
        if let Err(e) = res {
            return c.error(&e);
        }
        refresh(&c);
    });
    let c = ctx.clone();
    // Typing an amount ticks the line (none unticks it), and its tick on screen follows
    // (2026-11-28: the tick stayed as it was, so what was ordered was not what was ticked).
    r.on_set_order(move |i, text| {
        let q = if text.trim().is_empty() { Some(Qty::ZERO) } else { Qty::parse(&text).ok() };
        let Some(q) = q else { return };
        let i = i.max(0) as usize;
        STATE.with(|s| {
            if let Some(o) = s.borrow_mut().order.get_mut(i) {
                *o = (q, q.is_positive());
            }
        });
        update_row(&c, i, |row| {
            row.order = text.clone();
            row.selected = q.is_positive();
        });
        show_chosen(&c);
    });
    let c = ctx.clone();
    r.on_toggle(move |i, v| {
        let i = i.max(0) as usize;
        STATE.with(|s| {
            if let Some(o) = s.borrow_mut().order.get_mut(i) {
                o.1 = v;
            }
        });
        update_row(&c, i, |row| row.selected = v);
        show_chosen(&c);
    });
    let c = ctx.clone();
    r.on_make_draft(move || {
        let ui = c.ui();
        let r = ui.global::<Reorder>();
        let (picked, vendors) = STATE.with(|s| {
            let s = s.borrow();
            let picked: Vec<(i64, Qty)> = s.lines.iter().zip(s.order.iter()).filter(|(_, (q, t))| *t && q.is_positive()).map(|(l, (q, _))| (l.variant_id, *q)).collect();
            (picked, s.vendors.clone())
        });
        let Some(vendor) = vendors.get(r.get_vendor().max(0) as usize).copied() else {
            return r.set_error("Add the vendor first in Add stock".into());
        };
        let user = c.actor();
        let res = c.store.borrow_mut().draft_from_reorder(&user, vendor, &picked);
        match res {
            Ok(_) => {
                c.toast(format!("Vendor bill draft made with {}. Check it against the vendor's bill before adding to stock.", fmt::plural(picked.len() as i64, "item", "items")), "success");
                crate::ctx::go(&c, "stock");
            }
            Err(e) => r.set_error(e.to_string().into()),
        }
    });
}
