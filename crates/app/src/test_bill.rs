//! Try on a bill… in Plan a sale and Plan a combo (Promotion PRD §6 step 9): the owner scans or
//! finds a few items and sees each line as the counter would make it once the planned sale is
//! on, worked out by the store's counter rules (`Store::test_bill`). Nothing is saved.

use std::cell::RefCell;

use retail_domain::{Paise, Qty};
use retail_store::campaigns::SaleTerms;
use retail_store::catalog::VariantInfo;
use retail_store::clock::{display_date, today};
use slint::ComponentHandle;

use crate::{ListRow, Promo, Shared, fmt};

#[derive(Default)]
struct TestBill {
    /// Trying the combo (else the sale) being planned.
    combo: bool,
    /// The items on the bill: size or colour, and how many.
    items: Vec<(i64, Qty)>,
    /// What the search found, in the order shown.
    found: Vec<VariantInfo>,
}

thread_local! {
    static TB: RefCell<TestBill> = RefCell::new(TestBill::default());
}

/// The sale or combo as typed in its dialog now.
fn planned(ctx: &Shared, p: &Promo, combo: bool) -> Result<(SaleTerms, Option<i64>), String> {
    if combo {
        Ok((crate::combo_plan::terms(ctx, p)?, None))
    } else {
        Ok((crate::campaigns::terms(p)?, (p.get_change_id() > 0).then(|| p.get_change_id() as i64)))
    }
}

/// Opens the test bill for the sale (`combo` false) or combo being planned, empty.
pub fn open(ctx: &Shared, combo: bool) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let name = match planned(ctx, &p, combo) {
        Ok((t, _)) => t.name,
        Err(e) => return if combo { p.set_cb_error(e.into()) } else { p.set_error(e.into()) },
    };
    TB.with(|x| *x.borrow_mut() = TestBill { combo, ..Default::default() });
    p.set_tb_combo(combo);
    p.set_tb_title(if name.trim().is_empty() { "Try it on a bill".to_string() } else { format!("Try the {} on a bill", name.trim()) }.into());
    p.set_tb_search("".into());
    p.set_tb_results(fmt::model(vec![]));
    show(ctx);
    p.set_tb_open(true);
}

/// The bill as the counter would make it, line by line, with what it comes to.
fn show(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let (combo, items) = TB.with(|x| (x.borrow().combo, x.borrow().items.clone()));
    p.set_tb_error("".into());
    if items.is_empty() {
        p.set_tb_lines(fmt::model(vec![]));
        p.set_tb_summary("".into());
        return;
    }
    let bill = planned(ctx, &p, combo).and_then(|(t, change)| ctx.store.borrow().test_bill(&t, change, &items).map(|b| (t, b)).map_err(|e| e.to_string()));
    let (t, bill) = match bill {
        Ok(x) => x,
        Err(e) => {
            p.set_tb_lines(fmt::model(vec![]));
            p.set_tb_summary("".into());
            return p.set_tb_error(e.into());
        }
    };
    let rows: Vec<ListRow> = bill
        .lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let many = l.qty != Qty::ONE;
            ListRow {
                id: i as i32,
                title: if many { format!("{} × {}", l.name, l.qty) } else { l.name.clone() }.into(),
                sub: if l.note.is_empty() { "No sale on this item".into() } else { l.note.clone().into() },
                a: l.listed.format_inr().into(),
                b: if l.off.is_zero() { "—".into() } else { format!("−{}", l.off.format_inr()).into() },
                c: l.pays.format_inr().into(),
                kind: if l.planned { "success" } else if l.note.is_empty() { "" } else { "warning" }.into(),
                ..Default::default()
            }
        })
        .collect();
    p.set_tb_lines(fmt::model(rows));
    let when = if bill.day > today() { format!(" Worked out for {}, its first day.", display_date(bill.day)) } else { String::new() };
    let (kind, text) = if bill.planned_off.is_zero() {
        ("warning", format!("The {} takes nothing off this bill; each line says why. The customer pays {}.{when}", t.name.trim(), bill.total.format_inr()))
    } else {
        (
            "success",
            format!(
                "Listed at {}; the {} takes {} off{}. The customer pays {} with GST, and the shop keeps {} over what the pieces cost.{when}",
                bill.listed.format_inr(),
                t.name.trim(),
                bill.planned_off.format_inr(),
                if bill.off > bill.planned_off { format!(" and another sale {}", (bill.off - bill.planned_off).format_inr()) } else { String::new() },
                bill.total.format_inr(),
                bill.margin.format_inr()
            ),
        )
    };
    p.set_tb_summary_kind(kind.into());
    p.set_tb_summary(text.into());
}

fn add(ctx: &Shared, v: &VariantInfo) {
    TB.with(|x| {
        let mut x = x.borrow_mut();
        match x.items.iter_mut().find(|(id, _)| *id == v.variant_id) {
            Some((_, q)) => *q = *q + Qty::ONE,
            None => x.items.push((v.variant_id, Qty::ONE)),
        }
        x.found.clear();
    });
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    p.set_tb_search("".into());
    p.set_tb_results(fmt::model(vec![]));
    show(ctx);
}

fn search(ctx: &Shared, text: &str) {
    let found = if text.trim().is_empty() { vec![] } else { ctx.store.borrow().search_variants(text.trim(), 6).unwrap_or_default() };
    let rows = found.iter().enumerate().map(|(i, v)| ListRow { id: i as i32, title: v.display_name().into(), a: v.price.format_inr().into(), ..Default::default() }).collect();
    TB.with(|x| x.borrow_mut().found = found);
    ctx.ui().global::<Promo>().set_tb_results(fmt::model(rows));
}

/// For the self-test: puts this size or colour on the test bill.
pub fn add_item(ctx: &Shared, v: &VariantInfo) {
    add(ctx, v);
}

/// For the self-test and demo: puts an item found by `text` on the test bill.
pub fn add_found(ctx: &Shared, text: &str) {
    search(ctx, text);
    let first = TB.with(|x| x.borrow().found.first().cloned());
    if let Some(v) = first {
        add(ctx, &v);
    }
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let c = ctx.clone();
    p.on_try_bill(move |combo| open(&c, combo));
    let c = ctx.clone();
    p.on_tb_search_changed(move |t| search(&c, &t));
    let c = ctx.clone();
    p.on_tb_search_accepted(move |t| {
        // A scanned tag goes straight on; a search with one match too.
        let code = c.store.borrow().find_by_code(t.trim()).ok().flatten();
        let one = TB.with(|x| if x.borrow().found.len() == 1 { x.borrow().found.first().cloned() } else { None });
        match code.or(one) {
            Some(v) => add(&c, &v),
            None => search(&c, &t),
        }
    });
    let c = ctx.clone();
    p.on_tb_add(move |i| {
        let v = TB.with(|x| x.borrow().found.get(i.max(0) as usize).cloned());
        if let Some(v) = v {
            add(&c, &v);
        }
    });
    let c = ctx.clone();
    p.on_tb_remove(move |i| {
        TB.with(|x| {
            let mut x = x.borrow_mut();
            if (i as usize) < x.items.len() {
                x.items.remove(i as usize);
            }
        });
        show(&c);
    });
}

/// The planned off on the test bill shown, for the self-test.
pub fn shown_off(ctx: &Shared) -> Option<Paise> {
    let ui = ctx.ui();
    let p = ui.global::<Promo>();
    let (combo, items) = TB.with(|x| (x.borrow().combo, x.borrow().items.clone()));
    let (t, change) = planned(ctx, &p, combo).ok()?;
    ctx.store.borrow().test_bill(&t, change, &items).ok().map(|b| b.planned_off)
}
