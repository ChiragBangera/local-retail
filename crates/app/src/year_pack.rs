//! Reports → Year-end reports (PRD §19.4 Annual Business Pack): one financial year's reports
//! for the accountant in one folder. The year summary, then each report as an A4 PDF and a
//! spreadsheet (CSV), and a read-me with the checks. Reports "as of" a day (balance sheet,
//! trial balance, stock valuation, dues by age) are at the end of the year. Nothing is sent
//! anywhere.

use std::path::{Path, PathBuf};

use retail_domain::numbering::financial_year;
use retail_store::Store;
use retail_store::clock::{display_date, now_string, today};
use slint::ComponentHandle;
use time::{Date, Month};

use crate::admin::{ReportSpec, build_report, doc_from, report_csv, report_title};
use crate::{Admin, Shared, fmt, paths};

/// One financial year the reports can be saved for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Year {
    /// e.g. "2025-26".
    pub label: String,
    pub from: Date,
    /// The year end, or today for the year still running.
    pub to: Date,
    pub so_far: bool,
}

impl Year {
    /// The folder inside Local Retail Reports: `Year 2025-26`, or `Year 2026-27 so far`.
    pub fn folder(&self) -> String {
        if self.so_far { format!("Year {} so far", self.label) } else { format!("Year {}", self.label) }
    }

    /// How the Financial year menu names it.
    pub fn choice(&self) -> String {
        if self.so_far {
            format!("{} so far (to {})", self.label, display_date(self.to))
        } else {
            format!("{} ({} to {})", self.label, display_date(self.from), display_date(self.to))
        }
    }

    /// How the Financial year menu on Reports → Sales → By month names it, where there is
    /// less room: `2026-27 so far`, or `2025-26`.
    pub fn short_choice(&self) -> String {
        if self.so_far { format!("{} so far", self.label) } else { self.label.clone() }
    }

    /// How report summaries name the period.
    pub fn words(&self) -> String {
        if self.so_far { format!("financial year {} so far", self.label) } else { format!("financial year {}", self.label) }
    }

    /// How a printed report names the period: `Financial year 2026-27 so far`.
    pub fn name(&self) -> String {
        let w = self.words();
        format!("F{}", &w[1..])
    }
}

/// Financial years from the one holding the first entry in the books to the one running on
/// `t`, newest first. The running year ends on `t`.
pub fn years(first: Option<Date>, t: Date, fy_start: Month) -> Vec<Year> {
    let (label, mut start) = financial_year(t, fy_start);
    let mut out = vec![Year { label, from: start, to: t, so_far: true }];
    let first = first.unwrap_or(t).min(t);
    while first < start {
        let Some(end) = start.previous_day() else { break };
        let (label, from) = financial_year(end, fy_start);
        out.push(Year { label, from, to: end, so_far: false });
        start = from;
    }
    out
}

/// The year the dialog starts on: the last one that has ended, once there is one.
pub fn default_choice(list: &[Year]) -> usize {
    if list.len() > 1 { 1 } else { 0 }
}

/// The shop's financial years, newest first, the one running first.
pub fn shop_years(store: &Store) -> Vec<Year> {
    let m = store.company().map(|c| c.fy_start_month).unwrap_or(4);
    years(store.first_entry_date().ok().flatten(), today(), Month::try_from(m).unwrap_or(Month::April))
}

/// The financial years with sales, newest first, the one running first: from the first bill
/// or entry, the old program's records included (switch-over module §4). Sales by month and
/// Sales by year offer these; the year-end pack follows the books (see [`shop_years`]).
pub fn sales_years(store: &Store) -> Vec<Year> {
    let m = store.company().map(|c| c.fy_start_month).unwrap_or(4);
    years(store.first_sale_date().ok().flatten(), today(), Month::try_from(m).unwrap_or(Month::April))
}

/// The pack's reports, in the order their files are numbered.
pub fn specs(y: &Year) -> Vec<ReportSpec> {
    let words = y.words();
    let name = format!("Financial year {}", y.label);
    let one = |report: i32, set: fn(&mut ReportSpec)| {
        let mut s = ReportSpec::new(report, y.from, y.to, &words, &name);
        // This pack is for the accountant, including when an owner prepares it.
        s.owner = false;
        set(&mut s);
        s
    };
    vec![
        one(5, |_| {}),          // Profit and loss
        one(6, |_| {}),          // Balance sheet
        one(7, |s| s.acct = 0),  // Trial balance
        one(4, |s| s.stock = 2), // Stock valuation
        one(0, |s| s.sales = 1), // Sales by item
        one(1, |s| s.group = 0), // Discount Watch by reason
        one(2, |s| s.gst = 0),   // GST on sales and purchases
        one(3, |_| {}),          // HSN summary
        one(2, |s| s.gst = 1),   // Purchases by vendor
        one(8, |s| s.book = 3),  // Expenses by head
        one(7, |s| s.acct = 1),  // Customer dues by age
        one(7, |s| s.acct = 2),  // Vendor dues by age
    ]
}

/// One check on the books at the year end, in plain words.
#[derive(Debug, Clone)]
pub struct Check {
    pub ok: bool,
    pub text: String,
}

/// The checks the read-me and the dialog report: entries balance, the balance sheet and the
/// trial balance agree at the year end, and the stock valuation equals the books that day.
pub fn checks(store: &Store, y: &Year) -> Vec<Check> {
    let day = display_date(y.to);
    let balanced = store.books_balance().unwrap_or(false);
    let bs = store.balance_sheet(y.to).unwrap_or_default();
    let tb = store.trial_balance(y.to).unwrap_or_default();
    let dr: retail_domain::Paise = tb.iter().map(|l| l.debit).sum();
    let cr: retail_domain::Paise = tb.iter().map(|l| l.credit).sum();
    let v = store.stock_valuation(y.to).unwrap_or_default();
    vec![
        Check {
            ok: balanced,
            text: if balanced { "Every entry in the books has equal debits and credits.".into() } else { "Some entries in the books do not have equal debits and credits.".into() },
        },
        Check {
            ok: bs.balances(),
            text: format!(
                "Balance sheet at the end of {day}: the shop owns {}, and owes {} plus the owner's share {}{}",
                bs.total_assets.format_inr(),
                bs.total_liabilities.format_inr(),
                bs.total_equity.format_inr(),
                if bs.balances() { ", which match." } else { ", which do not match." }
            ),
        },
        Check { ok: dr == cr, text: format!("Trial balance at the end of {day}: debits {}, credits {}{}", dr.format_inr(), cr.format_inr(), if dr == cr { ", which match." } else { ", which do not match." }) },
        Check {
            ok: v.matches_books(),
            text: if v.matches_books() {
                format!("Stock valuation at the end of {day}: {} at cost, the same as the stock value in the books that day.", v.total.format_inr())
            } else {
                format!("Stock valuation at the end of {day}: {} at cost, but the books say {}.", v.total.format_inr(), v.books.format_inr())
            },
        },
    ]
}

/// What the folder will hold, one line each, for the dialog.
pub fn contents(store: &Store, y: &Year) -> Vec<String> {
    let v = store.stock_valuation(y.to).unwrap_or_default();
    vec![
        "Year summary: one page with sales, GST, profit and loss, stock, and the balance sheet.".into(),
        format!("For {} to {}: profit and loss, sales by item, Discount Watch by reason, GST, HSN, purchases by vendor, and expenses by head.", display_date(y.from), display_date(y.to)),
        format!(
            "At the end of {}: balance sheet, trial balance, stock valuation ({} worth {} at cost), and customer and vendor dues by age.",
            display_date(y.to),
            fmt::plural(v.products() as i64, "item", "items"),
            v.total.format_inr()
        ),
        format!("Each report as a PDF to print and a spreadsheet (CSV), and a read-me listing them with the checks: {} files.", 2 * specs(y).len() + 2),
        bills_line(store, y),
    ]
}

/// The folder of the year's vendor bill photos and expense receipts, inside the year's.
pub const BILLS_FOLDER: &str = "Bills and receipts";

/// What the Bills and receipts folder will hold, for the dialog and the read-me.
fn bills_line(store: &Store, y: &Year) -> String {
    let files = store.files_between(y.from, y.to).unwrap_or_default();
    if files.is_empty() {
        return format!("{BILLS_FOLDER}: no photo or PDF of a vendor bill or expense receipt is kept for this year, so this folder is left out.");
    }
    let receipts = files.iter().filter(|f| f.expense).count() as i64;
    let bills = files.len() as i64 - receipts;
    let size: i64 = files.iter().map(|f| f.size_bytes).sum();
    let mut parts = Vec::new();
    if bills > 0 {
        parts.push(format!("{} of vendor bills", fmt::plural(bills, "photo or PDF", "photos and PDFs")));
    }
    if receipts > 0 {
        parts.push(fmt::plural(receipts, "expense receipt", "expense receipts"));
    }
    format!("{BILLS_FOLDER}: {} ({}), each named by its date, the vendor or expense, and the bill number.", parts.join(" and "), retail_store::bill_files::size_text(size))
}

/// The year's vendor bill photos and PDFs and expense receipts, each with its folder name;
/// two files that would share a name get "(2)", "(3)".
fn bill_files(store: &Store, y: &Year) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    for f in store.files_between(y.from, y.to).map_err(|e| e.to_string())? {
        let bytes = if f.expense { store.expense_file(f.id) } else { store.bill_file(f.id) }.map_err(|e| e.to_string())?.1;
        let name = f.file_name();
        let (stem, ext) = name.rsplit_once('.').unwrap_or((name.as_str(), ""));
        let mut unique = format!("{BILLS_FOLDER}/{name}");
        let mut n = 2;
        while out.iter().any(|(o, _)| o.eq_ignore_ascii_case(&unique)) {
            unique = format!("{BILLS_FOLDER}/{stem} ({n}).{ext}");
            n += 1;
        }
        out.push((unique, bytes));
    }
    Ok(out)
}

/// Every file of the pack, ready to write: name and contents.
pub struct Pack {
    pub year: Year,
    pub files: Vec<(String, Vec<u8>)>,
    pub checks: Vec<Check>,
}

impl Pack {
    pub fn all_ok(&self) -> bool {
        self.checks.iter().all(|c| c.ok)
    }
}

/// Builds every file for the year: the year summary, each report as PDF and CSV, and the
/// read-me first.
pub fn build(store: &Store, y: &Year) -> Result<Pack, String> {
    let renderer = crate::print::renderer().lock().map_err(|_| "The PDF maker is busy. Try again.".to_string())?;
    let mut files = Vec::new();
    let mut listed = vec![("00 Read me.txt".to_string(), "This list, with the checks on the books.".to_string())];
    let summary = crate::print::annual_summary_for(store, &y.label, y.from, y.to);
    files.push(("01 Year summary.pdf".to_string(), renderer.annual_summary(&summary).map_err(|e| e.to_string())?));
    listed.push(("01 Year summary.pdf".into(), "One page: sales and discount, GST, profit and loss, stock, and the balance sheet.".into()));
    for (i, spec) in specs(y).iter().enumerate() {
        let view = build_report(store, spec);
        let name = format!("{:02} {}", i + 2, report_title(spec, &view));
        let pdf = renderer.report(&doc_from(store, spec, &view)).map_err(|e| format!("{name}: {e}"))?;
        files.push((format!("{name}.pdf"), pdf));
        files.push((format!("{name}.csv"), report_csv(&view).into_bytes()));
        listed.push((format!("{name} (.pdf and .csv)"), view.summary.replace(" Click an account to see its ledger.", "")));
    }
    let bills = bill_files(store, y)?;
    if !bills.is_empty() {
        listed.push((format!("{BILLS_FOLDER} (folder)"), bills_line(store, y).split_once(": ").map(|x| x.1.to_string()).unwrap_or_default()));
    }
    files.extend(bills);
    let checks = checks(store, y);
    files.insert(0, ("00 Read me.txt".to_string(), read_me(store, y, &listed, &checks).into_bytes()));
    Ok(Pack { year: y.clone(), files, checks })
}

fn read_me(store: &Store, y: &Year, listed: &[(String, String)], checks: &[Check]) -> String {
    let company = store.company().ok();
    let mut s = String::new();
    let mut line = |t: &str| {
        s.push_str(t);
        s.push_str("\r\n");
    };
    line(&format!("Year-end reports for financial year {}{}", y.label, if y.so_far { " so far" } else { "" }));
    if let Some(c) = &company {
        line(&if c.gstin.is_empty() { c.name.clone() } else { format!("{}, GSTIN {}", c.name, c.gstin) });
    }
    line(&format!(
        "{} to {}. Made by Local Retail on {} at {}, for the accountant. Nothing has been sent anywhere.",
        display_date(y.from),
        display_date(y.to),
        display_date(today()),
        now_string().get(11..16).unwrap_or("")
    ));
    line("");
    line("Checks");
    for c in checks {
        line(&format!("- {}: {}", if c.ok { "OK" } else { "PROBLEM" }, c.text));
    }
    if checks.iter().any(|c| !c.ok) {
        line("Do not file anything from these files until whoever looks after the app has checked the books.");
    }
    line("");
    line("Files");
    for (name, what) in listed {
        line(&format!("{name}"));
        line(&format!("    {what}"));
    }
    line("");
    line("Notes");
    for note in [
        "Each PDF prints on A4. Each spreadsheet (CSV) has the same rows, with each row's details in their own column and plain numbers (no rupee sign or commas) so they add up.".to_string(),
        "Sales, GST, and HSN are after customer returns; cancelled bills are left out. Amounts in profit and loss are before GST.".to_string(),
        format!("Stock is valued at weighted-average cost before GST, from every stock movement up to the end of {}. Vendor bills count on their bill date. Customer returns held for checking are kept apart.", display_date(y.to)),
        "The balance sheet shows profit not yet moved into capital as its own line under the owner's share. The app makes no year-end closing entry; the accountant moves it into capital.".to_string(),
        format!("Dues by age count bills, old dues, payments, and returns up to the end of {}, with money collected on a bill set against that bill, and other payments against the oldest bills first.", display_date(y.to)),
        format!("These are the books as they stand on {}. If an entry for this year is added later (a vendor bill dated in the year, say), save the year-end reports again.", display_date(today())),
    ] {
        line(&format!("- {note}"));
    }
    s
}

/// Writes every file into `<base>/Year 2025-26/`, replacing an earlier copy of the same year.
/// Returns the folder.
pub fn write(base: &Path, pack: &Pack) -> std::io::Result<PathBuf> {
    let dir = base.join(pack.year.folder());
    std::fs::create_dir_all(&dir)?;
    for (name, bytes) in &pack.files {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, bytes)?;
    }
    Ok(dir)
}

fn chosen(ctx: &Shared, a: &Admin) -> Year {
    let list = shop_years(&ctx.store.borrow());
    let i = (a.get_yp_year().max(0) as usize).min(list.len() - 1);
    list[i].clone()
}

fn refresh(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let y = chosen(ctx, &a);
    let store = ctx.store.borrow();
    a.set_yp_lines(fmt::strings(contents(&store, &y)));
    let checks = checks(&store, &y);
    let ok = checks.iter().all(|c| c.ok);
    a.set_yp_ok(ok);
    a.set_yp_checks(if ok {
        format!("The books balance, the balance sheet and trial balance match, and the stock valuation equals the books at the end of {}.", display_date(y.to)).into()
    } else {
        checks.iter().filter(|c| !c.ok).map(|c| c.text.clone()).collect::<Vec<_>>().join(" ").into()
    });
    a.set_yp_folder(format!("Files go in {}", crate::paths::reports_dir().join(y.folder()).display()).into());
}

fn save(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let y = chosen(ctx, &a);
    let pack = match build(&ctx.store.borrow(), &y) {
        Ok(p) => p,
        Err(e) => return ctx.toast(format!("Could not prepare the year-end reports: {e}"), "danger"),
    };
    match write(&crate::paths::reports_dir(), &pack) {
        Ok(dir) => {
            a.set_yp_open(false);
            let _ = paths::open_external(&dir.display().to_string());
            let (kind, check) = if pack.all_ok() { ("success", "") } else { ("warning", " Read the checks in \"00 Read me\" before sending.") };
            ctx.toast(format!("Saved {} files for {} in {}.{check}", pack.files.len(), y.words(), dir.display()), kind);
        }
        Err(e) => ctx.toast(format!("Could not save the year-end reports: {e}. Check that the Documents folder can be written to."), "danger"),
    }
}

fn save_summary(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let y = chosen(ctx, &a);
    let data = crate::print::annual_summary_for(&ctx.store.borrow(), &y.label, y.from, y.to);
    crate::print::save_annual_summary(ctx, &data);
}

pub fn wire(ctx: &Shared) {
    let ui = ctx.ui();
    let a = ui.global::<Admin>();
    let c = ctx.clone();
    a.on_yp_show(move || {
        let ui = c.ui();
        let a = ui.global::<Admin>();
        let list = shop_years(&c.store.borrow());
        a.set_yp_years(fmt::strings(list.iter().map(|y| y.choice())));
        a.set_yp_year(default_choice(&list) as i32);
        refresh(&c);
        a.set_yp_open(true);
    });
    let c = ctx.clone();
    a.on_yp_year_changed(move || refresh(&c));
    let c = ctx.clone();
    a.on_yp_save(move || save(&c));
    let c = ctx.clone();
    a.on_yp_summary(move || save_summary(&c));
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn years_run_from_the_first_entry_to_now_newest_first() {
        let list = years(Some(date!(2024 - 06 - 15)), date!(2026 - 11 - 19), Month::April);
        let labels: Vec<_> = list.iter().map(|y| (y.label.as_str(), y.from, y.to, y.so_far)).collect();
        assert_eq!(
            labels,
            [
                ("2026-27", date!(2026 - 04 - 01), date!(2026 - 11 - 19), true),
                ("2025-26", date!(2025 - 04 - 01), date!(2026 - 03 - 31), false),
                ("2024-25", date!(2024 - 04 - 01), date!(2025 - 03 - 31), false),
            ]
        );
        assert_eq!(default_choice(&list), 1, "the last year that has ended");
        assert_eq!(list[1].folder(), "Year 2025-26");
        assert_eq!(list[0].folder(), "Year 2026-27 so far");
        // A shop in its first year, or with no entries yet, has only this year.
        let first = years(Some(date!(2026 - 04 - 01)), date!(2026 - 11 - 19), Month::April);
        assert_eq!((first.len(), default_choice(&first)), (1, 0));
        assert_eq!(years(None, date!(2026 - 11 - 19), Month::April).len(), 1);
        // On the first day of a year, the year just ended is offered.
        let april = years(Some(date!(2026 - 03 - 31)), date!(2026 - 04 - 01), Month::April);
        assert_eq!((april.len(), april[1].to), (2, date!(2026 - 03 - 31)));
        // A shop whose year runs January to December.
        let cal = years(Some(date!(2025 - 03 - 01)), date!(2026 - 02 - 10), Month::January);
        assert_eq!((cal[1].label.as_str(), cal[1].from, cal[1].to), ("2025", date!(2025 - 01 - 01), date!(2025 - 12 - 31)));
    }

    #[test]
    fn twelve_reports_two_files_each() {
        let y = Year { label: "2025-26".into(), from: date!(2025 - 04 - 01), to: date!(2026 - 03 - 31), so_far: false };
        let s = specs(&y);
        assert_eq!(s.len(), 12);
        assert!(s.iter().all(|r| r.from == y.from && r.to == y.to && r.as_of == y.to));
        assert_eq!(s.iter().filter(|r| r.has_period()).count(), 7, "the other five are as of the year end");
    }
}
