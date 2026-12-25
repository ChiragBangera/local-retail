//! Tag design (PRD §7.3, switch-over module §3a): Settings → Printers → Tag design…, owner
//! only. The preview is drawn by the same template that prints; a test tag and a scan box
//! check the printer and the scanner together.

use retail_docs::tspl::{Feed, Heat};
use retail_domain::tags::{SIZE_PRESETS, TagCode, TagLayout, TagLines, parse_mm, show_mm};
use slint::{ComponentHandle, Image, Model, Rgba8Pixel, SharedPixelBuffer};

use crate::{Shared, Tags};

/// What the test tag's code says when scanned. Never an item's code.
pub const TEST_CODE: &str = "TAG-TEST-2580";

/// Pixels per millimetre for the preview: sharp at the size the dialog shows it.
const PREVIEW_PX_PER_MM: f64 = 10.0;

fn mm_field(text: &str, what: &str) -> Result<i32, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(0);
    }
    parse_mm(t).ok_or_else(|| format!("Type the {what} in millimetres, like 50.8"))
}

fn positive(text: &str, what: &str) -> Result<u32, String> {
    let v = mm_field(text, what)?;
    if v <= 0 {
        return Err(format!("Type the {what} in millimetres, like 50.8"));
    }
    Ok(v as u32)
}

/// The design as typed in the dialog, checked.
pub fn layout_from_ui(t: &Tags) -> Result<TagLayout, String> {
    let code = if t.get_code() == 1 { TagCode::Barcode } else { TagCode::Qr };
    let layout = TagLayout {
        width: positive(&t.get_width(), "label width")?,
        height: positive(&t.get_height(), "label height")?,
        across: (t.get_across().clamp(0, 2) + 1) as u32,
        gap: if t.get_across() > 0 { mm_field(&t.get_gap(), "gap")?.max(0) as u32 } else { 0 },
        gap_down: mm_field(&t.get_gap_down(), "gap down the roll")?.max(0) as u32,
        code,
        qr: if code == TagCode::Qr { positive(&t.get_qr(), "QR size")? } else { TagLayout::default().qr },
        lines: TagLines {
            shop: t.get_show_shop(),
            brand: t.get_show_brand(),
            name: t.get_show_name(),
            detail: t.get_show_detail(),
            price: t.get_show_price(),
            mrp: t.get_show_mrp(),
            code: t.get_show_code(),
        },
        upside_down: t.get_upside_down(),
        nudge_x: mm_field(&t.get_nudge_x(), "move right")?,
        nudge_y: mm_field(&t.get_nudge_y(), "move down")?,
    };
    layout.validate()?;
    Ok(layout)
}

fn fill_ui(t: &Tags, l: &TagLayout) {
    t.set_width(show_mm(l.width as i32).into());
    t.set_height(show_mm(l.height as i32).into());
    t.set_across(l.across.clamp(1, 3) as i32 - 1);
    t.set_gap(show_mm(l.gap as i32).into());
    t.set_gap_down(show_mm(l.gap_down as i32).into());
    t.set_code(if l.code == TagCode::Barcode { 1 } else { 0 });
    t.set_qr(show_mm(l.qr as i32).into());
    t.set_show_shop(l.lines.shop);
    t.set_show_brand(l.lines.brand);
    t.set_show_name(l.lines.name);
    t.set_show_detail(l.lines.detail);
    t.set_show_price(l.lines.price);
    t.set_show_mrp(l.lines.mrp);
    t.set_show_code(l.lines.code);
    t.set_upside_down(l.upside_down);
    t.set_nudge_x(if l.nudge_x == 0 { String::new() } else { show_mm(l.nudge_x) }.into());
    t.set_nudge_y(if l.nudge_y == 0 { String::new() } else { show_mm(l.nudge_y) }.into());
}

/// The other details ticked in the Tag design window, by key.
fn chosen(t: &Tags) -> Vec<String> {
    let m = t.get_extras();
    (0..m.row_count()).filter_map(|i| m.row_data(i)).filter(|c| c.on).map(|c| c.key.to_string()).collect()
}

/// Shows the details that can print on tags, ticked as saved.
fn fill_extras(ctx: &Shared, t: &Tags) {
    let store = ctx.store.borrow();
    let on = store.tag_details().unwrap_or_default();
    let rows: Vec<crate::TagChoice> = store
        .tag_detail_choices()
        .unwrap_or_default()
        .into_iter()
        .map(|(key, label)| crate::TagChoice { on: on.contains(&key), key: key.into(), label: label.into() })
        .collect();
    t.set_extras(std::rc::Rc::new(slint::VecModel::from(rows)).into());
}

/// The sample item on the preview and the test tag, with a value of each other detail
/// `extras` chooses.
fn sample(ctx: &Shared, layout: &TagLayout, extras: &[String]) -> Result<retail_docs::Tag, String> {
    let shop = ctx.store.borrow().company().map(|c| c.name).unwrap_or_default();
    let extra = ctx.store.borrow().tag_detail_sample(extras).unwrap_or_default();
    retail_docs::Tag {
        shop_name: shop,
        brand: "Brand".into(),
        name: "Test tag".into(),
        detail: "M · Blue".into(),
        extra,
        price: "₹999".into(),
        mrp: "MRP ₹1,299".into(),
        code: TEST_CODE.into(),
        ..Default::default()
    }
    .with_code(layout)
    .map_err(|e| e.to_string())
}

/// One row of sample tags, as the printer gets it.
pub fn picture(ctx: &Shared, layout: &TagLayout) -> Result<retail_docs::TagPicture, String> {
    let extras = chosen(&ctx.ui().global::<Tags>());
    let tag = sample(ctx, layout, &extras)?;
    let sheet = retail_docs::TagSheet::new(layout, vec![tag; layout.across as usize]);
    crate::print::renderer().lock().map_err(|_| "renderer busy".to_string())?.tags_picture(&sheet, PREVIEW_PX_PER_MM).map_err(|e| e.to_string())
}

fn show_picture(ctx: &Shared, layout: &TagLayout) {
    let ui = ctx.ui();
    let t = ui.global::<Tags>();
    t.set_qr_help(format!("{} to {} mm", show_mm(retail_domain::tags::MIN_QR as i32), show_mm(layout.max_qr().max(retail_domain::tags::MIN_QR) as i32)).into());
    match picture(ctx, layout) {
        Ok(p) => {
            let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(p.width, p.height);
            for (px, c) in buf.make_mut_slice().iter_mut().zip(p.rgba.chunks_exact(4)) {
                *px = Rgba8Pixel { r: c[0], g: c[1], b: c[2], a: c[3] };
            }
            t.set_picture(Image::from_rgba8_premultiplied(buf));
            t.set_picture_width(p.width as f32 / 2.0);
            t.set_picture_height(p.height as f32 / 2.0);
            let row = layout.row_width();
            t.set_picture_note(
                if layout.across > 1 {
                    format!("{} labels across, {} mm wide in all. The preview keeps the shape; the tag prints at its real size.", layout.across, show_mm(row as i32))
                } else {
                    "The preview keeps the shape; the tag prints at its real size.".to_string()
                }
                .into(),
            );
            t.set_error("".into());
        }
        Err(e) => t.set_error(e.into()),
    }
}

/// The line on the Printers panel.
pub fn refresh_summary(ctx: &Shared) {
    let summary = ctx.store.borrow().tag_layout().map(|l| l.summary()).unwrap_or_default();
    ctx.ui().global::<Tags>().set_summary(summary.into());
}

pub fn open(ctx: &Shared) {
    let layout = ctx.store.borrow().tag_layout().unwrap_or_default();
    let ui = ctx.ui();
    let t = ui.global::<Tags>();
    fill_ui(&t, &layout);
    fill_extras(ctx, &t);
    t.set_error("".into());
    t.set_scan("".into());
    t.set_scan_result("".into());
    show_picture(ctx, &layout);
    t.set_open(true);
}

fn changed(ctx: &Shared) {
    let ui = ctx.ui();
    let t = ui.global::<Tags>();
    match layout_from_ui(&t) {
        Ok(layout) => show_picture(ctx, &layout),
        Err(e) => {
            t.set_error(e.into());
            t.set_picture_note("The preview shows the last design that fits. Fix this to see the new one.".into());
        }
    }
}

/// A common label size: the QR code is set to about three fifths of the height.
fn preset(ctx: &Shared, i: usize) {
    let Some(&(w, h)) = SIZE_PRESETS.get(i) else { return };
    let ui = ctx.ui();
    let t = ui.global::<Tags>();
    t.set_width(show_mm(w as i32).into());
    t.set_height(show_mm(h as i32).into());
    let probe = TagLayout { width: w, height: h, ..TagLayout::default() };
    let qr = ((h * 3 / 4) / 5 * 5).clamp(retail_domain::tags::MIN_QR, probe.max_qr());
    t.set_qr(show_mm(qr as i32).into());
    changed(ctx);
}

fn save(ctx: &Shared) {
    let ui = ctx.ui();
    let t = ui.global::<Tags>();
    let layout = match layout_from_ui(&t) {
        Ok(l) => l,
        Err(e) => return t.set_error(e.into()),
    };
    let user = ctx.actor();
    let extras = chosen(&t);
    let r = ctx.store.borrow_mut().save_tag_layout(&user, &layout);
    let r = r.and_then(|()| ctx.store.borrow_mut().save_tag_details(&user, &extras));
    match r {
        Ok(()) => {
            t.set_open(false);
            refresh_summary(ctx);
            ctx.toast(format!("Tag design saved: {}", layout.summary()), "success");
        }
        Err(e) => t.set_error(e.to_string().into()),
    }
}

/// Prints one row of sample tags with the design as typed (saved or not) on the price tag
/// printer.
/// A test sticker in the saved design on `printer` (empty: the system default), from the
/// Printers panel.
/// `done` hears how it went.
pub fn test_sticker(ctx: &Shared, printer: &str, tspl: Option<(Feed, Heat)>, done: impl FnOnce(&Shared, Result<(), String>) + Send + 'static) {
    let layout = match ctx.store.borrow().tag_layout() {
        Ok(l) => l,
        Err(e) => return done(ctx, Err(e.to_string())),
    };
    let extras = ctx.store.borrow().tag_details().unwrap_or_default();
    let tag = match sample(ctx, &layout, &extras) {
        Ok(t) => t,
        Err(e) => return done(ctx, Err(e)),
    };
    let sheet = retail_docs::TagSheet::new(&layout, vec![tag; layout.across as usize]);
    let job = crate::print::Job { doc: crate::print::Doc::Tags(sheet), printer: printer.to_string(), name: "sticker-test".into(), thermal: None, tspl };
    crate::print::print_later(ctx, job, move |c, sent| done(c, sent.map(|_| ()).map_err(|u| u.why())));
}

pub fn test_print(ctx: &Shared) {
    let ui = ctx.ui();
    let t = ui.global::<Tags>();
    let layout = match layout_from_ui(&t) {
        Ok(l) => l,
        Err(e) => return t.set_error(e.into()),
    };
    let tags = match sample(ctx, &layout, &chosen(&t)) {
        Ok(tag) => vec![tag; layout.across as usize],
        Err(e) => return t.set_error(e.into()),
    };
    t.set_scan("".into());
    t.set_scan_result("".into());
    crate::print::print_tag_sheet(ctx, &retail_docs::TagSheet::new(&layout, tags), "tag-test", "test tag");
}

/// What the scanner typed after scanning the test tag.
pub fn scan_result(code: TagCode, scanned: &str) -> (String, &'static str) {
    let s = scanned.trim();
    if s.is_empty() {
        return (String::new(), "");
    }
    if s == TEST_CODE {
        let what = if code == TagCode::Qr { "QR codes" } else { "barcodes" };
        return (format!("The scanner read the test tag. It reads {what}, so these tags will scan at the counter."), "success");
    }
    if s.eq_ignore_ascii_case(TEST_CODE) {
        return ("The scanner read the tag but changed the capitals. Check the scanner's Caps Lock or keyboard setting.".into(), "warning");
    }
    ("That is not the test tag's code. Print a test tag and scan that one.".into(), "danger")
}

/// How many pieces wait for a new tag (switch-over module §3), for Add product's banner.
pub fn waiting_pieces(ctx: &Shared) -> i64 {
    ctx.store.borrow().tags_waiting_pieces().unwrap_or(0)
}

/// Tags for a quantity: one per piece, and one for a length of fabric.
fn pieces(qty: retail_domain::Qty) -> i64 {
    ((qty.milli() + 999) / 1000).max(1)
}

pub fn refresh_waiting(ctx: &Shared) {
    let n = waiting_pieces(ctx);
    let text = if n == 0 { String::new() } else { format!("{} for a QR tag: new pieces from vendor bills, or no old tag of their own.", crate::fmt::plural(n, "piece waits", "pieces wait")) };
    ctx.ui().global::<crate::Products>().set_tags_waiting(text.into());
}

/// Opens Print tags for the waiting tags (new pieces from vendor bills), one line per size and
/// colour with one tag per piece to start; printing takes them off the list.
pub fn print_waiting(ctx: &Shared) {
    let waiting = ctx.store.borrow().tags_to_print().unwrap_or_default();
    if waiting.is_empty() {
        return ctx.toast("No tags are waiting to print", "info");
    }
    let mut lines: Vec<(i64, i64)> = Vec::new();
    let mut line_of: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    for w in &waiting {
        match line_of.get(&w.variant_id) {
            Some(&i) => lines[i].1 += pieces(w.qty),
            None => {
                line_of.insert(w.variant_id, lines.len());
                lines.push((w.variant_id, pieces(w.qty)));
            }
        }
    }
    let ids = waiting.iter().map(|w| w.id).collect();
    open_print(ctx, "Print the new tags", "One tag for each piece that came. Change a number to print fewer or more; Not now keeps them waiting.", &lines, ids, "tags-waiting");
}

/// Opens Print tags for one size and colour of a product, one tag to start.
pub fn print_variant(ctx: &Shared, variant_id: i64) {
    open_print(ctx, "Print tags", "", &[(variant_id, 1)], vec![], "tags");
}

/// Opens Print tags for every size and colour of a product still sold, one tag each to start.
pub fn print_product(ctx: &Shared, product_id: i64) {
    let vids: Vec<(i64, i64)> = ctx.store.borrow().product_variants(product_id).unwrap_or_default().into_iter().filter(|v| v.active).map(|v| (v.variant_id, 1)).collect();
    open_print(ctx, "Print tags", "Type how many tags each size and colour needs; 0 prints none.", &vids, vec![], "tags");
}

/// Opens Print tags for a vendor bill already in stock: one tag per piece on the bill to start.
pub fn print_bill(ctx: &Shared, lines: &[(i64, i64)]) {
    open_print(ctx, "Print this bill's tags", "One tag for each piece on the bill. Change a number to print fewer or more.", lines, vec![], "tags-bill");
}

/// What Print tags will print: the sizes and colours with how many tags, the waiting tags it
/// takes off the list once printed, and the file name if it opens to print by hand.
struct Pending {
    lines: Vec<(i64, String, String, i64)>,
    waiting: Vec<i64>,
    file: &'static str,
}

thread_local! {
    static PENDING: std::cell::RefCell<Option<Pending>> = const { std::cell::RefCell::new(None) };
}

fn open_print(ctx: &Shared, title: &str, note: &str, lines: &[(i64, i64)], waiting: Vec<i64>, file: &'static str) {
    let store = ctx.store.borrow();
    let lines = lines
        .iter()
        .filter_map(|(vid, n)| {
            let v = store.variant(*vid).ok()?;
            let detail = [(!v.size.is_empty()).then(|| format!("Size {}", v.size)), (!v.color.is_empty()).then(|| v.color.clone()), Some(v.sku.clone())].into_iter().flatten().collect::<Vec<_>>().join(" · ");
            Some((*vid, v.product_name.clone(), detail, *n))
        })
        .collect();
    drop(store);
    PENDING.with(|p| *p.borrow_mut() = Some(Pending { lines, waiting, file }));
    let ui = ctx.ui();
    let t = ui.global::<crate::TagPrint>();
    t.set_title(title.into());
    t.set_note(note.into());
    t.set_error("".into());
    show_lines(ctx);
    t.set_open(true);
}

fn show_lines(ctx: &Shared) {
    let ui = ctx.ui();
    let t = ui.global::<crate::TagPrint>();
    PENDING.with(|p| {
        let p = p.borrow();
        let Some(p) = p.as_ref() else { return };
        let rows: Vec<crate::TagLine> = p.lines.iter().map(|(_, name, detail, n)| crate::TagLine { name: name.clone().into(), detail: detail.clone().into(), count: n.to_string().into() }).collect();
        t.set_lines(crate::fmt::model(rows));
        let total: i64 = p.lines.iter().map(|l| l.3).sum();
        t.set_total(crate::fmt::plural(total, "tag", "tags").into());
    });
}

/// A typed count: empty is none; at most 500 tags a line.
fn count_of(text: &str) -> Option<i64> {
    let t = text.trim();
    if t.is_empty() {
        return Some(0);
    }
    t.parse::<i64>().ok().filter(|n| (0..=500).contains(n))
}

fn print_pending(ctx: &Shared) {
    let ui = ctx.ui();
    let t = ui.global::<crate::TagPrint>();
    let Some(p) = PENDING.with(|p| p.borrow_mut().take()) else { return };
    let total: i64 = p.lines.iter().map(|l| l.3).sum();
    let user = ctx.actor();
    if total == 0 {
        if p.waiting.is_empty() {
            t.set_error("Type how many tags to print on at least one line.".into());
            PENDING.with(|x| *x.borrow_mut() = Some(p));
            return;
        }
        let _ = ctx.store.borrow_mut().mark_tags_printed(&user, &p.waiting);
        t.set_open(false);
        refresh_waiting(ctx);
        return ctx.toast("No tags printed. They are off the waiting list.", "success");
    }
    let store = ctx.store.borrow();
    let (Ok(layout), Ok(company)) = (store.tag_layout(), store.company()) else { return };
    let extras = store.tag_details().unwrap_or_default();
    let mut tags = Vec::new();
    for (vid, name, _, n) in &p.lines {
        if *n == 0 {
            continue;
        }
        let Ok(v) = store.variant(*vid) else { continue };
        let mut tag = crate::print::item_tag(&v, &company.name);
        tag.extra = store.tag_detail_line(v.product_id, &extras).unwrap_or_default();
        match tag.with_code(&layout) {
            Ok(tag) => tags.extend(std::iter::repeat_n(tag, *n as usize)),
            Err(e) => {
                drop(store);
                t.set_error(format!("{name}: {e}").into());
                PENDING.with(|x| *x.borrow_mut() = Some(p));
                return;
            }
        }
    }
    drop(store);
    let sheet = retail_docs::TagSheet::new(&layout, tags);
    if crate::print::print_tag_sheet(ctx, &sheet, p.file, &crate::fmt::plural(total, "tag", "tags")) {
        if !p.waiting.is_empty() {
            let _ = ctx.store.borrow_mut().mark_tags_printed(&user, &p.waiting);
        }
        t.set_open(false);
    } else {
        PENDING.with(|x| *x.borrow_mut() = Some(p));
    }
    refresh_waiting(ctx);
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let tp = ui.global::<crate::TagPrint>();
    let c = ctx.clone();
    tp.on_count(move |i, text| {
        let ui = c.ui();
        let t = ui.global::<crate::TagPrint>();
        match count_of(&text) {
            Some(n) => {
                PENDING.with(|p| {
                    if let Some(l) = p.borrow_mut().as_mut().and_then(|p| p.lines.get_mut(i as usize)) {
                        l.3 = n;
                    }
                });
                // Kept in the list too: only the lines on screen are made, and a line made
                // again after scrolling shows what was typed (2026-11-28).
                use slint::Model;
                let rows = t.get_lines();
                if let Some(mut row) = rows.row_data(i.max(0) as usize) {
                    row.count = text.clone();
                    rows.set_row_data(i.max(0) as usize, row);
                }
                t.set_error("".into());
                let total: i64 = PENDING.with(|p| p.borrow().as_ref().map(|p| p.lines.iter().map(|l| l.3).sum()).unwrap_or(0));
                t.set_total(crate::fmt::plural(total, "tag", "tags").into());
            }
            None => t.set_error("Type a number of tags from 0 to 500.".into()),
        }
    });
    let c = ctx.clone();
    tp.on_all(move |text| {
        let n = count_of(&text).unwrap_or(1);
        PENDING.with(|p| {
            if let Some(p) = p.borrow_mut().as_mut() {
                p.lines.iter_mut().for_each(|l| l.3 = n);
            }
        });
        show_lines(&c);
    });
    let c = ctx.clone();
    tp.on_print(move || print_pending(&c));
    let t = ui.global::<Tags>();
    ctx.on_page("settings", refresh_summary);
    let c = ctx.clone();
    t.on_open_design(move || open(&c));
    ctx.on_page("product-new", refresh_waiting);
    let c = ctx.clone();
    ui.global::<crate::Products>().on_print_waiting_tags(move || print_waiting(&c));
    let c = ctx.clone();
    t.on_changed(move || changed(&c));
    let c = ctx.clone();
    t.on_toggle_extra(move |i, on| {
        let ui = c.ui();
        let t = ui.global::<Tags>();
        let m = t.get_extras();
        if let Some(mut row) = m.row_data(i as usize) {
            row.on = on;
            m.set_row_data(i as usize, row);
        }
        changed(&c);
    });
    let c = ctx.clone();
    t.on_preset(move |i| preset(&c, i.max(0) as usize));
    let c = ctx.clone();
    t.on_save(move || save(&c));
    let c = ctx.clone();
    t.on_test_print(move || test_print(&c));
    let c = ctx.clone();
    t.on_scan_done(move |text| {
        let ui = c.ui();
        let t = ui.global::<Tags>();
        let code = if t.get_code() == 1 { TagCode::Barcode } else { TagCode::Qr };
        let (msg, kind) = scan_result(code, &text);
        t.set_scan_result(msg.into());
        t.set_scan_kind(kind.into());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scan_box_says_what_the_scanner_did() {
        assert_eq!(scan_result(TagCode::Qr, TEST_CODE).1, "success");
        assert!(scan_result(TagCode::Qr, TEST_CODE).0.contains("QR codes"));
        assert!(scan_result(TagCode::Barcode, &format!(" {TEST_CODE}\n")).0.contains("barcodes"));
        assert_eq!(scan_result(TagCode::Qr, &TEST_CODE.to_lowercase()).1, "warning");
        assert_eq!(scan_result(TagCode::Qr, "200000000017").1, "danger");
        assert_eq!(scan_result(TagCode::Qr, "  ").1, "");
    }
}
