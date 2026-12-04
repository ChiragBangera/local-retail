//! The old program's records (switch-over module §4): the converter run on the development
//! Mac, Settings → Old program's records (bring the records file in, after a preview, and
//! save the old vendors for the vendor import), and Bills → Old program (find an old bill by
//! number, day, or words, and look at it).

use std::path::{Path, PathBuf};
use std::process::Command;

use retail_store::old_records::{self, OldRecords, OldSummary, YEAR_TABLES, YearTables};
use slint::ComponentHandle;

use crate::{ListRow, OldRecordsUi, People, Shared, fmt};

/// The tables of the old program's company file the converter reads.
const COMPANY_TABLES: [&str; 2] = ["COMPMASTER", "COMPTRANS"];

/// One table of an Access file as CSV text, through mdbtools' `mdb-export`, with days as
/// `YYYY-MM-DD`. A table the file does not have comes back empty.
fn export(file: &Path, table: &str) -> Result<String, String> {
    let out = crate::paths::quiet(Command::new("mdb-export").arg("-T").arg("%Y-%m-%d %H:%M:%S").arg(file).arg(table)).output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            "mdb-export was not found. Install mdbtools first (on a Mac: brew install mdbtools).".to_string()
        } else {
            format!("mdb-export could not run: {e}")
        }
    })?;
    Ok(if out.status.success() { String::from_utf8_lossy(&out.stdout).into_owned() } else { String::new() })
}

/// The company file in the old program's data folder (`Royal.Cny`).
fn company_file(dir: &Path) -> Result<PathBuf, String> {
    let found = std::fs::read_dir(dir)
        .map_err(|e| format!("{} cannot be read: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("cny")))
        .find(|p| p.file_stem().is_some_and(|s| !s.eq_ignore_ascii_case("users")));
    found.ok_or_else(|| format!("{} has no company file (Royal.Cny). Give the folder that holds the Minv year files.", dir.display()))
}

/// `local-retail --convert-old-records <folder> <file.oldrecords>`: reads the old program's
/// year files in `folder` and saves them as one records file. Nothing in the shop's data
/// changes; the file is brought in from Settings.
pub fn convert_cli(dir: &Path, out: &Path) -> Result<String, String> {
    let company = company_file(dir)?;
    let mut tables = COMPANY_TABLES.iter().map(|t| export(&company, t));
    let (shop, years) = (tables.next().unwrap_or(Ok(String::new()))?, tables.next().unwrap_or(Ok(String::new()))?);
    let files = old_records::year_files(&years);
    if files.is_empty() {
        return Err(format!("{} lists no year files", company.display()));
    }
    let mut list = Vec::new();
    for (fy, name) in &files {
        let path = dir.join(name);
        if !path.exists() {
            return Err(format!("The {fy} year file {} is missing", path.display()));
        }
        let mut y = YearTables { fy: fy.clone(), ..Default::default() };
        for t in YEAR_TABLES {
            y.tables.insert(t.to_string(), export(&path, t)?);
        }
        list.push(y);
    }
    let rec = old_records::convert(&old_records::shop_name(&shop), "Royal (Access 97 year files)", &list).map_err(|e| e.to_string())?;
    old_records::write_file(out, &rec).map_err(|e| e.to_string())?;
    let s = rec.summary();
    let mut text = format!("Saved {}\n{}\n", out.display(), s.shop);
    for y in &s.years {
        text.push_str(&format!("{}: {} bills {}, {} vendor bills {}\n", y.fy, y.bills, y.sales.format_inr(), y.vendor_bills, y.purchases.format_inr()));
    }
    text.push_str(&format!("{} vendors, {} old tags\n", s.vendors, s.tags));
    for l in &s.left_out {
        text.push_str(&format!("Left out: {l}\n"));
    }
    Ok(text)
}

fn day(d: &str) -> String {
    if d.is_empty() { String::new() } else { fmt::date_text(d) }
}

/// The days a year's bills cover, in a few words: "All year", "to 18 Nov 2026" for the year
/// the old program stopped in, "from 25 Sep 2014" for the year it started in.
fn days_text(y: &old_records::OldYear) -> String {
    let start = y.fy.get(..4).and_then(|s| s.parse::<i32>().ok()).and_then(|yr| time::Date::from_calendar_date(yr, time::Month::April, 1).ok());
    let (Some(start), Ok(first), Ok(last)) = (start, retail_store::clock::parse_date(&y.first), retail_store::clock::parse_date(&y.last)) else { return String::new() };
    let end = time::Date::from_calendar_date(start.year() + 1, time::Month::March, 31).unwrap_or(start);
    let late_start = first > start + time::Duration::days(6);
    let early_end = last < end - time::Duration::days(6);
    match (late_start, early_end) {
        (false, false) => "All year".into(),
        (true, false) => format!("from {}", day(&y.first)),
        (false, true) => format!("to {}", day(&y.last)),
        (true, true) => format!("{} to {}", day(&y.first), day(&y.last)),
    }
}

/// Each year of the records, newest first: the year, the days its bills cover, bills, vendor
/// bills (how many, and what they came to less goods sent back), and sales.
fn year_rows(s: &OldSummary) -> Vec<ListRow> {
    s.years
        .iter()
        .rev()
        .map(|y| {
            let vendor = if y.vendor_bills > 0 { format!("{} · {}", y.vendor_bills, y.purchases.format_inr()) } else { "–".into() };
            row(0, y.fy.clone(), days_text(y), y.bills.to_string(), vendor, y.sales.format_inr(), "", "")
        })
        .collect()
}

fn row(id: i64, title: impl Into<String>, sub: impl Into<String>, a: impl Into<String>, b: impl Into<String>, c: impl Into<String>, tag: &str, kind: &str) -> ListRow {
    ListRow { id: id as i32, title: title.into().into(), sub: sub.into().into(), a: a.into().into(), b: b.into().into(), c: c.into().into(), kind: kind.into(), tag: tag.into(), bar: 0.0, ..Default::default() }
}

/// What the records hold, in one sentence.
fn summary_text(s: &OldSummary) -> String {
    let years = match (s.years.first(), s.years.last()) {
        (Some(a), Some(b)) if a.fy != b.fy => format!("{} years, {} to {}", s.years.len(), a.fy, b.fy),
        (Some(a), _) => format!("the year {}", a.fy),
        _ => "no years".into(),
    };
    format!(
        "{years}: {} ({}), {} ({}), {}, and {} with their prices.",
        fmt::plural(s.bills, "bill", "bills"),
        s.sales.format_inr(),
        fmt::plural(s.vendor_bills, "vendor bill", "vendor bills"),
        s.purchases.format_inr(),
        fmt::plural(s.vendors, "vendor", "vendors"),
        fmt::plural(s.tags, "old tag", "old tags"),
    )
}

/// Settings → Old program's records: what has been brought in, if anything.
pub fn refresh(ctx: &Shared) {
    let ui = ctx.ui();
    let o = ui.global::<OldRecordsUi>();
    let saved = ctx.store.borrow().old_summary().ok().flatten();
    match saved {
        Some(s) => {
            o.set_has(true);
            let at = s.imported_at.split(' ').next().unwrap_or("");
            o.set_status(format!("Brought in on {}: {}", day(at), summary_text(&s)).into());
            o.set_years(fmt::model(year_rows(&s)));
            o.set_left_out(left_out_text(&s).into());
        }
        None => {
            o.set_has(false);
            o.set_status("Nothing brought in yet.".into());
            o.set_years(fmt::model(vec![]));
            o.set_left_out("".into());
        }
    }
    let has = ctx.store.borrow().has_old_records().unwrap_or(false);
    ui.global::<People>().set_has_old(has);
}

fn left_out_text(s: &OldSummary) -> String {
    if s.left_out.is_empty() { String::new() } else { format!("Not brought over: {}.", s.left_out.join("; ")) }
}

/// Reads the chosen records file and opens the preview.
fn preview(ctx: &Shared, path: PathBuf, pending: &std::rc::Rc<std::cell::RefCell<Option<OldRecords>>>) {
    let ui = ctx.ui();
    let o = ui.global::<OldRecordsUi>();
    o.set_error("".into());
    match old_records::read_file(&path) {
        Ok(rec) => {
            let s = rec.summary();
            o.set_pv_title(if s.shop.is_empty() { "Bring in these old records?".into() } else { format!("Bring in the old records of {}?", s.shop).into() });
            o.set_pv_text(summary_text(&s).into());
            o.set_pv_years(fmt::model(year_rows(&s)));
            o.set_pv_left_out(left_out_text(&s).into());
            let mut notes = Vec::new();
            if ctx.store.borrow().has_old_records().unwrap_or(false) {
                notes.push("The old records brought in before are replaced by these.".to_string());
            }
            if let Ok(Some(first)) = ctx.store.borrow().first_bill_by(&s.last) {
                notes.push(format!(
                    "These records reach {}, and this app has bills from {}. Bills made in both on the same days are counted twice in Sales by day, by month, and by year.",
                    day(&s.last),
                    retail_store::clock::display_date(first)
                ));
            }
            o.set_pv_warning(notes.join(" ").into());
            *pending.borrow_mut() = Some(rec);
            o.set_pv_open(true);
        }
        Err(e) => o.set_error(e.to_string().into()),
    }
}

fn bring_in(ctx: &Shared, pending: &std::rc::Rc<std::cell::RefCell<Option<OldRecords>>>) {
    let ui = ctx.ui();
    let o = ui.global::<OldRecordsUi>();
    let Some(rec) = pending.borrow_mut().take() else { return };
    let owner = ctx.actor();
    let result = ctx.store.borrow_mut().import_old_records(&owner, &rec);
    match result {
        Ok(s) => {
            o.set_pv_open(false);
            refresh(ctx);
            crate::admin::settings_message(ctx, &format!("Old records brought in: {}", summary_text(&s)), "success");
        }
        Err(e) => {
            o.set_error(e.to_string().into());
            o.set_pv_open(false);
        }
    }
}

fn save_vendors(ctx: &Shared) {
    let ui = ctx.ui();
    let o = ui.global::<OldRecordsUi>();
    let csv = match ctx.store.borrow().old_vendors_csv() {
        Ok(c) => c,
        Err(e) => {
            o.set_error(e.to_string().into());
            return;
        }
    };
    let Some(path) = rfd::FileDialog::new().set_title("Save the old vendors").set_file_name("old-vendors.csv").add_filter("Spreadsheet (CSV)", &["csv"]).save_file() else { return };
    match std::fs::write(&path, csv) {
        Ok(()) => crate::admin::settings_message(
            ctx,
            &format!("Saved {}. Look it over in a spreadsheet, take out vendors the shop no longer buys from, then bring it in under Vendors & tailors → Import from spreadsheet.", path.display()),
            "success",
        ),
        Err(e) => o.set_error(format!("Could not save the file: {e}").into()),
    }
}

/// Bills → Old program: the old bills that match the search, newest first.
pub fn refresh_bills(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<People>();
    let list = ctx.store.borrow().old_bills(&p.get_bill_search(), 300).unwrap_or_default();
    let shown = list.rows.len() as i64;
    let mut head = format!("{} from the old program · {}", fmt::plural(list.matching, "bill", "bills"), list.total.format_inr());
    if list.matching > shown {
        head.push_str(&format!(" · newest {shown} shown; type a bill number, a day, or an item to find others"));
    }
    p.set_bills_total(head.into());
    p.set_bills(fmt::model(
        list.rows
            .into_iter()
            .map(|b| {
                let when = [fmt::date_text(&b.date), b.time.clone(), b.customer.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                row(b.id, format!("{} · {}", b.number, b.fy), when, qty_text(b.pieces), if b.discount.is_zero() { "–".to_string() } else { b.discount.format_inr() }, b.total.format_inr(), "Old program", "neutral")
            })
            .collect(),
    ));
}

fn qty_text(q: retail_domain::Qty) -> String {
    if q.is_whole() { (q.0 / 1000).to_string() } else { q.to_string() }
}

/// Opens one old bill with its lines.
pub fn open_bill(ctx: &Shared, id: i64) {
    let Ok(b) = ctx.store.borrow().old_bill(id) else { return };
    let ui = ctx.ui();
    let o = ui.global::<OldRecordsUi>();
    o.set_ob_title(format!("Old bill {} ({})", b.number, b.fy).into());
    let mut info = vec![fmt::date_text(&b.date)];
    if !b.time.is_empty() {
        info.push(b.time.clone());
    }
    if !b.customer.is_empty() {
        info.push(b.customer.clone());
    }
    info.push(if b.pay_mode == "Credit" { "On credit".into() } else { "Paid in cash".into() });
    o.set_ob_info(info.join(" · ").into());
    o.set_ob_lines(fmt::model(
        b.lines
            .iter()
            .map(|l| {
                let sub = [if l.tag.is_empty() { String::new() } else { format!("Tag {}", l.tag) }, if l.tax_bps > 0 { format!("{}% tax inside", retail_domain::gst::pct(l.tax_bps)) } else { String::new() }]
                    .into_iter()
                    .filter(|x| !x.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                row(0, l.item.clone(), sub, format!("{} × {}", qty_text(l.qty), l.rate.format_inr()), if l.discount.is_zero() { "–".to_string() } else { l.discount.format_inr() }, l.amount.format_inr(), "", "")
            })
            .collect(),
    ));
    let mut totals = vec![format!("Total {}", b.total.format_inr())];
    if !b.discount.is_zero() {
        totals.push(format!("discount given {}", b.discount.format_inr()));
    }
    if !b.round_off.is_zero() {
        totals.push(format!("rounded by {}", b.round_off.format_inr()));
    }
    if !b.tax.is_zero() {
        totals.push(format!("tax inside {}", b.tax.format_inr()));
    }
    o.set_ob_total(totals.join(" · ").into());
    o.set_ob_open(true);
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let o = ui.global::<OldRecordsUi>();
    let pending: std::rc::Rc<std::cell::RefCell<Option<OldRecords>>> = Default::default();
    let (c, p) = (ctx.clone(), pending.clone());
    o.on_choose(move || {
        let start = dirs_home();
        let mut dialog = rfd::FileDialog::new().set_title("Choose the old records file").add_filter("Old records", &["oldrecords"]);
        if let Some(d) = start {
            dialog = dialog.set_directory(d);
        }
        if let Some(path) = dialog.pick_file() {
            preview(&c, path, &p);
        }
    });
    let (c, p) = (ctx.clone(), pending.clone());
    o.on_bring_in(move || bring_in(&c, &p));
    let p = pending.clone();
    let c = ctx.clone();
    o.on_cancel(move || {
        p.borrow_mut().take();
        c.ui().global::<OldRecordsUi>().set_pv_open(false);
    });
    let c = ctx.clone();
    o.on_save_vendors(move || save_vendors(&c));
    refresh(ctx);
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// For the self-test and snapshots: a records file's preview, without the file dialog.
pub fn preview_file(ctx: &Shared, path: PathBuf) -> std::rc::Rc<std::cell::RefCell<Option<OldRecords>>> {
    let pending: std::rc::Rc<std::cell::RefCell<Option<OldRecords>>> = Default::default();
    preview(ctx, path, &pending);
    pending
}

/// For the self-test: brings in what [`preview_file`] read.
pub fn bring_in_pending(ctx: &Shared, pending: &std::rc::Rc<std::cell::RefCell<Option<OldRecords>>>) {
    bring_in(ctx, pending);
}
