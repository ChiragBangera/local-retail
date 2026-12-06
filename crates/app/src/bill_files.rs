//! Photos and PDFs of vendor bills on screen (PRD §9.1, §9.3): attached while the bill is
//! entered (kept with the draft when it is saved), looked at again from Add stock or a
//! vendor's statement, opened in the computer's own viewer, and saved as a copy for the
//! accountant. Photos are made smaller here, before the store keeps them, so backups stay
//! small (§20.2): at most 2000 pixels on the long side, as a JPG.

use std::cell::RefCell;
use std::io::Cursor;
use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageDecoder, ImageReader, Limits};
use retail_store::bill_files::{BillFile, FileKind, HEIC_PHOTO, MAX_FILES, NOT_A_BILL_FILE, NewBillFile, clean_name, is_heic, size_text};
use slint::{ComponentHandle, Image, Rgb8Pixel, SharedPixelBuffer};

use crate::{BillFileRow, ListRow, Shared, Stock, fmt};

/// The long side of a photo as kept: enough to read small print on a bill.
pub const PHOTO_SIDE: u32 = 2000;
const PHOTO_QUALITY: u8 = 82;
/// Larger files are not read at all: no photo of a bill is this big.
const MAX_READ_BYTES: u64 = 60 * 1024 * 1024;

/// Reads a photo or PDF the person chose, ready to keep: a photo is turned the right way up,
/// made at most 2000 pixels on its long side, and saved as a JPG without the camera's details
/// (such as where it was taken); a PDF is kept as it is.
pub fn read_file(path: &Path) -> Result<NewBillFile, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let size = std::fs::metadata(path).map_err(|e| format!("Could not open {name}: {e}"))?.len();
    if size > MAX_READ_BYTES {
        return Err(format!("{name} is {}, too big to be a photo or PDF of a bill", size_text(size as i64)));
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Could not read {name}: {e}"))?;
    prepare(&name, bytes)
}

/// `read_file` for bytes already read.
pub fn prepare(name: &str, bytes: Vec<u8>) -> Result<NewBillFile, String> {
    match FileKind::sniff(&bytes) {
        Some(FileKind::Pdf) => Ok(NewBillFile { name: clean_name(name, FileKind::Pdf), bytes }),
        Some(_) => {
            let jpg = shrink(&bytes).map_err(|e| format!("Could not read the photo {name}: {e}"))?;
            Ok(NewBillFile { name: clean_name(name, FileKind::Jpeg), bytes: jpg })
        }
        None if is_heic(&bytes) => Err(format!("{HEIC_PHOTO}.")),
        None => Err(format!("{name}: {NOT_A_BILL_FILE}.")),
    }
}

fn decode(bytes: &[u8]) -> image::ImageResult<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    limits.max_alloc = Some(1024 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut img = DynamicImage::from_decoder(decoder)?;
    img.apply_orientation(orientation);
    Ok(img)
}

/// The photo the right way up, at most `PHOTO_SIDE` on its long side, as a JPG. Any
/// see-through parts become white, as on paper.
fn shrink(bytes: &[u8]) -> image::ImageResult<Vec<u8>> {
    let img = decode(bytes)?;
    let img = if img.width().max(img.height()) > PHOTO_SIDE { img.resize(PHOTO_SIDE, PHOTO_SIDE, image::imageops::FilterType::CatmullRom) } else { img };
    let rgb = if img.color().has_alpha() {
        let rgba = img.to_rgba8();
        let mut out = image::RgbImage::new(rgba.width(), rgba.height());
        for (o, p) in out.pixels_mut().zip(rgba.pixels()) {
            let a = p[3] as u32;
            *o = image::Rgb([0, 1, 2].map(|i| ((p[i] as u32 * a + 255 * (255 - a)) / 255) as u8));
        }
        out
    } else {
        img.to_rgb8()
    };
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, PHOTO_QUALITY).encode_image(&rgb)?;
    Ok(out)
}

/// A small picture of a photo for the list (twice the size it is shown, for sharp screens).
fn thumbnail(bytes: &[u8]) -> Option<Image> {
    let img = decode(bytes).ok()?.thumbnail(112, 112).to_rgb8();
    let buf = SharedPixelBuffer::<Rgb8Pixel>::clone_from_slice(img.as_raw(), img.width(), img.height());
    Some(Image::from_rgb8(buf))
}

fn when_text(at: &str) -> String {
    fmt::date_text(at.get(..10).unwrap_or(at))
}

fn kept_row(f: &BillFile, bytes: Option<&[u8]>) -> BillFileRow {
    let thumb = if f.kind.is_photo() { bytes.and_then(thumbnail) } else { None };
    let who = if f.added_by.is_empty() { String::new() } else { format!(" by {}", f.added_by) };
    BillFileRow {
        id: f.id as i32,
        name: f.name.clone().into(),
        detail: format!("{} · {}, added{who} on {}", if f.kind.is_photo() { "Photo" } else { "PDF" }, size_text(f.size_bytes), when_text(&f.added_at)).into(),
        photo: f.kind.is_photo(),
        has_thumb: thumb.is_some(),
        thumb: thumb.unwrap_or_default(),
    }
}

fn new_row(i: usize, f: &NewBillFile) -> BillFileRow {
    let photo = FileKind::sniff(&f.bytes).is_some_and(|k| k.is_photo());
    let thumb = if photo { thumbnail(&f.bytes) } else { None };
    BillFileRow {
        id: -(i as i32) - 1,
        name: f.name.clone().into(),
        detail: format!("{} · {}, not saved yet", if photo { "Photo" } else { "PDF" }, size_text(f.bytes.len() as i64)).into(),
        photo,
        has_thumb: thumb.is_some(),
        thumb: thumb.unwrap_or_default(),
    }
}

/// Writes a copy where the computer's own viewer can open it, and opens it there. The copies
/// go in one folder in the computer's temporary files, emptied each time the app starts.
pub fn open_copy(label: &str, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let dir = open_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not open the file: {e}"))?;
    let base: String = format!("{label} {name}").trim().chars().map(|c| if "\\/:*?\"<>|&^%".contains(c) || c.is_control() { '-' } else { c }).collect();
    let (stem, ext) = base.rsplit_once('.').unwrap_or((base.as_str(), ""));
    let mut path = dir.join(&base);
    let mut n = 2;
    // A copy still open in a viewer may be locked; never write over a different one.
    while path.exists() && std::fs::read(&path).ok().as_deref() != Some(bytes) {
        path = dir.join(format!("{stem} ({n}).{ext}"));
        n += 1;
    }
    if !path.exists() {
        std::fs::write(&path, bytes).map_err(|e| format!("Could not open the file: {e}"))?;
    }
    crate::paths::open_external(&path.display().to_string()).map_err(|e| format!("Could not open the file: {e}"))?;
    Ok(path)
}

fn open_dir() -> PathBuf {
    std::env::temp_dir().join(if crate::paths::dry_run() { "local-retail-bill-files-test" } else { "local-retail-bill-files" })
}

/// Empties the folder of opened copies (at start-up).
pub fn clear_open_copies() {
    let _ = std::fs::remove_dir_all(open_dir());
}

fn pick_files(title: &str) -> Vec<PathBuf> {
    let mut d = rfd::FileDialog::new().set_title(title).add_filter("Photo or PDF", &["jpg", "jpeg", "png", "pdf", "heic", "heif", "JPG", "JPEG", "PNG", "PDF", "HEIC"]);
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    if let Some(downloads) = home.map(|h| h.join("Downloads")).filter(|p| p.is_dir()) {
        d = d.set_directory(downloads);
    }
    d.pick_files().unwrap_or_default()
}

/// Saves a copy of a kept file where the person chooses (for the accountant, or to send).
fn save_copy(ctx: &Shared, file_id: i64) {
    let Ok((f, bytes)) = kept_file(ctx, file_id) else { return };
    let Some(path) = rfd::FileDialog::new().set_title("Save a copy").set_file_name(&f.name).save_file() else { return };
    match std::fs::write(&path, &bytes) {
        Ok(()) => ctx.toast(format!("Copy saved: {}", path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), "success"),
        Err(e) => ctx.toast(format!("Could not save the copy: {e}"), "danger"),
    }
}

// ---------- The vendor bill editor: files kept with the draft when it is saved ----------

#[derive(Default)]
struct Editor {
    /// Files already kept with the draft, and those the person took off (gone on Save).
    kept: Vec<BillFile>,
    removed: Vec<i64>,
    /// Files attached on this screen, kept when the draft is saved.
    added: Vec<NewBillFile>,
    rows: Vec<BillFileRow>,
}

thread_local! {
    static EDITOR: RefCell<Editor> = RefCell::new(Editor::default());
    /// The vendor bill or expense the window shows.
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
    /// Receipts attached on Money's Record an expense, kept when it is saved.
    static RECEIPTS: RefCell<Vec<NewBillFile>> = const { RefCell::new(Vec::new()) };
}

/// What the files window shows: a vendor bill, or an expense (its payment) with its
/// receipts (PRD §15).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shown {
    Bill(i64),
    Expense(i64),
}

/// One kept file with its bytes, a vendor bill's or a receipt.
fn kept_file(ctx: &Shared, file_id: i64) -> Result<(BillFile, Vec<u8>), String> {
    let store = ctx.store.borrow();
    match SHOWN.with(|s| *s.borrow()) {
        Some(Shown::Expense(_)) => store.expense_file(file_id),
        _ => store.bill_file(file_id),
    }
    .map_err(|e| e.to_string())
}

fn show_editor(ctx: &Shared) {
    let (rows, unsaved) = EDITOR.with(|e| {
        let e = e.borrow();
        (e.rows.clone(), !e.added.is_empty() || !e.removed.is_empty())
    });
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    s.set_files(fmt::model(rows));
    s.set_files_note(if unsaved { "Kept with the bill when you save it.".into() } else { "".into() });
}

/// Starts the editor's files for a new bill (`None`) or a saved draft.
pub fn editor_open(ctx: &Shared, bill_id: Option<i64>) {
    let store = ctx.store.borrow();
    let kept = bill_id.and_then(|id| store.bill_files(id).ok()).unwrap_or_default();
    let rows = kept.iter().map(|f| kept_row(f, store.bill_file(f.id).ok().map(|x| x.1).as_deref())).collect();
    EDITOR.with(|e| *e.borrow_mut() = Editor { kept, removed: vec![], added: vec![], rows });
    drop(store);
    ctx.ui().global::<Stock>().set_file_error("".into());
    show_editor(ctx);
}

/// What Save keeps and removes.
pub fn editor_changes() -> (Vec<NewBillFile>, Vec<i64>) {
    EDITOR.with(|e| {
        let e = e.borrow();
        (e.added.clone(), e.removed.clone())
    })
}

/// Attaches chosen files to the bill on screen; they are kept when the draft is saved.
pub fn editor_add(ctx: &Shared, paths: &[PathBuf]) {
    let mut errors = vec![];
    for path in paths {
        let file = match read_file(path) {
            Ok(f) => f,
            Err(e) => {
                errors.push(e);
                continue;
            }
        };
        let refused = EDITOR.with(|e| {
            let mut e = e.borrow_mut();
            let count = e.kept.len() - e.removed.len() + e.added.len();
            if count >= MAX_FILES {
                return Some(format!("A vendor bill keeps up to {MAX_FILES} photos or PDFs. Remove one first, or put the pages in one PDF."));
            }
            if e.added.iter().any(|a| a.bytes == file.bytes) {
                return Some(format!("{} is already attached.", file.name));
            }
            let row = new_row(e.added.len(), &file);
            e.added.push(file);
            e.rows.push(row);
            None
        });
        if let Some(r) = refused {
            errors.push(r);
            break;
        }
    }
    ctx.ui().global::<Stock>().set_file_error(errors.join(" ").into());
    show_editor(ctx);
}

/// Takes a file off the bill on screen (`id` from its row).
fn editor_drop(ctx: &Shared, id: i32) {
    EDITOR.with(|e| {
        let mut e = e.borrow_mut();
        e.rows.retain(|r| r.id != id);
        if id >= 0 {
            if !e.removed.contains(&(id as i64)) {
                e.removed.push(id as i64);
            }
        } else if let Some(i) = usize::try_from(-id - 1).ok().filter(|i| *i < e.added.len()) {
            e.added.remove(i);
            // The ones attached after it move up one.
            for r in e.rows.iter_mut().filter(|r| r.id < id) {
                r.id += 1;
            }
        }
    });
    ctx.ui().global::<Stock>().set_file_error("".into());
    show_editor(ctx);
}

fn editor_open_file(ctx: &Shared, id: i32) {
    let label = ctx.ui().global::<Stock>().get_supplier_no().to_string();
    let pending = EDITOR.with(|e| usize::try_from(-id - 1).ok().and_then(|i| e.borrow().added.get(i).cloned()));
    let r = match pending {
        Some(f) if id < 0 => open_copy(&label, &f.name, &f.bytes),
        _ => match ctx.store.borrow().bill_file(id as i64) {
            Ok((f, bytes)) => open_copy(&label, &f.name, &bytes),
            Err(e) => Err(e.to_string()),
        },
    };
    if let Err(e) = r {
        ctx.ui().global::<Stock>().set_file_error(e.into());
    }
}

// ---------- The vendor bill window: a bill to look at again ----------

/// Opens the window for a vendor bill (from Add stock, or a line on a vendor's statement).
pub fn show_bill(ctx: &Shared, bill_id: i64) {
    show(ctx, Shown::Bill(bill_id));
}

/// Opens the window for an expense and its receipts (from Reports → Books → Expenses or
/// Money's list of today).
pub fn show_expense(ctx: &Shared, payment_id: i64) {
    show(ctx, Shown::Expense(payment_id));
}

/// The vendor bill the window shows, if it shows one.
pub fn shown_bill() -> Option<i64> {
    match SHOWN.with(|s| *s.borrow()) {
        Some(Shown::Bill(id)) => Some(id),
        _ => None,
    }
}

fn show(ctx: &Shared, what: Shown) {
    SHOWN.with(|s| *s.borrow_mut() = Some(what));
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    s.set_vb_error("".into());
    s.set_vb_note("".into());
    s.set_vb_confirm(-1);
    s.set_vb_reopen_ask(false);
    if refresh_bill(ctx) {
        s.set_vb_open(true);
    }
}

fn refresh_bill(ctx: &Shared) -> bool {
    let id = match SHOWN.with(|s| *s.borrow()) {
        Some(Shown::Bill(id)) => id,
        Some(Shown::Expense(id)) => return refresh_expense(ctx, id),
        None => return false,
    };
    let store = ctx.store.borrow();
    let v = match store.purchase_bill_view(id) {
        Ok(v) => v,
        Err(e) => {
            drop(store);
            ctx.error(&e);
            return false;
        }
    };
    let files = store.bill_files(id).unwrap_or_default();
    let rows: Vec<BillFileRow> = files.iter().map(|f| kept_row(f, store.bill_file(f.id).ok().map(|x| x.1).as_deref())).collect();
    drop(store);
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    let number = if v.supplier_bill_no.is_empty() { "no number".to_string() } else { v.supplier_bill_no.clone() };
    s.set_vb_title(format!("{} · bill {number}", v.vendor_name).into());
    s.set_vb_number(v.supplier_bill_no.clone().into());
    let mut said = vec![format!("Their bill of {}", fmt::date_text(&v.bill_date))];
    if v.received_date != v.bill_date {
        said.push(format!("goods received {}", fmt::date_text(&v.received_date)));
    }
    if v.status == "posted" {
        let who = if v.posted_by.is_empty() { String::new() } else { format!(" by {}", v.posted_by) };
        said.push(format!("added to stock{who} on {}", when_text(&v.posted_at)));
    } else {
        said.push("a draft, not in stock yet".into());
    }
    let mut summary = said.join(", ") + ".";
    if !v.notes.is_empty() {
        summary.push_str(&format!(" Notes: {}", v.notes));
    }
    s.set_vb_summary(summary.into());
    s.set_vb_lines(fmt::model(
        v.lines
            .iter()
            .map(|l| {
                let detail = [if l.size.is_empty() { String::new() } else { format!("Size {}", l.size) }, l.color.clone(), l.sku.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                let off = if l.discount_bps == 0 { String::new() } else { format!(" less {}%", retail_domain::gst::pct(l.discount_bps)) };
                ListRow {
                    id: -1,
                    title: l.product_name.clone().into(),
                    sub: detail.into(),
                    a: l.qty.to_string().into(),
                    b: format!("{}{off}", l.rate.format_inr()).into(),
                    c: l.total.format_inr().into(),
                    // Our cost, when it is not the price on their bill.
                    d: if l.our_cost == l.rate { "".into() } else { format!("Our cost {}", l.our_cost.format_inr()).into() },
                    kind: "".into(),
                    tag: format!("{}%", retail_domain::gst::pct(l.gst_rate_bps)).into(),
                    bar: 0.0,
                    ..Default::default()
                }
            })
            .collect(),
    ));
    let round = if v.round_off.is_zero() { String::new() } else { format!(" · round off {}", v.round_off.format_inr()) };
    // Their discount on the whole bill, as their bill has it, already off the value before GST.
    let off = match (v.bill_discount.is_zero(), v.bill_discount_typed.ends_with('%')) {
        (true, _) => String::new(),
        (false, true) => format!("Discount on the bill {} ({}) · ", v.bill_discount_typed, v.bill_discount.format_inr()),
        (false, false) => format!("Discount on the bill {} · ", v.bill_discount.format_inr()),
    };
    s.set_vb_totals(format!("{off}Before GST {} · GST {}{round} · Bill total {}", v.taxable.format_inr(), v.gst.format_inr(), v.total.format_inr()).into());
    s.set_vb_posted(v.status == "posted");
    s.set_vb_can_change(ctx.is_owner() && v.status == "posted");
    s.set_vb_files(fmt::model(rows));
    s.set_vb_expense(false);
    true
}

/// The window for an expense: what was spent, and its receipts (the owner adds or removes
/// them).
fn refresh_expense(ctx: &Shared, payment_id: i64) -> bool {
    let store = ctx.store.borrow();
    let day = store.payment_date(payment_id).ok().flatten();
    let entry = day.and_then(|d| retail_store::clock::parse_date(&d).ok()).and_then(|d| store.expenses(d, d, None).ok()).and_then(|l| l.into_iter().find(|e| e.id == payment_id));
    let Some(e) = entry else {
        drop(store);
        ctx.toast("That expense was not found", "danger");
        return false;
    };
    let files = store.expense_files(payment_id).unwrap_or_default();
    let rows: Vec<BillFileRow> = files.iter().map(|f| kept_row(f, store.expense_file(f.id).ok().map(|x| x.1).as_deref())).collect();
    drop(store);
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    let mode = retail_domain::accounting::PaymentMode::parse(&e.mode).map(|m| m.label()).unwrap_or_default();
    s.set_vb_title(format!("{} · {}", e.head, e.amount.format_inr()).into());
    let note = if e.note.is_empty() { String::new() } else { format!(" Note: {}", e.note) };
    s.set_vb_summary(format!("Paid by {mode} on {}.{note}", fmt::date_text(&e.date)).into());
    s.set_vb_lines(fmt::model(vec![]));
    s.set_vb_totals("".into());
    s.set_vb_posted(false);
    s.set_vb_can_change(ctx.is_owner());
    s.set_vb_files(fmt::model(rows));
    s.set_vb_expense(true);
    true
}

fn bill_add(ctx: &Shared, paths: &[PathBuf]) {
    let Some(shown) = SHOWN.with(|s| *s.borrow()) else { return };
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    let user = ctx.actor();
    let (mut added, mut errors, mut notes) = (0, vec![], vec![]);
    for path in paths {
        let r = read_file(path).and_then(|f| match shown {
            Shown::Bill(bill) => ctx.store.borrow_mut().attach_bill_file(&user, bill, &f),
            Shown::Expense(id) => ctx.store.borrow_mut().attach_expense_file(&user, id, &f),
        }
        .map_err(|e| e.to_string()));
        match r {
            Ok(f) => {
                added += 1;
                if matches!(shown, Shown::Expense(_)) {
                    continue;
                }
                let same = ctx.store.borrow().same_file_elsewhere(f.id).unwrap_or_default();
                if let Some(o) = same.first() {
                    notes.push(format!("{} is also kept with {}'s bill {}. Check it is the right bill.", f.name, o.vendor, o.supplier_bill_no));
                }
            }
            Err(e) => {
                errors.push(e);
                break;
            }
        }
    }
    s.set_vb_error(errors.join(" ").into());
    s.set_vb_note(notes.join(" ").into());
    refresh_bill(ctx);
    refresh_lists(ctx);
    if added > 0 {
        let with = if matches!(shown, Shown::Expense(_)) { "the expense" } else { "the bill" };
        ctx.toast(if added == 1 { format!("Kept with {with}") } else { format!("{added} files kept with {with}") }, "success");
    }
}

fn bill_open_file(ctx: &Shared, file_id: i32) {
    let label = match SHOWN.with(|s| *s.borrow()) {
        Some(Shown::Bill(id)) => ctx.store.borrow().purchase_bill_view(id).ok().map(|v| v.supplier_bill_no).unwrap_or_default(),
        _ => "Receipt".into(),
    };
    let r = kept_file(ctx, file_id as i64).and_then(|(f, bytes)| open_copy(&label, &f.name, &bytes));
    if let Err(e) = r {
        ctx.ui().global::<Stock>().set_vb_error(e.into());
    }
}

fn bill_remove(ctx: &Shared) {
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    let id = s.get_vb_confirm();
    s.set_vb_confirm(-1);
    if id < 0 {
        return;
    }
    let user = ctx.actor();
    let expense = matches!(SHOWN.with(|s| *s.borrow()), Some(Shown::Expense(_)));
    let r = if expense { ctx.store.borrow_mut().remove_expense_file(&user, id as i64) } else { ctx.store.borrow_mut().remove_bill_file(&user, id as i64) };
    match r {
        Ok(()) => {
            s.set_vb_error("".into());
            ctx.toast(if expense { "Removed from the expense" } else { "Removed from the bill" }, "success");
        }
        Err(e) => s.set_vb_error(e.to_string().into()),
    }
    refresh_bill(ctx);
    refresh_lists(ctx);
}

/// The Add stock list shows which bills have a photo, and Books → Expenses which expenses
/// keep a receipt.
fn refresh_lists(ctx: &Shared) {
    let ui = ctx.ui();
    let page = ui.global::<crate::App>().get_page();
    if page == "reports" {
        crate::admin::refresh_report(ctx);
    } else if page == "stock" {
        crate::stock::refresh_list(ctx);
    } else if page == "vendors" {
        let p = ui.global::<crate::People>();
        if p.get_st_open() {
            crate::people::open_statement(ctx, "vendor", p.get_st_id() as i64);
        }
    }
}

// ---------- Money → Record an expense: receipts kept when the expense is saved ----------

fn show_receipts(ctx: &Shared) {
    let rows: Vec<BillFileRow> = RECEIPTS.with(|r| r.borrow().iter().enumerate().map(|(i, f)| new_row(i, f)).collect());
    ctx.ui().global::<crate::Admin>().set_exp_files(fmt::model(rows));
}

/// Reads receipts chosen on Record an expense; they are kept when the expense is saved.
pub fn receipts_add(ctx: &Shared, paths: &[PathBuf]) {
    let ui = ctx.ui();
    let a = ui.global::<crate::Admin>();
    let mut errors = vec![];
    for path in paths {
        match read_file(path) {
            Ok(f) => RECEIPTS.with(|r| {
                let mut r = r.borrow_mut();
                if r.len() >= MAX_FILES {
                    errors.push(format!("An expense keeps up to {MAX_FILES} photos or PDFs."));
                } else if !r.iter().any(|x| x.bytes == f.bytes) {
                    r.push(f);
                }
            }),
            Err(e) => errors.push(e),
        }
    }
    a.set_exp_error(errors.join(" ").into());
    show_receipts(ctx);
}

/// The receipts waiting to be kept with the next expense saved.
pub fn receipts_taken() -> Vec<NewBillFile> {
    RECEIPTS.with(|r| r.borrow().clone())
}

/// Empties the receipts once their expense is saved.
pub fn receipts_clear(ctx: &Shared) {
    RECEIPTS.with(|r| r.borrow_mut().clear());
    show_receipts(ctx);
}

/// For the self-test: attaches files to the bill in the window without a file dialog.
pub fn bill_add_paths(ctx: &Shared, paths: &[PathBuf]) {
    bill_add(ctx, paths);
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let s = ui.global::<Stock>();
    let c = ctx.clone();
    s.on_attach_files(move || {
        let paths = pick_files("Attach a photo or PDF of the vendor's bill");
        if !paths.is_empty() {
            editor_add(&c, &paths);
        }
    });
    let c = ctx.clone();
    s.on_drop_file(move |id| editor_drop(&c, id));
    let c = ctx.clone();
    s.on_open_file(move |id| editor_open_file(&c, id));

    let c = ctx.clone();
    s.on_vb_print_tags(move || {
        let Some(Shown::Bill(id)) = SHOWN.with(|s| *s.borrow()) else { return };
        let Ok(view) = c.store.borrow().purchase_bill_view(id) else { return };
        let lines: Vec<(i64, i64)> = view.lines.iter().map(|l| (l.variant_id, ((l.qty.milli() + 999) / 1000).max(1))).collect();
        c.ui().global::<Stock>().set_vb_open(false);
        crate::tags::print_bill(&c, &lines);
    });
    let c = ctx.clone();
    s.on_vb_attach(move || {
        let expense = c.ui().global::<Stock>().get_vb_expense();
        let paths = pick_files(if expense { "Attach a photo or PDF of the receipt" } else { "Attach a photo or PDF of the vendor's bill" });
        if !paths.is_empty() {
            bill_add(&c, &paths);
        }
    });
    let c = ctx.clone();
    s.on_vb_open_file(move |id| bill_open_file(&c, id));
    let c = ctx.clone();
    s.on_vb_save_copy(move |id| save_copy(&c, id as i64));
    let c = ctx.clone();
    s.on_vb_remove(move |id| {
        let ui = c.ui();
        let s = ui.global::<Stock>();
        let name = kept_file(&c, id as i64).map(|x| x.0.name).unwrap_or_default();
        let what = if s.get_vb_expense() { "this expense" } else { "this bill" };
        s.set_vb_confirm_text(format!("Remove {name} from {what}? Backups made while it was attached still have it.").into());
        s.set_vb_confirm(id);
    });
    let c = ctx.clone();
    s.on_vb_remove_confirmed(move || bill_remove(&c));
    let c = ctx.clone();
    s.on_vb_save_number(move || {
        let Some(Shown::Bill(id)) = SHOWN.with(|s| *s.borrow()) else { return };
        let number = c.ui().global::<Stock>().get_vb_number().to_string();
        let owner = c.actor();
        let r = c.store.borrow_mut().set_vendor_bill_number(&owner, id, &number);
        match r {
            Ok(()) => {
                refresh_bill(&c);
                crate::stock::refresh_list(&c);
                c.ui().global::<Stock>().set_vb_note("Bill number saved.".into());
            }
            Err(e) => c.ui().global::<Stock>().set_vb_error(e.to_string().into()),
        }
    });

    let a = ui.global::<crate::Admin>();
    let c = ctx.clone();
    a.on_exp_attach(move || {
        let paths = pick_files("Attach a photo or PDF of the receipt");
        if !paths.is_empty() {
            receipts_add(&c, &paths);
        }
    });
    let c = ctx.clone();
    a.on_exp_drop(move |id| {
        let i = (-id - 1) as usize;
        RECEIPTS.with(|r| {
            let mut r = r.borrow_mut();
            if i < r.len() {
                r.remove(i);
            }
        });
        show_receipts(&c);
    });
    let c = ctx.clone();
    a.on_exp_open_file(move |id| {
        let i = (-id - 1) as usize;
        let f = RECEIPTS.with(|r| r.borrow().get(i).cloned());
        if let Some(f) = f
            && let Err(e) = open_copy("Receipt", &f.name, &f.bytes)
        {
            c.ui().global::<crate::Admin>().set_exp_error(e.into());
        }
    });
    let c = ctx.clone();
    a.on_pay_open(move |id| {
        // An expense in today's list opens to its receipts.
        let is_expense = c.store.borrow().payment_doc_type(id as i64).ok().flatten().is_some_and(|d| d == "expense");
        if is_expense {
            show_expense(&c, id as i64);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera-like photo: paper with grain, as a phone's 12-megapixel picture is.
    fn photo(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            let grain = (x.wrapping_mul(2_654_435_761) ^ y.wrapping_mul(40_503)).wrapping_mul(2_246_822_519) >> 27;
            let v = if (y / 60) % 3 == 0 && x % 400 < 300 { 60 } else { 220 } + grain as u8;
            image::Rgb([v, v, v.saturating_sub(6)])
        });
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95).encode_image(&img).unwrap();
        out
    }

    #[test]
    fn photos_are_made_smaller_and_pdfs_kept_as_they_are() {
        let big = photo(4032, 3024);
        let f = prepare("IMG_2041.JPG", big.clone()).unwrap();
        assert_eq!(f.name, "IMG_2041.jpg");
        let img = image::load_from_memory(&f.bytes).unwrap();
        assert_eq!((img.width(), img.height()), (2000, 1500));
        assert!(f.bytes.len() < big.len());

        // A small screenshot keeps its size; a PNG becomes a JPG, see-through parts white.
        let png = {
            let img = image::RgbaImage::from_fn(300, 200, |x, _| if x < 150 { image::Rgba([0, 0, 0, 0]) } else { image::Rgba([10, 20, 30, 255]) });
            let mut out = Vec::new();
            img.write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
            out
        };
        let f = prepare("Screenshot 2026-11-21.png", png).unwrap();
        assert_eq!((f.name.as_str(), FileKind::sniff(&f.bytes)), ("Screenshot 2026-11-21.jpg", Some(FileKind::Jpeg)));
        let img = image::load_from_memory(&f.bytes).unwrap().to_rgb8();
        assert_eq!(img.dimensions(), (300, 200));
        assert!(img.get_pixel(20, 100).0.iter().all(|c| *c > 240), "see-through became white");

        let pdf = b"%PDF-1.4\n%%EOF\n".to_vec();
        assert_eq!(prepare("Bill.pdf", pdf.clone()).unwrap().bytes, pdf);
        let heic = [&[0, 0, 0, 0x18][..], b"ftypheic", &[0; 20]].concat();
        assert!(prepare("IMG_1.HEIC", heic).unwrap_err().contains("HEIC"));
        assert!(prepare("notes.docx", b"PK\x03\x04".to_vec()).unwrap_err().contains("PDF"));
        // A broken photo says so instead of keeping it.
        assert!(prepare("cut.jpg", vec![0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3]).unwrap_err().contains("Could not read the photo"));
    }
}
