//! Products: list, add (matrix builder / saree pieces), detail with price and opening stock.

use std::cell::RefCell;
use std::rc::Rc;

use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductEdit, ProductInput, ProductKind, VariantInput};
use retail_store::cuts::detail_key;
use retail_store::shelf::ShelfLine;
use slint::{ComponentHandle, VecModel};

use crate::ctx::go;
use crate::lists::{self, Lists};

thread_local! {
    /// The spreadsheet last read, kept while the owner decides whether to add its new values.
    static IMPORT_TEXT: RefCell<String> = const { RefCell::new(String::new()) };
}
use crate::{Attr, ListRow, ProductRow, Products, Shared, VariantDraft, VariantRow, fmt};

pub const KINDS: [ProductKind; 4] = [ProductKind::Garment, ProductKind::Saree, ProductKind::Fabric, ProductKind::Other];

pub fn hsn_help(kind: ProductKind) -> &'static str {
    match kind {
        ProductKind::Garment => "Usually starts 61 (knitted) or 62 (woven). GST is 5% up to ₹2,500 a piece, 18% above.",
        ProductKind::Saree => "Silk 5007, cotton 5208–5212, synthetic 5407. Unstitched sarees: 5% at any price.",
        ProductKind::Fabric => "Cotton 5208–5212, silk 5007, synthetic 5407–5408. 5% at any price.",
        ProductKind::Other => "Ask your accountant for the HSN code.",
    }
}

/// The model drives the table; `data` holds what the user typed, so editing a cell never
/// re-sets the model (which would interrupt typing).
struct Form {
    drafts: Rc<VecModel<VariantDraft>>,
    data: RefCell<Vec<VariantDraft>>,
    /// Edit product: sizes taken off with ✕ (never used), taken off when it saves.
    removed: RefCell<Vec<i64>>,
}

impl Form {
    fn set(&self, mut rows: Vec<VariantDraft>) {
        if rows.iter().all(|r| r.id == 0) {
            self.removed.borrow_mut().clear();
        }
        link(&mut rows);
        *self.data.borrow_mut() = rows.clone();
        self.drafts.set_vec(rows);
    }
}

/// Points each line at the lines above and below that have boxes, past any older price, so
/// the arrow keys and Enter skip it (Nav); -1 at the top or bottom.
fn link(rows: &mut [VariantDraft]) {
    let open: Vec<usize> = (0..rows.len()).filter(|&i| !rows[i].older).collect();
    for (k, &i) in open.iter().enumerate() {
        rows[i].up = if k == 0 { -1 } else { open[k - 1] as i32 };
        rows[i].down = open.get(k + 1).map_or(-1, |&j| j as i32);
    }
}

fn refresh_list(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    let list = ctx.store.borrow().products(&p.get_search()).unwrap_or_default();
    let rows = list
        .into_iter()
        .map(|r| {
            let detail = [r.brand.as_str()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" · ");
            ProductRow {
                id: r.id as i32,
                name: r.name.into(),
                detail: detail.into(),
                // The item column: its item, with the sub-item before it ("Formal Shirt").
                kind: if r.item.is_empty() { "–".into() } else { lists::tidy(&format!("{} {}", r.sub_item, r.item)).into() },
                variants: r.variant_count.to_string().into(),
                stock: r.on_hand.to_string().into(),
                value: fmt::money_short(r.stock_value),
                price: if r.min_price == r.max_price { fmt::money_short(r.min_price) } else { format!("{} – {}", fmt::money_short(r.min_price), fmt::money_short(r.max_price)).into() },
                low: r.reorder_level > 0 && r.on_hand.milli() <= r.reorder_level * 1000,
            }
        })
        .collect();
    p.set_rows(fmt::model(rows));
}

pub fn open_detail(ctx: &Shared, product_id: i64) {
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    let store = ctx.store.borrow();
    let summary = store.product_summary(product_id).ok().flatten();
    let Some(s) = summary else { return };
    p.set_detail_id(product_id as i32);
    p.set_detail_name(s.name.clone().into());
    let info = [retail_store::items::SoldAs::from_kind(s.kind).label().to_string(), s.brand.clone(), format!("HSN {}", s.hsn), format!("{} in stock", s.on_hand), format!("stock value {}", s.stock_value.format_inr())]
        .into_iter()
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    p.set_detail_info(info.into());
    let attrs = store.product_attributes(product_id).unwrap_or_default();
    p.set_detail_attrs(fmt::model(attrs.into_iter().map(|(n, v)| Attr { name: n.into(), value: v.into() }).collect()));
    // Each size's current row, then (while they have pieces) its pieces at an older price.
    let mut all = store.product_variants(product_id).unwrap_or_default();
    all.retain(|v| !v.older() || v.on_hand.milli() != 0);
    let rows = all
        .into_iter()
        .map(|v| VariantRow {
            older: v.older(),
            id: v.variant_id as i32,
            size: v.size.into(),
            color: v.color.into(),
            sku: v.sku.into(),
            barcode: v.barcode.into(),
            stock: v.on_hand.to_string().into(),
            price: fmt::money_short(v.price),
            mrp: if v.mrp.is_zero() { "–".into() } else { fmt::money_short(v.mrp) },
            negative: v.on_hand.milli() < 0,
            stopped: !v.active,
        })
        .collect();
    p.set_variants(fmt::model(rows));
    drop(store);
    go(ctx, "product-detail");
}

/// Empties Add product. With `carry`, fills in the details of the last product added
/// (type, brand, section, category, HSN, reorder level, sizes, other details), never its
/// item, model, colours, prices, or barcodes (PRD §19.5).
fn reset_form(ctx: &Shared, form: &Form, l: &Lists, carry: bool) {
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    for set in [Products::set_item, Products::set_sub_item, Products::set_item_sold, Products::set_model, Products::set_brand, Products::set_category, Products::set_price, Products::set_mrp, Products::set_cost, Products::set_error, Products::set_carried] {
        set(&p, "".into());
    }
    p.set_department("".into());
    p.set_editing(0);
    p.set_has_older(false);
    lists::clear(&p);
    p.set_reorder("".into());
    p.set_kind(0);
    p.set_hsn(ProductKind::Garment.default_hsn().into());
    p.set_hsn_help(hsn_help(ProductKind::Garment).into());
    l.filled_brand.borrow_mut().clear();
    l.filled_item.borrow_mut().clear();
    form.set(vec![]);
    p.set_drafts(form.drafts.clone().into());
    let code = ctx.pending_barcode.borrow().clone().unwrap_or_default();
    p.set_pending_barcode(fmt::short_code(&code).into());
    let last = if carry { ctx.store.borrow().last_product(None).ok().flatten() } else { None };
    lists::start_form(ctx, l, last.as_ref(), last.as_ref().map(|t| t.kind).unwrap_or_default());
    if let Some(t) = last {
        p.set_kind(KINDS.iter().position(|k| *k == t.kind).unwrap_or(0) as i32);
        p.set_hsn(t.hsn.clone().into());
        p.set_hsn_help(hsn_help(t.kind).into());
        p.set_brand(t.brand.clone().into());
        if t.reorder_level > 0 {
            p.set_reorder(t.reorder_level.to_string().into());
        }
        *l.filled_brand.borrow_mut() = detail_key(&t.brand);
        p.set_carried(format!("Filled in from the last product you added, {}: {}. Change anything that is different.", t.name, lists::template_summary(&t, true)).into());
    }
}

/// The lines of Add product for every size × colour picked, priced from the boxes above.
fn matrix(ctx: &Shared, l: &Lists) -> Vec<VariantDraft> {
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    let saree = p.get_kind() == 1;
    let sizes = if saree { vec![] } else { l.sizes.borrow().clone() };
    let sizes = if sizes.is_empty() { vec![String::new()] } else { sizes };
    let colours = l.colours.borrow().clone();
    let colours = if colours.is_empty() { vec![String::new()] } else { colours };
    let mut rows = Vec::new();
    for c in &colours {
        for s in &sizes {
            rows.push(VariantDraft { id: 0, size: s.clone().into(), color: c.clone().into(), price: p.get_price(), mrp: p.get_mrp(), cost: p.get_cost(), ..Default::default() });
        }
    }
    if let (Some(code), Some(first)) = (ctx.pending_barcode.borrow().clone(), rows.first_mut()) {
        first.barcode = code.into();
    }
    rows
}

/// One line of Add product opened from a vendor bill: how many came and the vendor's rate
/// for one piece before GST. A line with no quantity is not put on the bill, but still
/// needs nothing else; a line with one needs its rate.
fn bill_line(qty: &str, rate: &str) -> Result<(Qty, Paise), String> {
    let qty = if qty.trim().is_empty() { Qty::ZERO } else { Qty::parse(qty).map_err(|_| "type how many came on the bill, like 3".to_string())? };
    if qty.is_zero() {
        return Ok((qty, Paise::ZERO));
    }
    match Paise::parse(rate) {
        Ok(r) if r.0 > 0 => Ok((qty, r)),
        _ => Err("type the cost price for one piece, before GST".into()),
    }
}

/// Saves Add product. With `next`, stays on Add product for the next one, filled in from
/// this one.
fn save_new(c: &Shared, f: &Form, l: &Lists, next: bool) {

    let ui = c.ui();
    let p = ui.global::<Products>();
    let kind = KINDS[p.get_kind().clamp(0, 3) as usize];
    if lists::mark_unlisted(c, l, false) {
        let n = c.store.borrow().box_names();
        p.set_error(format!("Pick the {}, {}, and {} from your lists, and every other detail from its list. Nothing typed is kept.", n.brand.to_lowercase(), n.item.to_lowercase(), n.model.to_lowercase()).into());
        return;
    }
    if f.data.borrow().is_empty() {
        // Saving straight away makes the lines from the sizes and colours picked.
        if p.get_for_bill() {
            p.set_error("Press Make list, then type how many of each size came on the bill.".into());
            return;
        }
        if p.get_on_shelf() {
            p.set_error("Press Make list, then type how many of each size are on the shelf.".into());
            return;
        }
        f.set(matrix(c, l));
    }
    let mut variants = Vec::new();
    let mut shelf = Vec::new();
    let mut on_bill: Vec<(Qty, Paise)> = Vec::new();
    let for_bill = p.get_for_bill();
    let drafts = f.data.borrow().clone();
    for (i, d) in drafts.iter().enumerate() {
        let price = match Paise::parse(&d.price) {
            Ok(v) => v,
            Err(_) => {
                p.set_error(format!("Line {}: enter the selling price", i + 1).into());
                return;
            }
        };
        let mrp = if d.mrp.trim().is_empty() { Paise::ZERO } else {
            match Paise::parse(&d.mrp) {
                Ok(v) => v,
                Err(e) => {
                    p.set_error(format!("Line {}: MRP – {e}", i + 1).into());
                    return;
                }
            }
        };
        let on_shelf = p.get_on_shelf();
        // On a vendor bill, barcodes are scanned on the bill's lines, not here.
        variants.push(VariantInput { size: d.size.to_string(), color: d.color.to_string(), sku: String::new(), barcode: if on_shelf || for_bill { String::new() } else { d.barcode.trim().to_string() }, mrp, price });
        if for_bill {
            match bill_line(&d.qty, &d.cost) {
                Ok(line) => on_bill.push(line),
                Err(e) => {
                    p.set_error(format!("Line {}: {e}", i + 1).into());
                    return;
                }
            }
        }
        if on_shelf {
            let qty = if d.qty.trim().is_empty() { Qty::ZERO } else {
                match Qty::parse(&d.qty) {
                    Ok(q) => q,
                    Err(_) => {
                        p.set_error(format!("Line {}: type how many pieces are on the shelf, like 3", i + 1).into());
                        return;
                    }
                }
            };
            let unit_cost = if d.cost.trim().is_empty() { Paise::ZERO } else {
                match Paise::parse(&d.cost) {
                    Ok(v) => v,
                    Err(e) => {
                        p.set_error(format!("Line {}: cost price – {e}", i + 1).into());
                        return;
                    }
                }
            };
            shelf.push(ShelfLine { qty, unit_cost, old_tag: d.barcode.trim().to_string() });
        }
    }
    let attributes: Vec<(String, String)> = l.rows.borrow().iter().filter(|(_, v)| !v.trim().is_empty()).cloned().collect();
    let input = ProductInput {
        item: p.get_item().to_string(),
        sub_item: p.get_sub_item().to_string(),
        model: p.get_model().to_string(),
        brand: p.get_brand().to_string(),
        department: p.get_department().to_string(),
        category: p.get_category().to_string(),
        kind,
        hsn: p.get_hsn().to_string(),
        unit: if kind == ProductKind::Fabric { "MTR".into() } else { "PCS".into() },
        reorder_level: p.get_reorder().trim().parse().unwrap_or(0),
        attributes,
        variants,
    };
    if for_bill && on_bill.iter().all(|(q, _)| q.is_zero()) {
        p.set_error("Type how many came on the bill for at least one line.".into());
        return;
    }
    // An employee adds it as their own when allowed, or as the owner's who approved it.
    let user = c.product_by_owner.borrow().clone().unwrap_or_else(|| c.actor());
    if p.get_on_shelf() {
        return save_from_shelf(c, f, l, &input, &shelf, next);
    }
    let result = c.store.borrow_mut().create_product(&user, &input);
    match result {
        Ok(pid) => {
            let first = c.store.borrow().product_variants(pid).ok().and_then(|v| v.first().map(|x| x.variant_id));
            let scanned = c.pending_barcode.borrow_mut().take();
            c.product_by_owner.borrow_mut().take();
            // The next product starts from this one's details.
            reset_form(c, f, l, true);
            if for_bill {
                // Back to the vendor bill with the sizes that came on it (B2).
                p.set_for_bill(false);
                let vids: Vec<i64> = c.store.borrow().product_variants(pid).unwrap_or_default().iter().map(|v| v.variant_id).collect();
                let lines: Vec<(i64, Qty, Paise)> = vids.into_iter().zip(on_bill).filter(|(_, (q, _))| !q.is_zero()).map(|(v, (q, r))| (v, q, r)).collect();
                let n = lines.len() as i64;
                crate::stock::add_new_lines(c, &lines, scanned);
                c.toast(format!("Product saved and {} added to the vendor bill", fmt::plural(n, "line", "lines")), "success");
            } else if c.return_to_bill.replace(false) {
                go(c, "bill");
                if let (Some(vid), Some(state)) = (first, c.bill_state.borrow().clone()) {
                    crate::bill::add_after_new_product(c, &state, vid);
                }
                c.toast("Product saved and added to the bill", "success");
            } else if next {
                p.set_focus_name(p.get_focus_name() + 1);
                let name = c.store.borrow().products("").ok().and_then(|v| v.into_iter().find(|x| x.id == pid)).map(|x| x.name).unwrap_or_default();
                c.toast(format!("{name} saved. Add the next one: its details are filled in from it."), "success");
            } else {
                open_detail(c, pid);
                c.toast("Product saved. Add stock with a vendor bill when it arrives.", "success");
            }
        }
        Err(e) => p.set_error(e.to_string().into()),
    }
}

/// Ends a trip to Add product from a vendor bill or from the counter. Its Save and Back end it
/// themselves; any other way off the page (the menu, a lock) ends it here, so Edit product and
/// the next Add product never show that bill's vendor, Qty and Cost columns, cost price, or
/// scanned code (the user, 2026-12-06: a cost of ₹810 and another vendor's name on Edit product).
/// What was picked for the product stays, as a half-filled form does.
fn end_trip(c: &Shared, f: &Form) {
    let ui = c.ui();
    let p = ui.global::<Products>();
    c.return_to_bill.set(false);
    c.pending_barcode.borrow_mut().take();
    p.set_pending_barcode("".into());
    if !p.get_for_bill() {
        return;
    }
    p.set_for_bill(false);
    p.set_for_bill_vendor("".into());
    p.set_cost("".into());
    // How many came and their cost were for that bill; its codes are scanned on the bill.
    let rows: Vec<VariantDraft> = f.data.borrow().iter().cloned().map(|d| VariantDraft { qty: "".into(), cost: "".into(), barcode: "".into(), ..d }).collect();
    if !rows.is_empty() {
        *f.data.borrow_mut() = rows.clone();
        f.drafts.set_vec(rows);
    }
}

/// Opens Edit product: the Add product page filled in with the product (the user, 2026-11-24:
/// editing works the way adding does), its sizes and colours listed with their prices.
fn open_edit(c: &Shared, f: &Form, l: &Lists, pid: i64) {
    let ui = c.ui();
    let p = ui.global::<Products>();
    let found = c.store.borrow().products("").ok().and_then(|v| v.into_iter().find(|x| x.id == pid));
    let Some(x) = found else { return };
    // Editing is never part of a vendor bill or opening stock: no Qty or Cost columns, no
    // bill banner (the user, 2026-12-06).
    end_trip(c, f);
    p.set_on_shelf(false);
    reset_form(c, f, l, false);
    p.set_editing(pid as i32);
    p.set_brand(x.brand.clone().into());
    p.set_item(x.item.clone().into());
    p.set_sub_item(x.sub_item.clone().into());
    p.set_model(x.model.clone().into());
    p.set_hsn(x.hsn.clone().into());
    p.set_reorder(if x.reorder_level > 0 { x.reorder_level.to_string() } else { String::new() }.into());
    p.set_ep_stop_reorder(c.store.borrow().stops_reorder(pid).unwrap_or(false));
    // The product keeps how it is sold; its item's line says how new ones are.
    p.set_kind(KINDS.iter().position(|k| *k == x.kind).unwrap_or(0).min(2) as i32);
    p.set_hsn_help(hsn_help(x.kind).into());
    lists::show_item_line(c, &x.item);
    *l.rows.borrow_mut() = c.store.borrow().product_attributes(pid).unwrap_or_default();
    lists::show_rows(c, l, false);
    lists::clear_chips(&p, l);
    // Every price of each size, so it is plain which pieces a price is for (the user,
    // 2026-12-06): the price now, which new stock comes in at, is changed here; an older price
    // is listed with its pieces in the shop and stays until they are sold (PRD §28).
    let since = c.store.borrow().prices_since(pid).unwrap_or_default();
    let rows: Vec<VariantDraft> = c
        .store
        .borrow()
        .product_variants(pid)
        .unwrap_or_default()
        .into_iter()
        .filter(|v| v.active && (!v.older() || v.on_hand.milli() > 0))
        .map(|v| {
            let older = v.older();
            let date = since.get(&v.variant_id).map(|d| fmt::date_text(d)).unwrap_or_default();
            let money = |m: Paise| -> slint::SharedString { if older { fmt::money_short(m) } else { m.to_plain().into() } };
            VariantDraft {
                id: v.variant_id as i32,
                size: v.size.into(),
                color: v.color.into(),
                price: money(v.price),
                mrp: if v.mrp.is_zero() { if older { "–".into() } else { "".into() } } else { money(v.mrp) },
                codes: if older { "".into() } else { codes_text(c, v.variant_id).into() },
                which: if older { format!("Older price, since {date}, sells until gone") } else { format!("Price now, since {date}") }.into(),
                in_shop: v.on_hand.to_string().into(),
                older,
                ..Default::default()
            }
        })
        .collect();
    p.set_has_older(rows.iter().any(|r| r.older));
    f.set(rows);
    p.set_carried(if x.item.is_empty() { format!("{} was saved before names were made from your lists. Pick its item, and its model or design if it has one, to give it a name from them.", x.name).into() } else { "".into() });
    go(c, "product-new");
}

/// Saves Edit product as one change: its details, each size's price and a barcode added, and
/// the new sizes and colours.
/// "3 barcodes" for a size with more than its own code (PRD §7.3a); empty otherwise.
fn codes_text(c: &Shared, vid: i64) -> String {
    let n = c.store.borrow().variant_barcodes(vid).map(|v| v.len()).unwrap_or(0);
    if n > 1 { fmt::plural(n as i64, "barcode", "barcodes") } else { String::new() }
}

/// Shows a size's barcodes in the Barcodes window.
fn show_codes(c: &Shared, vid: i64) {
    let ui = c.ui();
    let p = ui.global::<Products>();
    let store = c.store.borrow();
    let codes: Vec<slint::SharedString> = store.variant_barcodes(vid).unwrap_or_default().into_iter().map(Into::into).collect();
    let title = store.variant(vid).map(|v| v.display_name()).unwrap_or_default();
    p.set_bc_variant(vid as i32);
    p.set_bc_title(title.into());
    p.set_bc_codes(Rc::new(VecModel::from(codes)).into());
}

fn save_edit(c: &Shared, f: &Form, l: &Lists) {
    use retail_store::catalog::SizeEdit;
    let ui = c.ui();
    let p = ui.global::<Products>();
    let pid = p.get_editing() as i64;
    if lists::mark_unlisted(c, l, false) {
        let n = c.store.borrow().box_names();
        p.set_error(format!("Pick the {}, {}, and {} from your lists, and every other detail from its list. Nothing typed is kept.", n.brand.to_lowercase(), n.item.to_lowercase(), n.model.to_lowercase()).into());
        return;
    }
    let money = |text: &str, what: &str, line: usize| -> Result<Paise, String> {
        if text.trim().is_empty() {
            return if what == "MRP" { Ok(Paise::ZERO) } else { Err(format!("Line {line}: enter the selling price")) };
        }
        Paise::parse(text).map_err(|e| format!("Line {line}: {what} – {e}"))
    };
    let mut sizes = Vec::new();
    let mut new = Vec::new();
    for (i, d) in f.data.borrow().iter().enumerate() {
        // An older price is only listed here; its pieces keep it (PRD §28).
        if d.older {
            continue;
        }
        let (price, mrp) = match (money(&d.price, "price", i + 1), money(&d.mrp, "MRP", i + 1)) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => return p.set_error(e.into()),
        };
        if d.id > 0 {
            sizes.push(SizeEdit { variant_id: d.id as i64, mrp, price, barcode: d.barcode.trim().to_string() });
        } else {
            new.push(VariantInput { size: d.size.to_string(), color: d.color.to_string(), sku: String::new(), barcode: d.barcode.trim().to_string(), mrp, price });
        }
    }
    let edit = ProductEdit {
        item: p.get_item().to_string(),
        sub_item: p.get_sub_item().to_string(),
        model: p.get_model().to_string(),
        brand: p.get_brand().to_string(),
        section: p.get_department().to_string(),
        category: p.get_category().to_string(),
        hsn: p.get_hsn().to_string(),
        reorder_level: p.get_reorder().trim().parse().unwrap_or(0),
        attributes: l.rows.borrow().iter().filter(|(_, v)| !v.trim().is_empty()).cloned().collect(),
    };
    let user = c.actor();
    let removed = f.removed.borrow().clone();
    let mut r = c.store.borrow_mut().save_product_edit(&user, pid, &edit, &sizes, &new, &removed);
    let stop = p.get_ep_stop_reorder();
    if r.is_ok() && user.is_owner() && c.store.borrow().stops_reorder(pid).unwrap_or(false) != stop {
        r = c.store.borrow_mut().set_stop_reorder(&user, pid, stop).map(|_| r.unwrap_or(0));
    }
    match r {
        Ok(added) => {
            reset_form(c, f, l, false);
            open_detail(c, pid);
            c.toast(if added > 0 { format!("Saved, with {} added", fmt::plural(added as i64, "new size or colour", "new sizes or colours")) } else { "Saved".into() }, "success");
        }
        Err(e) => p.set_error(e.to_string().into()),
    }
}

/// Saves a product whose pieces are already in the shop (switch-over module §2, §3): the
/// opening stock, the old tags kept, and new tags listed where needed, in one step.
fn save_from_shelf(c: &Shared, f: &Form, l: &Lists, input: &ProductInput, shelf: &[ShelfLine], next: bool) {
    let ui = c.ui();
    let p = ui.global::<Products>();
    let user = c.actor();
    let result = c.store.borrow_mut().add_from_shelf(&user, input, shelf);
    match result {
        Ok(r) => {
            reset_form(c, f, l, true);
            crate::tags::refresh_waiting(c);
            let name = c.store.borrow().products("").ok().and_then(|v| v.into_iter().find(|x| x.id == r.product_id)).map(|x| x.name).unwrap_or_default();
            let _ = input;
            let mut msg = format!("{name} saved: {} at {} cost", fmt::plural(r.pieces.milli() / 1000, "piece", "pieces"), r.value.format_inr());
            if r.kept > 0 {
                msg.push_str(&format!(", {} kept {} old tag", fmt::plural(r.kept as i64, "size", "sizes"), if r.kept == 1 { "its" } else { "their" }));
            }
            if !r.retag.is_empty() {
                let pieces: i64 = r.retag.iter().map(|t| t.qty.milli() / 1000).sum();
                msg.push_str(&format!(". {} need a new tag", fmt::plural(pieces, "piece", "pieces")));
            }
            msg.push('.');
            if next {
                p.set_focus_name(p.get_focus_name() + 1);
            } else {
                open_detail(c, r.product_id);
            }
            c.toast(msg, if r.retag.is_empty() { "success" } else { "info" });
        }
        Err(e) => p.set_error(e.to_string().into()),
    }
}

/// Puts the shop's words for Brand, Item, Sub-item, and Model on the product screens.
pub fn show_box_names(ctx: &Shared) {
    let n = ctx.store.borrow().box_names();
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    p.set_brand_label(n.brand.into());
    p.set_item_label(n.item.into());
    p.set_sub_item_label(n.sub_item.into());
    p.set_model_label(n.model.into());
}

/// What a piece bought at the cost price typed before GST costs the shop, said under its box;
/// empty when it is that price (a shop that claims the GST) or nothing is typed yet.
fn our_cost_hint(c: &Shared, hsn: &str, price: &str) -> String {
    let Ok(price) = Paise::parse(price) else { return String::new() };
    let Ok(store) = c.store.try_borrow() else { return String::new() };
    match store.our_cost(hsn, price) {
        Ok(cost) if cost != price => format!("Our cost {} with GST", cost.format_inr()),
        _ => String::new(),
    }
}

pub fn wire(ctx: &Shared) {
    let form = Rc::new(Form { drafts: Rc::new(VecModel::default()), data: RefCell::new(Vec::new()), removed: RefCell::new(Vec::new()) });
    let lists = Rc::new(Lists::default());
    lists::wire(ctx, &lists);
    lists::wire_settings(ctx, &lists);
    show_box_names(ctx);
    let ui = ctx.ui();
    let p = ui.global::<Products>();

    ctx.on_page("products", refresh_list);
    let (f, l) = (form.clone(), lists.clone());
    ctx.on_page("product-new", move |c| {
        // Keep a half-filled form if the user comes back to it; otherwise start from the
        // last product's details.
        let ui = c.ui();
        let p = ui.global::<Products>();
        if p.get_item().is_empty() && f.data.borrow().is_empty() {
            reset_form(c, &f, &l, true);
        } else if let Some(code) = c.pending_barcode.borrow().clone() {
            p.set_pending_barcode(fmt::short_code(&code).into());
        }
    });
    let f = form.clone();
    ctx.on_page("*", move |c| {
        if c.ui().global::<crate::App>().get_page() != "product-new" {
            end_trip(c, &f);
        }
    });
    let (c, f, l) = (ctx.clone(), form.clone(), lists.clone());
    p.on_start_empty(move || reset_form(&c, &f, &l, false));

    let c = ctx.clone();
    p.on_search_changed(move |_| refresh_list(&c));
    let c = ctx.clone();
    p.on_open(move |id| open_detail(&c, id as i64));

    let (c, l) = (ctx.clone(), lists.clone());
    p.on_kind_changed(move |i| {
        let ui = c.ui();
        let p = ui.global::<Products>();
        let kind = KINDS[i.clamp(0, 3) as usize];
        lists::kind_changed(&c, &l, kind);
        p.set_hsn(kind.default_hsn().into());
        p.set_hsn_help(hsn_help(kind).into());
    });

    let (c, f, l) = (ctx.clone(), form.clone(), lists.clone());
    p.on_build_matrix(move || {
        let ui = c.ui();
        let p = ui.global::<Products>();
        let mut rows = matrix(&c, &l);
        let mut first = 0;
        if p.get_editing() > 0 {
            // Edit product: the sizes it has stay, and only new sizes and colours are added.
            let mut have: Vec<VariantDraft> = f.data.borrow().clone();
            first = have.len();
            rows.retain(|r| !have.iter().any(|h| detail_key(&h.size) == detail_key(&r.size) && detail_key(&h.color) == detail_key(&r.color)));
            if rows.is_empty() {
                p.set_error("Every size and colour picked is on the product already.".into());
                return;
            }
            have.extend(rows);
            rows = have;
        }
        if rows.len() > 200 {
            p.set_error("That makes more than 200 items. Check the sizes and colours.".into());
            return;
        }
        f.set(rows);
        p.set_error("".into());
        // The keyboard goes to the first new line's price once its row is on screen (Nav).
        let c2 = c.clone();
        slint::Timer::single_shot(std::time::Duration::from_millis(60), move || {
            c2.ui().global::<crate::Nav>().invoke_go(format!("p-dprice-{first}").into());
        });
    });

    let f = form.clone();
    p.on_edit_draft(move |i, field, value| {
        // Update the stored row without re-setting the model, so typing is not interrupted.
        if let Some(row) = f.data.borrow_mut().get_mut(i as usize) {
            // Sizes and colours come from the lists, not typed here.
            match field.as_str() {
                "price" => row.price = value,
                "mrp" => row.mrp = value,
                "qty" => row.qty = value,
                "cost" => row.cost = value,
                _ => row.barcode = value,
            }
        }
    });

    let f = form.clone();
    let c = ctx.clone();
    p.on_remove_draft(move |i| {
        let mut rows = f.data.borrow().clone();
        let Some(row) = rows.get(i as usize).cloned() else { return };
        if row.older {
            return;
        }
        if row.id > 0 {
            // Edit product: a size it has goes only when nothing has used it (the user,
            // 2026-11-24: a size added by mistake, such as one with no size).
            if !c.store.borrow().size_can_go(row.id as i64).unwrap_or(false) {
                c.ui().global::<Products>().set_error("That size has stock, bills, or history, so it stays. Correct its stock on the product's page, or Stop it there.".into());
                return;
            }
            f.removed.borrow_mut().push(row.id as i64);
        }
        rows.remove(i as usize);
        link(&mut rows);
        *f.data.borrow_mut() = rows.clone();
        f.drafts.set_vec(rows);
        c.ui().global::<Products>().set_error("".into());
    });

    let c = ctx.clone();
    p.on_open_codes(move |vid| {
        let ui = c.ui();
        let p = ui.global::<Products>();
        p.set_bc_error("".into());
        show_codes(&c, vid as i64);
        p.set_bc_open(true);
    });
    let (c, f) = (ctx.clone(), form.clone());
    p.on_remove_code(move |code| {
        let ui = c.ui();
        let p = ui.global::<Products>();
        let vid = p.get_bc_variant() as i64;
        let user = c.actor();
        let r = c.store.borrow_mut().remove_barcode(&user, vid, &code);
        match r {
            Ok(()) => {
                p.set_bc_error("".into());
                c.toast(format!("Barcode {code} taken off"), "success");
            }
            Err(e) => p.set_bc_error(e.to_string().into()),
        }
        show_codes(&c, vid);
        // The size's count on the Edit table.
        let mut rows = f.data.borrow().clone();
        for r in rows.iter_mut().filter(|r| r.id as i64 == vid) {
            r.codes = codes_text(&c, vid).into();
        }
        *f.data.borrow_mut() = rows.clone();
        f.drafts.set_vec(rows);
    });

    let (c, f, l) = (ctx.clone(), form.clone(), lists.clone());
    p.on_cancel(move || {
        let back_to_bill = c.return_to_bill.replace(false);
        let ui = c.ui();
        let p = ui.global::<Products>();
        let editing = p.get_editing() as i64;
        if editing > 0 {
            reset_form(&c, &f, &l, false);
            return open_detail(&c, editing);
        }
        let back_to_vendor_bill = p.get_for_bill();
        p.set_for_bill(false);
        c.pending_barcode.borrow_mut().take();
        reset_form(&c, &f, &l, false);
        go(&c, if back_to_vendor_bill { "stock-new" } else if back_to_bill { "bill" } else { "products" });
    });

    let (c, f, l) = (ctx.clone(), form.clone(), lists.clone());
    p.on_save(move || {
        if c.ui().global::<Products>().get_editing() > 0 {
            save_edit(&c, &f, &l);
        } else {
            save_new(&c, &f, &l, false);
        }
    });
    let (c, f, l) = (ctx.clone(), form.clone(), lists.clone());
    p.on_save_and_next(move || save_new(&c, &f, &l, true));

    let c = ctx.clone();
    p.on_our_cost(move |hsn, price| our_cost_hint(&c, &hsn, &price).into());

    // Detail actions
    let c = ctx.clone();
    p.on_open_price(move |vid| {
        let ui = c.ui();
        let p = ui.global::<Products>();
        if let Ok(v) = c.store.borrow().variant(vid as i64) {
            p.set_edit_variant(vid);
            p.set_edit_label(v.display_name().into());
            p.set_edit_price(v.price.to_plain().into());
            p.set_edit_mrp(if v.mrp.is_zero() { "".into() } else { v.mrp.to_plain().into() });
            p.set_dialog_error("".into());
            p.set_price_open(true);
        }
    });

    let c = ctx.clone();
    p.on_open_history(move |vid| open_history(&c, vid as i64));

    let c = ctx.clone();
    p.on_save_price(move || {
        let ui = c.ui();
        let p = ui.global::<Products>();
        let price = Paise::parse(&p.get_edit_price());
        let mrp = if p.get_edit_mrp().trim().is_empty() { Ok(Paise::ZERO) } else { Paise::parse(&p.get_edit_mrp()) };
        let (Ok(price), Ok(mrp)) = (price, mrp) else {
            p.set_dialog_error("Enter prices like 799 or 799.50".into());
            return;
        };
        let user = c.actor();
        let r = c.store.borrow_mut().update_variant_price(&user, p.get_edit_variant() as i64, mrp, price);
        match r {
            Ok(()) => {
                p.set_price_open(false);
                open_detail(&c, p.get_detail_id() as i64);
                c.toast("Price changed", "success");
            }
            Err(e) => p.set_dialog_error(e.to_string().into()),
        }
    });

    let c = ctx.clone();
    p.on_open_stock(move |vid| {
        let ui = c.ui();
        let p = ui.global::<Products>();
        if let Ok(v) = c.store.borrow().variant(vid as i64) {
            p.set_edit_variant(vid);
            p.set_edit_label(v.display_name().into());
            p.set_edit_qty("".into());
            p.set_edit_cost("".into());
            p.set_edit_hsn(v.hsn.clone().into());
            p.set_dialog_error("".into());
            p.set_stock_open(true);
        }
    });

    let c = ctx.clone();
    p.on_save_stock(move || {
        let ui = c.ui();
        let p = ui.global::<Products>();
        let (Ok(qty), Ok(cost)) = (Qty::parse(&p.get_edit_qty()), Paise::parse(&p.get_edit_cost())) else {
            p.set_dialog_error("Enter the number of pieces and the cost price of one piece".into());
            return;
        };
        let user = c.actor();
        let r = c.store.borrow_mut().post_opening_stock(&user, p.get_edit_variant() as i64, qty, cost);
        match r {
            Ok(()) => {
                p.set_stock_open(false);
                open_detail(&c, p.get_detail_id() as i64);
                c.toast("Opening stock added", "success");
            }
            Err(e) => p.set_dialog_error(e.to_string().into()),
        }
    });



    let c = ctx.clone();
    p.on_stop_variant(move |vid| {
        let user = c.actor();
        let active_now = c.store.borrow().variant(vid as i64).map(|v| v.active).unwrap_or(true);
        let r = c.store.borrow_mut().set_variant_active(&user, vid as i64, !active_now);
        match r {
            Ok(()) => {
                let pid = c.ui().global::<Products>().get_detail_id() as i64;
                open_detail(&c, pid);
                c.toast(if active_now { "Stopped. It no longer appears when billing; past bills are unchanged." } else { "Selling again" }, "success");
            }
            Err(e) => c.error(&e),
        }
    });

    // Correct stock: how many of a size are really in the shop (a stock correction).
    let c = ctx.clone();
    let correcting = Rc::new(std::cell::Cell::new(0i64));
    let cv = correcting.clone();
    p.on_open_correct(move |vid| {
        let ui = c.ui();
        let p = ui.global::<Products>();
        let Ok(v) = c.store.borrow().variant(vid as i64) else { return };
        cv.set(vid as i64);
        p.set_cs_title(format!("Correct the stock of {}", [v.product_name.clone(), v.size.clone(), v.color.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")).into());
        p.set_cs_shows(format!("The app shows {} in the shop. Count them, then type how many are really there.", v.on_hand).into());
        p.set_cs_count("".into());
        p.set_cs_why("".into());
        p.set_dialog_error("".into());
        p.set_cs_open(true);
    });
    let c = ctx.clone();
    let cv = correcting.clone();
    p.on_save_correct(move || {
        use retail_store::adjust::{AdjustReason, CountLine};
        let ui = c.ui();
        let p = ui.global::<Products>();
        let vid = cv.get();
        let Ok(v) = c.store.borrow().variant(vid) else { return };
        let counted = match Qty::parse(&p.get_cs_count()) {
            Ok(q) if q.milli() >= 0 => q,
            _ => return p.set_dialog_error("Type how many are in the shop, like 20 (0 if none).".into()),
        };
        if counted == v.on_hand {
            p.set_cs_open(false);
            return c.toast("That is what the app shows already; nothing changed", "success");
        }
        let why = p.get_cs_why().trim().to_string();
        let note = if why.is_empty() { "Corrected on the product page".to_string() } else { why };
        let user = c.actor();
        let r = c.store.borrow_mut().post_stock_adjustment(&user, &[CountLine { variant_id: vid, expected: v.on_hand, counted }], AdjustReason::Count, &note);
        match r {
            Ok(done) => {
                p.set_cs_open(false);
                open_detail(&c, v.product_id);
                c.toast(format!("Stock corrected to {counted} ({}). It is in the activity log.", done.number), "success");
            }
            Err(e) => p.set_dialog_error(e.to_string().into()),
        }
    });
    // Delete a product added by mistake: only when nothing used it.
    let c = ctx.clone();
    p.on_delete_product(move || {
        let ui = c.ui();
        let p = ui.global::<Products>();
        let pid = p.get_detail_id() as i64;
        if !c.store.borrow().product_can_go(pid).unwrap_or(false) {
            return c.toast("This product has stock, bills, or history, so it stays. Stop its sizes to stop selling it, or correct the stock first if it is wrong.", "danger");
        }
        p.set_del_name(p.get_detail_name());
        p.set_del_open(true);
    });
    let c = ctx.clone();
    p.on_delete_confirmed(move || {
        let ui = c.ui();
        let p = ui.global::<Products>();
        let pid = p.get_detail_id() as i64;
        let user = c.actor();
        let r = c.store.borrow_mut().delete_product(&user, pid);
        p.set_del_open(false);
        match r {
            Ok(name) => {
                go(&c, "products");
                c.toast(format!("{name} deleted"), "success");
            }
            Err(e) => c.error(&e),
        }
    });

    let (c, f, l) = (ctx.clone(), form.clone(), lists.clone());
    p.on_edit_product(move || {
        let pid = c.ui().global::<Products>().get_detail_id() as i64;
        open_edit(&c, &f, &l, pid);
    });


    let c = ctx.clone();
    p.on_print_tags(move |vid| crate::print::print_tags(&c, vid as i64));
    let c = ctx.clone();
    p.on_print_product_tags(move || {
        let id = c.ui().global::<Products>().get_detail_id() as i64;
        crate::tags::print_product(&c, id);
    });

    let c = ctx.clone();
    p.on_save_template(move || {
        let dir = crate::print::documents_dir().parent().map(|p| p.join("Local Retail Reports")).unwrap_or_default();
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("product-import-template.csv");
        match std::fs::write(&file, retail_store::import::TEMPLATE) {
            Ok(()) => {
                let _ = crate::paths::open_external(&file.display().to_string());
                c.toast(format!("Template saved: {}. Fill it in, save as CSV, then import.", file.display()), "success");
            }
            Err(e) => c.toast(format!("Could not save the template: {e}"), "danger"),
        }
    });

    let c = ctx.clone();
    p.on_import_csv(move || {
        let Some(file) = rfd::FileDialog::new().set_title("Choose the product spreadsheet (CSV)").add_filter("Spreadsheet (CSV)", &["csv", "txt"]).pick_file() else { return };
        let text = match std::fs::read(&file) {
            // Spreadsheets saved on Windows may not be UTF-8; keep what can be read.
            Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
            Err(e) => return c.toast(format!("Could not read the file: {e}"), "danger"),
        };
        import_text(&c, &text, false);
    });
    let c = ctx.clone();
    p.on_import_agree(move || {
        let text = IMPORT_TEXT.with(|t| t.borrow().clone());
        import_text(&c, &text, true);
    });
}

/// Imports a spreadsheet's text; with `agree`, the owner has agreed to add the values it uses
/// that are not on the lists yet (PRD §7.1).
pub fn import_text(c: &Shared, text: &str, agree: bool) {
    {
        let ui = c.ui();
        let p = ui.global::<Products>();
        p.set_import_asks(false);
        let user = c.actor();
        let r = c.store.borrow_mut().import_products_csv(&user, text, agree);
        match r {
            Ok(rep) if rep.errors.is_empty() && !rep.to_add.is_empty() => {
                IMPORT_TEXT.with(|t| *t.borrow_mut() = text.to_string());
                p.set_import_ok(true);
                p.set_import_asks(true);
                p.set_import_title("Add these to your lists first?".into());
                p.set_import_text(
                    format!(
                        "The spreadsheet uses {} not on your lists yet:\n{}\n\nNothing is imported until you agree. Add them and import, or fix the spreadsheet to use names already on your lists.",
                        if rep.to_add.len() == 1 { "this value".to_string() } else { format!("{} values", rep.to_add.len()) },
                        rep.to_add.join("\n")
                    )
                    .into(),
                );
                p.set_import_open(true);
            }
            Ok(rep) if rep.errors.is_empty() => {
                p.set_import_ok(true);
                p.set_import_title("Import finished".into());
                let mut t = format!(
                    "{} new products, {} sizes/colours/pieces, opening stock on {} lines.",
                    rep.products_created, rep.variants_created, rep.stock_lines
                );
                if !rep.new_values.is_empty() {
                    t.push_str(&format!("\n\nAdded to your lists: {}.", rep.new_values.join(", ")));
                }
                if !rep.skipped.is_empty() {
                    t.push_str(&format!("\n\nAlready in the shop, so skipped:\n{}", rep.skipped.join("\n")));
                }
                p.set_import_text(t.into());
                p.set_import_open(true);
                refresh_list(c);
            }
            Ok(rep) => {
                p.set_import_ok(false);
                p.set_import_title("Nothing was imported – please fix these rows".into());
                p.set_import_text(rep.errors.join("\n").into());
                p.set_import_open(true);
            }
            Err(e) => c.error(&e),
        }
    }
}

/// Plain-words label for a stock movement kind.
fn movement_label(kind: &str) -> &'static str {
    match kind {
        "purchase" => "Vendor bill",
        "opening" => "Opening stock",
        "sale" => "Sold",
        "sale_cancel" => "Bill cancelled, back in stock",
        "sale_return" => "Returned by customer",
        "held_to_stock" => "Checked return put back on shelf",
        "purchase_return" => "Sent back to vendor",
        "adjustment" => "Stock corrected",
        "own_use" => "Own use",
        "gift" => "Given as gift",
        "sample" => "Given as sample",
        "cost_adjustment" => "Cost value corrected",
        _ => "Stock change",
    }
}

pub fn open_history(ctx: &Shared, vid: i64) {
    let ui = ctx.ui();
    let p = ui.global::<Products>();
    let store = ctx.store.borrow();
    let Ok(v) = store.variant(vid) else { return };
    let moves = store.stock_history(vid).unwrap_or_default();
    let (mut came_in, mut went_out) = (Qty::ZERO, Qty::ZERO);
    for m in &moves {
        if m.qty.0 > 0 { came_in = came_in + m.qty } else { went_out = went_out + Qty(-m.qty.0) }
    }
    p.set_edit_label(v.display_name().into());
    p.set_history_summary(
        format!(
            "{} in, {} out, {} in stock now. Newest first. Every change to this item's stock is listed here and cannot be edited.",
            came_in,
            went_out,
            v.on_hand
        )
        .into(),
    );
    p.set_history_rows(fmt::model(
        moves
            .into_iter()
            .rev()
            .map(|m| {
                let when = format!("{} {}", fmt::date_text(m.at.get(..10).unwrap_or("")), m.at.get(11..16).unwrap_or(""));
                let sub = [when, m.doc_number, m.party, m.user, m.reason].into_iter().filter(|x| !x.trim().is_empty()).collect::<Vec<_>>().join(" · ");
                let qty = if m.qty.is_zero() { String::new() } else if m.qty.0 > 0 { format!("+{}", m.qty) } else { format!("−{}", Qty(-m.qty.0)) };
                ListRow {
                    id: m.id as i32,
                    title: movement_label(&m.kind).into(),
                    sub: sub.into(),
                    a: qty.into(),
                    b: m.value.format_inr().into(),
                    c: m.balance.to_string().into(),
                    kind: if m.balance.0 < 0 { "danger".into() } else { "".into() },
                    tag: if m.balance.0 < 0 { "Below zero".into() } else { "".into() },
                    bar: 0.0,
                    ..Default::default()
                }
            })
            .collect(),
    ));
    let costs = store.vendor_cost_history(vid).unwrap_or_default();
    p.set_cost_summary(cost_summary(&costs).into());
    let mut rows = Vec::with_capacity(costs.len());
    for (i, c) in costs.iter().enumerate() {
        // Compare with the bill before it from the same vendor (the list is newest first).
        let before = costs[i + 1..].iter().find(|o| o.vendor_id == c.vendor_id);
        let (change, kind, tag) = match before {
            None => ("First bill".to_string(), "", ""),
            Some(b) if c.our_cost > b.our_cost => (format!("+{}", (c.our_cost - b.our_cost).format_inr()), "warning", "Costlier"),
            Some(b) if c.our_cost < b.our_cost => (format!("−{}", (b.our_cost - c.our_cost).format_inr()), "success", "Cheaper"),
            Some(_) => ("Same".to_string(), "", ""),
        };
        // Their price and how it became our cost, "₹260.00 + 5% GST"; a shop that claims the
        // GST back counts the price itself and reads "GST 5%".
        let gst = retail_domain::gst::pct(c.gst_rate_bps as _);
        let off = if c.discount_bps > 0 { format!(" less {}%", retail_domain::gst::pct(c.discount_bps as _)) } else { String::new() };
        let theirs = if c.our_cost != c.net_rate {
            format!("{}{off} + {gst}% GST", c.rate.format_inr())
        } else if c.discount_bps > 0 {
            format!("{}{off} · GST {gst}%", c.rate.format_inr())
        } else {
            format!("GST {gst}%")
        };
        let bill = if c.supplier_bill_no.is_empty() { String::new() } else { format!("bill {}", c.supplier_bill_no) };
        let sub = [fmt::date_text(&c.bill_date), bill, theirs].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
        rows.push(ListRow {
            id: i as i32,
            title: c.vendor.clone().into(),
            sub: sub.into(),
            a: c.qty.to_string().into(),
            b: c.our_cost.format_inr().into(),
            c: change.into(),
            kind: kind.into(),
            tag: tag.into(),
            bar: 0.0,
            ..Default::default()
        });
    }
    p.set_cost_rows(fmt::model(rows));
    p.set_history_view(0);
    p.set_history_open(true);
}

/// One line per vendor, most recent first: the last cost price paid and the range over all bills.
pub fn cost_summary(costs: &[retail_store::reports::VendorCost]) -> String {
    if costs.is_empty() {
        return "No vendor bills for this item yet. Costs from opening stock are not listed here.".into();
    }
    let mut seen: Vec<i64> = Vec::new();
    let mut parts = Vec::new();
    for c in costs {
        if seen.contains(&c.vendor_id) {
            continue;
        }
        seen.push(c.vendor_id);
        let mine: Vec<_> = costs.iter().filter(|o| o.vendor_id == c.vendor_id).collect();
        let lo = mine.iter().map(|o| o.our_cost).min().unwrap_or(c.our_cost);
        let hi = mine.iter().map(|o| o.our_cost).max().unwrap_or(c.our_cost);
        let range = if lo == hi { String::new() } else { format!(", {} to {} over {} bills", lo.format_inr(), hi.format_inr(), mine.len()) };
        parts.push(format!("{} last {} on {}{range}", c.vendor, c.our_cost.format_inr(), fmt::date_text(&c.bill_date)));
    }
    // With GST in it when the shop cannot claim the GST back.
    let gst = if costs.iter().any(|c| c.our_cost != c.net_rate) { "with GST" } else { "before GST" };
    format!("Our cost for one, after the vendor's discount, {gst}. {}.", parts.join("; "))
}
