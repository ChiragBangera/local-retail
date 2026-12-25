//! Barcode generator (PRD §7.3b): a QR code or barcode label for anything outside the shop's
//! stock, with any words on it, printed on the label roll set in Tag design. The preview is
//! drawn by the same template that prints. Nothing here is an item: printing a label changes
//! no stock, bill, or book; the store only keeps it on the list to print again.

use std::cell::RefCell;
use std::time::Duration;

use retail_docs::{MIN_BAR_MM, MIN_QR_MODULE_MM, Tag, TagSheet, code_module_mm};
use retail_domain::labels::{Label, MAX_COPIES};
use retail_domain::tags::{MIN_QR, TagCode, TagLayout, TagLines, show_mm};
use retail_store::labels::PrintedLabel;
use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::{Labels, Shared};

/// Pixels per millimetre for the preview: sharp at the size the page shows it.
const PREVIEW_PX_PER_MM: f64 = 10.0;
/// The preview waits this long after a key, so typing never waits for the drawing.
const SETTLE: Duration = Duration::from_millis(150);

thread_local! {
    static PREVIEW: RefCell<Option<slint::Timer>> = const { RefCell::new(None) };
    /// The labels on the Printed before list, in its order.
    static PRINTED: RefCell<Vec<PrintedLabel>> = const { RefCell::new(Vec::new()) };
}

/// The label as typed on the page.
pub fn read(l: &Labels) -> Label {
    Label {
        barcode: l.get_kind() == 1,
        code: l.get_code().trim().to_string(),
        show_code: l.get_show_code(),
        top: l.get_top().to_string(),
        brand: l.get_brand().to_string(),
        item: l.get_item().to_string(),
        sub_item: l.get_sub_item().to_string(),
        model: l.get_model().to_string(),
        size: l.get_size().to_string(),
        colour: l.get_colour().to_string(),
        other: l.get_other().to_string(),
        price: l.get_price().to_string(),
        mrp: l.get_mrp().to_string(),
    }
}

fn fill(l: &Labels, x: &Label) {
    l.set_kind(if x.barcode { 1 } else { 0 });
    l.set_code(x.code.clone().into());
    l.set_show_code(x.show_code);
    l.set_top(x.top.clone().into());
    l.set_brand(x.brand.clone().into());
    l.set_item(x.item.clone().into());
    l.set_sub_item(x.sub_item.clone().into());
    l.set_model(x.model.clone().into());
    l.set_size(x.size.clone().into());
    l.set_colour(x.colour.clone().into());
    l.set_other(x.other.clone().into());
    l.set_price(x.price.clone().into());
    l.set_mrp(x.mrp.clone().into());
}

/// The shop's label roll from Tag design, with this label's kind of code and its lines: a
/// line prints when it has words. A QR code keeps Tag design's size, or takes three quarters
/// of the label's height when the shop's tags are barcodes.
pub fn layout_for(roll: &TagLayout, label: &Label) -> TagLayout {
    let code = if label.barcode { TagCode::Barcode } else { TagCode::Qr };
    let qr = if roll.code == TagCode::Qr { roll.qr } else { ((roll.height * 3 / 4) / 5 * 5).clamp(MIN_QR, roll.max_qr().max(MIN_QR)) };
    let lines = TagLines {
        shop: !label.top.trim().is_empty(),
        brand: !label.brand.trim().is_empty(),
        name: !label.name().is_empty(),
        detail: !label.detail().is_empty(),
        price: !label.price_text().is_empty(),
        mrp: !label.mrp_text().is_empty(),
        code: label.show_code,
    };
    TagLayout { code, qr, lines, ..*roll }
}

/// The label drawn the way the shop's tags are.
pub fn tag_of(label: &Label) -> Tag {
    Tag {
        shop_name: label.top.trim().to_string(),
        brand: label.brand.trim().to_string(),
        name: label.name(),
        detail: label.detail(),
        extra: label.other.trim().to_string(),
        price: label.price_text(),
        mrp: label.mrp_text(),
        code: label.code.trim().to_string(),
        ..Default::default()
    }
}

/// `copies` of the label laid out for the roll, or what to change.
pub fn sheet(roll: &TagLayout, label: &Label, copies: usize) -> Result<TagSheet, String> {
    label.check()?;
    let layout = layout_for(roll, label);
    let tag = tag_of(label).with_code(&layout).map_err(|e| e.to_string())?;
    let module = code_module_mm(&tag, &layout);
    let width = show_mm(layout.width as i32);
    if label.barcode && module < MIN_BAR_MM {
        return Err(format!("This code is too long for a barcode on a {width} mm label: the bars would be too thin to scan. Use fewer characters, or choose QR code."));
    }
    if !label.barcode && module < MIN_QR_MODULE_MM {
        return Err(format!("This code is too long for a QR code on this label: its squares would be too small to scan. Use fewer characters{}.", if label.show_code { ", or untick Print the code as text" } else { "" }));
    }
    Ok(TagSheet::new(&layout, vec![tag; copies.max(1)]))
}

/// "Prints on your label roll: 50.8 × 24 mm, one across."
fn roll_text(roll: &TagLayout) -> String {
    let across = match roll.across {
        1 => "one across".to_string(),
        n => format!("{n} across"),
    };
    format!("Prints on your label roll: {} × {} mm, {across}. The roll is set in Settings → Printers → Tag design.", show_mm(roll.width as i32), show_mm(roll.height as i32))
}

/// A typed number of labels.
fn copies_of(text: &str) -> Result<i64, String> {
    let n = text.trim().parse::<i64>().unwrap_or(0);
    if (1..=MAX_COPIES).contains(&n) { Ok(n) } else { Err(format!("Type how many labels to print, 1 to {MAX_COPIES}.")) }
}

/// What the code on the page already means elsewhere: an item in the shop (scanning the label
/// at the counter would sell it), or another label printed before.
fn warning(ctx: &Shared, label: &Label) -> String {
    let store = ctx.store.borrow();
    let code = label.code.trim();
    if code.is_empty() {
        return String::new();
    }
    if let Ok(Some(v)) = store.find_by_code(code) {
        let detail = [v.size.as_str(), v.color.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" · ");
        let item = if detail.is_empty() { v.product_name.clone() } else { format!("{} · {detail}", v.product_name) };
        return format!("This code is the shop's item {item}. Scanned at the counter, this label would sell that item at {}. Press New code for a code of its own.", v.price.format_inr_short());
    }
    match store.label_with_code(label) {
        Ok(Some(p)) => format!("A different label printed before has this code: {}. Both would scan the same. Press New code for a code of its own.", p.label.title()),
        _ => String::new(),
    }
}

/// Draws the preview and says what is wrong, as typed now.
fn show(ctx: &Shared) {
    let ui = ctx.ui();
    let l = ui.global::<Labels>();
    let label = read(&l);
    let roll = ctx.store.borrow().tag_layout().unwrap_or_default();
    l.set_roll(roll_text(&roll).into());
    l.set_warning(warning(ctx, &label).into());
    // The preview shows the first row as it prints: as many labels as fit across, up to how
    // many are asked for.
    let n = copies_of(&l.get_copies()).unwrap_or(1).min(roll.across as i64) as usize;
    let drawn = sheet(&roll, &label, n).and_then(|s| crate::print::renderer().lock().map_err(|_| "renderer busy".to_string())?.tags_picture(&s, PREVIEW_PX_PER_MM).map_err(|e| e.to_string()));
    match drawn {
        Ok(p) => {
            let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(p.width, p.height);
            for (px, c) in buf.make_mut_slice().iter_mut().zip(p.rgba.chunks_exact(4)) {
                *px = Rgba8Pixel { r: c[0], g: c[1], b: c[2], a: c[3] };
            }
            l.set_picture(Image::from_rgba8_premultiplied(buf));
            l.set_picture_width(p.width as f32 / 2.0);
            l.set_picture_height(p.height as f32 / 2.0);
            l.set_error("".into());
        }
        Err(e) => l.set_error(e.into()),
    }
}

/// The list, the preview, and messages straight away (the self-test, which runs no timers).
pub fn refresh_now(ctx: &Shared) {
    show_printed(ctx);
    show(ctx);
}

/// After a change: the preview a moment later, once typing pauses.
fn changed(ctx: &Shared) {
    let c = ctx.clone();
    PREVIEW.with(|t| {
        let mut t = t.borrow_mut();
        let timer = t.get_or_insert_with(slint::Timer::default);
        timer.start(slint::TimerMode::SingleShot, SETTLE, move || show(&c));
    });
}

fn show_printed(ctx: &Shared) {
    let list = ctx.store.borrow().printed_labels().unwrap_or_default();
    let rows: Vec<crate::PrintedLabelRow> = list
        .iter()
        .map(|p| {
            let kind = if p.label.barcode { "Barcode" } else { "QR code" };
            let day = crate::fmt::date_text(p.printed_at.get(..10).unwrap_or(""));
            crate::PrintedLabelRow {
                title: p.label.title().into(),
                sub: format!("{kind} {} · {} · last {day}", crate::fmt::short_code(&p.label.code), crate::fmt::plural(p.copies, "label", "labels")).into(),
            }
        })
        .collect();
    PRINTED.with(|x| *x.borrow_mut() = list);
    ctx.ui().global::<Labels>().set_printed(crate::fmt::model(rows));
}

/// Opening the page: the label typed last is still there; an empty one gets a new code.
fn refresh(ctx: &Shared) {
    let ui = ctx.ui();
    let l = ui.global::<Labels>();
    if l.get_code().trim().is_empty() {
        l.set_code(ctx.store.borrow().next_label_code("").unwrap_or_default().into());
    }
    show_printed(ctx);
    show(ctx);
}

fn new_code(ctx: &Shared) {
    let ui = ctx.ui();
    let l = ui.global::<Labels>();
    let code = ctx.store.borrow().next_label_code(&l.get_code()).unwrap_or_default();
    l.set_code(code.into());
    show(ctx);
}

/// A new label: every box empty, a new code, QR or barcode and the code line as they were.
fn clear(ctx: &Shared) {
    let ui = ctx.ui();
    let l = ui.global::<Labels>();
    let keep = read(&l);
    fill(&l, &Label { barcode: keep.barcode, show_code: keep.show_code, ..Default::default() });
    l.set_copies("1".into());
    l.set_code(ctx.store.borrow().next_label_code(&keep.code).unwrap_or_default().into());
    show(ctx);
    ui.global::<crate::Nav>().invoke_go("lb-brand".into());
}

fn print(ctx: &Shared) {
    let ui = ctx.ui();
    let l = ui.global::<Labels>();
    let label = read(&l);
    let copies = match copies_of(&l.get_copies()) {
        Ok(n) => n,
        Err(e) => {
            l.set_error(e.into());
            return ui.global::<crate::Nav>().invoke_go("lb-copies".into());
        }
    };
    let roll = ctx.store.borrow().tag_layout().unwrap_or_default();
    let s = match sheet(&roll, &label, copies as usize) {
        Ok(s) => s,
        Err(e) => {
            // A box with too many words is named in the message; anything else is the code's.
            let about_words = label.check().err().is_some_and(|m| m.contains("too long for a label"));
            l.set_error(e.into());
            if !about_words {
                ui.global::<crate::Nav>().invoke_go("lb-code".into());
            }
            return;
        }
    };
    l.set_error("".into());
    if !crate::print::print_tag_sheet(ctx, &s, "labels", &crate::fmt::plural(copies, "label", "labels")) {
        return;
    }
    let user = ctx.actor();
    let kept = ctx.store.borrow_mut().label_printed(&user, &label, copies);
    if let Err(e) = kept {
        l.set_error(format!("The labels went to the printer, but could not be kept on the list: {e}").into());
    }
    show_printed(ctx);
    show(ctx);
}

/// A label from the list, back in the boxes to print again.
fn use_printed(ctx: &Shared, i: usize) {
    let Some(p) = PRINTED.with(|x| x.borrow().get(i).cloned()) else { return };
    let ui = ctx.ui();
    let l = ui.global::<Labels>();
    fill(&l, &p.label);
    l.set_copies("1".into());
    show(ctx);
    ui.global::<crate::Nav>().invoke_go("lb-copies".into());
}

fn forget(ctx: &Shared, i: usize) {
    let Some(p) = PRINTED.with(|x| x.borrow().get(i).cloned()) else { return };
    let user = ctx.actor();
    let r = ctx.store.borrow_mut().forget_label(&user, p.id);
    match r {
        Ok(()) => ctx.toast(format!("{} is off the list", p.label.title()), "success"),
        Err(e) => ctx.toast(e.to_string(), "danger"),
    }
    show_printed(ctx);
    show(ctx);
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let l = ui.global::<Labels>();
    ctx.on_page("barcodes", refresh);
    let c = ctx.clone();
    l.on_changed(move || changed(&c));
    let c = ctx.clone();
    l.on_new_code(move || new_code(&c));
    let c = ctx.clone();
    l.on_clear(move || clear(&c));
    let c = ctx.clone();
    l.on_print(move || print(&c));
    let c = ctx.clone();
    l.on_use_printed(move |i| use_printed(&c, i.max(0) as usize));
    let c = ctx.clone();
    l.on_forget(move |i| forget(&c, i.max(0) as usize));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label() -> Label {
        Label { code: "9900000001".into(), show_code: true, brand: "Meera".into(), item: "Blouse".into(), size: "38".into(), colour: "Maroon".into(), price: "450".into(), ..Default::default() }
    }

    #[test]
    fn a_label_prints_on_the_shops_roll_with_only_its_lines() {
        let roll = TagLayout::default();
        let l = layout_for(&roll, &label());
        assert_eq!((l.width, l.height, l.across, l.nudge_y, l.code), (roll.width, roll.height, roll.across, roll.nudge_y, TagCode::Qr));
        assert!(l.lines.brand && l.lines.name && l.lines.detail && l.lines.price && l.lines.code && !l.lines.shop && !l.lines.mrp);
        let t = tag_of(&label());
        assert_eq!((t.name.as_str(), t.detail.as_str(), t.price.as_str(), t.shop_name.as_str()), ("Blouse", "38 · Maroon", "₹450", ""));
        // A barcode roll still gives a QR label a QR size that fits.
        let bar_roll = TagLayout { code: TagCode::Barcode, ..roll };
        let q = layout_for(&bar_roll, &label());
        assert!(q.code == TagCode::Qr && q.qr >= MIN_QR && q.qr <= bar_roll.max_qr());
        assert_eq!(layout_for(&roll, &Label { barcode: true, ..label() }).code, TagCode::Barcode);
    }

    #[test]
    fn a_code_too_long_to_scan_is_refused() {
        let roll = TagLayout::default();
        assert_eq!(sheet(&roll, &label(), 3).unwrap().tags.len(), 3);
        assert!(sheet(&roll, &Label { barcode: true, ..label() }, 1).is_ok());
        // Thirty letters make bars too thin on a 50.8 mm label.
        let long = Label { barcode: true, code: "ABCDEFGHIJKLMNOPQRSTUVWXYZABCD".into(), ..label() };
        assert!(sheet(&roll, &long, 1).unwrap_err().contains("too long for a barcode on a 50.8 mm label"));
        // A web address fits a QR code.
        assert!(sheet(&roll, &Label { code: "https://example.com/shop/blouse-38-maroon".into(), ..label() }, 1).is_ok());
        // 150 characters on a small QR code would not scan.
        let small = TagLayout { qr: 100, ..roll };
        assert!(sheet(&small, &Label { code: "x".repeat(150), ..label() }, 1).unwrap_err().contains("too long for a QR code"));
        assert!(copies_of("0").is_err() && copies_of("501").is_err() && copies_of(" 12 ") == Ok(12));
    }
}

/// The labels exactly as the label printer gets them (its TSPL dots, read back), one PNG each,
/// for checking with a real decoder that they scan: `LABELS_SAMPLE_DIR=<dir> cargo test -p
/// retail_app labels_as_printed`. Without the folder it only checks the jobs are made.
#[cfg(test)]
mod printed {
    use super::*;

    #[test]
    fn labels_as_printed() {
        let dir = std::env::var("LABELS_SAMPLE_DIR").ok();
        let roll = TagLayout::default();
        let base = Label { show_code: true, brand: "Meera".into(), item: "Blouse".into(), size: "38".into(), colour: "Maroon".into(), price: "450".into(), ..Default::default() };
        let samples: Vec<(&str, Label, TagLayout)> = vec![
            ("qr-made", Label { code: "9900000001".into(), ..base.clone() }, roll),
            ("bar-made", Label { barcode: true, code: "9900000001".into(), ..base.clone() }, roll),
            ("bar-words", Label { barcode: true, code: "BLOUSE-38".into(), ..base.clone() }, roll),
            ("qr-address", Label { code: "https://example.com/meera/blouse/38/maroon?season=2026".into(), ..base.clone() }, roll),
            ("qr-150", Label { code: "A".repeat(75) + &"b".repeat(75), ..base.clone() }, roll),
            ("qr-only-code", Label { code: "9900000002".into(), show_code: true, ..Default::default() }, roll),
            ("bar-two-across", Label { barcode: true, code: "9900000003".into(), ..base.clone() }, TagLayout { across: 2, gap: 30, ..roll }),
            ("qr-upside-down", Label { code: "9900000004".into(), ..base.clone() }, TagLayout { upside_down: true, ..roll }),
            ("bar-every-box", Label { barcode: true, ..Label { code: "9900000005".into(), show_code: true, top: "Made to Order".into(), brand: "Lakshmi Handlooms".into(), item: "Saree".into(), sub_item: "Kanjivaram".into(), colour: "GOLD".into(), price: "8500".into(), mrp: "9900".into(), other: "Pure Silk".into(), ..Default::default() } }, roll),
            ("qr-every-box", Label { code: "9900000005".into(), show_code: true, top: "Made to Order".into(), brand: "Lakshmi Handlooms".into(), item: "Saree".into(), sub_item: "Kanjivaram".into(), colour: "GOLD".into(), price: "8500".into(), mrp: "9900".into(), other: "Pure Silk".into(), ..Default::default() }, roll),
        ];
        // The longest codes a barcode may carry on the shop's roll, letters and digits: the
        // limit must still scan.
        let longest = |digits: bool| {
            (1..=30)
                .map(|n| if digits { "9".repeat(n) } else { "MEERABLOUSEMAROONSILKXYZ1234".chars().cycle().take(n).collect() })
                .filter(|code: &String| sheet(&roll, &Label { barcode: true, code: code.clone(), ..base.clone() }, 1).is_ok())
                .last()
                .unwrap()
        };
        let (letters, digits) = (longest(false), longest(true));
        assert!(letters.len() >= 10 && digits.len() >= 20, "{letters} {digits}");
        eprintln!("longest barcode on the roll: {} letters, {} digits", letters.len(), digits.len());
        let mut samples = samples;
        samples.push(("bar-longest-letters", Label { barcode: true, code: letters, ..base.clone() }, roll));
        samples.push(("bar-longest-digits", Label { barcode: true, code: digits, ..base.clone() }, roll));
        let r = crate::print::renderer().lock().unwrap();
        for (name, label, roll) in samples {
            let s = sheet(&roll, &label, roll.across as usize).unwrap_or_else(|e| panic!("{name}: {e}"));
            let job = r.prepare(retail_docs::PrintDoc::Tags(&s)).unwrap().tspl(retail_docs::tspl::Feed::Steps, retail_docs::tspl::Heat::DARK).unwrap();
            let rows = retail_docs::tspl::decode(&job).unwrap();
            assert_eq!(rows.len(), 1, "{name}");
            let Some(dir) = &dir else { continue };
            let b = &rows[0];
            // White margin round the label, as it sits on the roll.
            let pad = 40u32;
            let (w, h) = (b.width + 2 * pad, b.height + 2 * pad);
            let mut rgba = vec![255u8; (w * h * 4) as usize];
            for y in 0..b.height {
                for x in 0..b.width {
                    let byte = b.bits[(y * b.width / 8 + x / 8) as usize];
                    if byte & (0x80 >> (x % 8)) != 0 {
                        let i = (((y + pad) * w + x + pad) * 4) as usize;
                        rgba[i..i + 3].copy_from_slice(&[0, 0, 0]);
                    }
                }
            }
            crate::snapshot::write_png(&std::path::PathBuf::from(format!("{dir}/{name}.png")), w, h, &rgba).unwrap();
            std::fs::write(format!("{dir}/{name}.txt"), &label.code).unwrap();
        }
    }
}
