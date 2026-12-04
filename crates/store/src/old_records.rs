//! The old program's records (switch-over module §4): the bills and vendor bills the shop's
//! previous billing program kept, one Access 97 database per financial year, brought in once
//! to look back on. They are kept apart from the books: they never change stock, dues, GST,
//! or any account, so the books stay balanced and the stock stays the counted stock.
//!
//! The year files are read on the development Mac (`local-retail --convert-old-records`,
//! which has mdbtools' `mdb-export` write each table as CSV text); [`convert`] turns those
//! tables into [`OldRecords`], saved as one records file ([`write_file`], an SQLite file of
//! its own). The owner brings the file in from Settings after a preview of what it holds
//! ([`Store::import_old_records`]). Bringing a file in again replaces the old records, so the
//! final import on the go-live day uses the latest copy from the shop PC.
//!
//! What comes over: each bill (number, day, time, the customer's name when one was typed,
//! the item names as typed, each line's tag code, quantity, price, discount, and amount, and
//! the bill's discount, round-off, and total, with the VAT or GST inside it where the old
//! program recorded a rate); each vendor bill and goods sent back (the vendor, bill number
//! and date, value before tax, tax, and total), the vendors with the same GSTIN or name
//! merged into one; and each old tag's code with the item, size, and price it was printed
//! with, for the opening-stock price check. Customer returns and estimates are counted and
//! left out: neither is a sale.

use std::collections::BTreeMap;
use std::path::Path;

use retail_domain::{Paise, Qty};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use time::Date;

use crate::clock::{display_date, fmt_date, now_string, parse_date};
use crate::import::parse_csv;
use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// What the records file says it is, and the layout of its tables.
const FILE_FORMAT: &str = "local-retail old records";
const FILE_VERSION: &str = "1";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OldBillLine {
    pub item: String,
    pub tag: String,
    pub qty: Qty,
    /// The price of one, as on the bill (with VAT or GST).
    pub rate: Paise,
    pub discount: Paise,
    pub amount: Paise,
    pub tax_bps: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OldBill {
    /// The id in the shop's database; 0 before the records are brought in.
    pub id: i64,
    pub fy: String,
    pub number: String,
    /// `YYYY-MM-DD`.
    pub date: String,
    /// `HH:MM`, 24-hour; empty when not recorded.
    pub time: String,
    pub customer: String,
    pub pay_mode: String,
    pub gross: Paise,
    pub discount: Paise,
    pub round_off: Paise,
    pub total: Paise,
    pub tax: Paise,
    pub pieces: Qty,
    pub lines: Vec<OldBillLine>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OldVendor {
    pub name: String,
    pub gstin: String,
    pub phone: String,
    pub address: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OldPurchaseKind {
    Bill,
    /// Goods sent back to the vendor.
    Return,
}

impl OldPurchaseKind {
    fn as_str(self) -> &'static str {
        match self {
            OldPurchaseKind::Bill => "bill",
            OldPurchaseKind::Return => "return",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldPurchase {
    pub fy: String,
    pub kind: OldPurchaseKind,
    /// The vendor's place in [`OldRecords::vendors`].
    pub vendor: usize,
    pub bill_no: String,
    pub bill_date: String,
    pub date: String,
    pub taxable: Paise,
    pub tax: Paise,
    pub total: Paise,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OldTag {
    pub code: String,
    pub item: String,
    pub size: String,
    pub price: Paise,
    pub mrp: Paise,
}

/// Everything a records file holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OldRecords {
    /// The shop's name as the old program had it.
    pub shop: String,
    pub source: String,
    pub converted_at: String,
    pub bills: Vec<OldBill>,
    pub purchases: Vec<OldPurchase>,
    pub vendors: Vec<OldVendor>,
    pub tags: Vec<OldTag>,
    /// What was counted and not brought over, in words ("12 customer returns, 2019-20 to
    /// 2020-21").
    pub left_out: Vec<String>,
}

/// One financial year of old records.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OldYear {
    pub fy: String,
    pub bills: i64,
    pub sales: Paise,
    /// The first and last day with a bill, `YYYY-MM-DD`.
    pub first: String,
    pub last: String,
    pub vendor_bills: i64,
    /// Vendor bills less goods sent back.
    pub purchases: Paise,
}

/// What old records hold, year by year, for the preview and Settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OldSummary {
    pub shop: String,
    pub years: Vec<OldYear>,
    pub bills: i64,
    pub sales: Paise,
    pub vendor_bills: i64,
    pub purchases: Paise,
    pub vendors: i64,
    pub tags: i64,
    pub first: String,
    pub last: String,
    pub left_out: Vec<String>,
    /// When they were brought in (`YYYY-MM-DD HH:MM:SS`); empty in a preview.
    pub imported_at: String,
}

impl OldSummary {
    fn finish(mut self) -> OldSummary {
        self.years.sort_by(|a, b| a.fy.cmp(&b.fy));
        self.bills = self.years.iter().map(|y| y.bills).sum();
        self.sales = self.years.iter().map(|y| y.sales).sum();
        self.vendor_bills = self.years.iter().map(|y| y.vendor_bills).sum();
        self.purchases = self.years.iter().map(|y| y.purchases).sum();
        self.first = self.years.iter().filter(|y| !y.first.is_empty()).map(|y| y.first.clone()).min().unwrap_or_default();
        self.last = self.years.iter().map(|y| y.last.clone()).max().unwrap_or_default();
        self
    }
}

impl OldRecords {
    /// The years, bills, vendor bills, and totals the records hold.
    pub fn summary(&self) -> OldSummary {
        let mut years: BTreeMap<String, OldYear> = BTreeMap::new();
        for b in &self.bills {
            let y = years.entry(b.fy.clone()).or_insert_with(|| OldYear { fy: b.fy.clone(), ..Default::default() });
            y.bills += 1;
            y.sales = y.sales + b.total;
            if y.first.is_empty() || b.date < y.first {
                y.first = b.date.clone();
            }
            if b.date > y.last {
                y.last = b.date.clone();
            }
        }
        for p in &self.purchases {
            let y = years.entry(p.fy.clone()).or_insert_with(|| OldYear { fy: p.fy.clone(), ..Default::default() });
            match p.kind {
                OldPurchaseKind::Bill => {
                    y.vendor_bills += 1;
                    y.purchases = y.purchases + p.total;
                }
                OldPurchaseKind::Return => y.purchases = y.purchases - p.total,
            }
        }
        OldSummary {
            shop: self.shop.clone(),
            years: years.into_values().collect(),
            vendors: self.vendors.len() as i64,
            tags: self.tags.len() as i64,
            left_out: self.left_out.clone(),
            ..Default::default()
        }
        .finish()
    }
}

// ---------------------------------------------------------------------------------------
// Reading the old program's tables

/// One table as `mdb-export` writes it: a header row of column names, then the rows.
struct Table {
    head: BTreeMap<String, usize>,
    rows: Vec<Vec<String>>,
}

impl Table {
    fn parse(text: &str) -> Table {
        let mut rows = parse_csv(text);
        if rows.is_empty() {
            return Table { head: BTreeMap::new(), rows };
        }
        let head = rows.remove(0).into_iter().enumerate().map(|(i, h)| (h.trim().to_ascii_uppercase(), i)).collect();
        Table { head, rows }
    }

    fn has(&self, col: &str) -> bool {
        self.head.contains_key(col)
    }

    /// The cell, trimmed; empty when the column or cell is missing.
    fn get<'a>(&self, row: &'a [String], col: &str) -> &'a str {
        self.head.get(col).and_then(|&i| row.get(i)).map(|s| s.trim()).unwrap_or("")
    }

    /// The cell's words with single spaces (names and addresses can hold line breaks).
    fn text(&self, row: &[String], col: &str) -> String {
        tidy(self.get(row, col))
    }

    fn paise(&self, row: &[String], col: &str) -> Paise {
        amount(self.get(row, col))
    }

    fn qty(&self, row: &[String], col: &str) -> Qty {
        Qty(round_f(self.get(row, col).parse::<f64>().unwrap_or(0.0) * 1000.0))
    }

    /// A day as `mdb-export -T '%Y-%m-%d %H:%M:%S'` writes it, or in its own `MM/DD/YY`.
    fn date(&self, row: &[String], col: &str) -> String {
        day(self.get(row, col))
    }
}

fn tidy(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn round_f(x: f64) -> i64 {
    if x.is_finite() { x.round() as i64 } else { 0 }
}

/// An amount in rupees as the old program stored it ("548.8200000000001") in paise.
fn amount(s: &str) -> Paise {
    Paise(round_f(s.parse::<f64>().unwrap_or(0.0) * 100.0))
}

/// A tax rate in percent ("5.5") as basis points.
fn rate_bps(s: &str) -> i64 {
    round_f(s.parse::<f64>().unwrap_or(0.0) * 100.0).max(0)
}

/// `2025-04-10 00:00:00`, `2025-04-10`, or `04/10/25 00:00:00` (month first) as `2025-04-10`;
/// empty when it is not a day.
fn day(s: &str) -> String {
    let d = s.split_whitespace().next().unwrap_or("");
    if d.len() == 10 && d.as_bytes()[4] == b'-' {
        return parse_date(d).map(fmt_date).unwrap_or_default();
    }
    let parts: Vec<&str> = d.split('/').collect();
    if let [m, dd, y] = parts[..] {
        let y = if y.len() == 2 { format!("20{y}") } else { y.to_string() };
        return parse_date(&format!("{y}-{m:0>2}-{dd:0>2}")).map(fmt_date).unwrap_or_default();
    }
    String::new()
}

/// `10:48 AM` as `10:48`, `12:05 AM` as `00:05`, `04:49 PM` as `16:49`; `HH:MM` as it is.
fn clock(s: &str) -> String {
    let s = s.trim();
    let (hm, pm) = match s.rsplit_once(' ') {
        Some((hm, ap)) if ap.eq_ignore_ascii_case("pm") => (hm, Some(true)),
        Some((hm, ap)) if ap.eq_ignore_ascii_case("am") => (hm, Some(false)),
        _ => (s, None),
    };
    let Some((h, m)) = hm.split_once(':') else { return String::new() };
    let (Ok(mut h), Ok(m)) = (h.trim().parse::<u32>(), m.trim().get(..2).unwrap_or("").parse::<u32>()) else { return String::new() };
    match pm {
        Some(true) if h < 12 => h += 12,
        Some(false) if h == 12 => h = 0,
        _ => {}
    }
    if h > 23 || m > 59 { String::new() } else { format!("{h:02}:{m:02}") }
}

/// A GSTIN when the text is one (checksum and all); empty otherwise. Before GST the old
/// program's "CST number" held other numbers.
fn gstin(s: &str) -> String {
    let g = s.trim().to_ascii_uppercase();
    if retail_domain::gst::validate_gstin(&g).is_ok() { g } else { String::new() }
}

/// The vendor's bill date when it is one: on or before the day the bill was entered (a week
/// of leeway) and less than a year before it. The old program took mistyped years (2216 for
/// 2016); then, or when none was typed, the day it was entered.
fn plausible_bill_date(bill: &str, entered: &str) -> String {
    let (Ok(b), Ok(e)) = (parse_date(bill), parse_date(entered)) else { return entered.to_string() };
    if b <= e + time::Duration::days(7) && b >= e - time::Duration::days(366) { bill.to_string() } else { entered.to_string() }
}

/// How vendor names are matched: letters and digits only, lower case.
fn name_key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}

/// The year files the old program's company file (`Royal.Cny`, table `COMPTRANS`) lists:
/// each financial year's label and its database file's name, oldest first.
pub fn year_files(comptrans_csv: &str) -> Vec<(String, String)> {
    let t = Table::parse(comptrans_csv);
    let mut out: Vec<(String, String)> = t
        .rows
        .iter()
        .filter_map(|r| {
            let start = parse_date(&day(t.get(r, "STARTDATE"))).ok()?;
            let file = t.get(r, "DBNAME");
            if file.is_empty() {
                return None;
            }
            let (label, _) = retail_domain::numbering::financial_year(start, start.month());
            Some((label, file.to_string()))
        })
        .collect();
    out.sort();
    out
}

/// The shop's name in the old program's company file (table `COMPMASTER`).
pub fn shop_name(compmaster_csv: &str) -> String {
    let t = Table::parse(compmaster_csv);
    t.rows.first().map(|r| t.text(r, "COMPNAME")).unwrap_or_default()
}

/// The tables [`convert`] reads from each year file.
pub const YEAR_TABLES: [&str; 14] = [
    "ITEMMASTER",
    "ACCTRANS",
    "SALESITEM",
    "CASHBILL",
    "CASHBILLITEM",
    "CREDITBILL",
    "CREDITBILLITEM",
    "RETURNBILL",
    "ESTIMATEBILL",
    "PURCHASEMASTER",
    "PURCHASEITEM",
    "PURCHASERETURNMASTER",
    "PURCHASERETURNITEM",
    "BARCODEMASTER",
];

/// One year file's tables as CSV text, by table name. A table the file does not have is
/// left out or empty.
#[derive(Debug, Clone, Default)]
pub struct YearTables {
    pub fy: String,
    pub tables: BTreeMap<String, String>,
}

impl YearTables {
    fn table(&self, name: &str) -> Table {
        Table::parse(self.tables.get(name).map(String::as_str).unwrap_or(""))
    }
}

struct Account {
    name: String,
    gstin: String,
    phone: String,
    address: String,
}

/// A vendor as one vendor bill named them, before the same vendor's spellings are merged.
struct SeenVendor {
    name: String,
    gstin: String,
    phone: String,
    address: String,
    /// The bill's date, so the latest spelling wins.
    date: String,
}

fn find(parent: &mut [usize], i: usize) -> usize {
    let mut r = i;
    while parent[r] != r {
        r = parent[r];
    }
    let mut i = i;
    while parent[i] != r {
        let next = parent[i];
        parent[i] = r;
        i = next;
    }
    r
}

/// Turns the old program's year files into records: bills, vendor bills (vendors with the
/// same GSTIN or name merged), and old tags (a later year's tag replaces an earlier one with
/// the same code). Fails when a year file has no bills table.
pub fn convert(shop: &str, source: &str, years: &[YearTables]) -> StoreResult<OldRecords> {
    let mut rec = OldRecords { shop: tidy(shop), source: source.into(), converted_at: now_string(), ..Default::default() };
    let mut seen: Vec<SeenVendor> = Vec::new();
    let mut raw_purchases: Vec<(OldPurchase, usize)> = Vec::new();
    let mut tags: BTreeMap<String, OldTag> = BTreeMap::new();
    let mut returns: Vec<(String, i64)> = Vec::new();
    let mut estimates: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let mut years: Vec<&YearTables> = years.iter().collect();
    years.sort_by(|a, b| a.fy.cmp(&b.fy));
    for y in years {
        let cash = y.table("CASHBILL");
        if !cash.has("NETAMOUNT") || !cash.has("VCHBILLNO") {
            return invalid(format!("The {} year file has no bills table the converter knows (CASHBILL)", y.fy));
        }
        let im = y.table("ITEMMASTER");
        let items: BTreeMap<String, String> = im.rows.iter().map(|r| (im.get(r, "ITEMNO").to_string(), im.text(r, "ITEMNAME"))).collect();
        let at = y.table("ACCTRANS");
        let accounts: BTreeMap<String, Account> = at
            .rows
            .iter()
            .map(|r| {
                let address = ["ADDRESS1", "ADDRESS2", "ADDRESS3", "ADDRESS4"].iter().map(|c| at.text(r, c)).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
                let name = if at.text(r, "ACCNAME").is_empty() { at.text(r, "PNAME") } else { at.text(r, "ACCNAME") };
                (at.get(r, "ACCNO").to_string(), Account { name, gstin: gstin(at.get(r, "CSTNO")), phone: at.text(r, "PHONE"), address })
            })
            .collect();
        let si = y.table("SALESITEM");
        let vat: BTreeMap<(String, String), i64> = si.rows.iter().map(|r| ((si.get(r, "TRANSNO").to_string(), si.get(r, "SLNO").to_string()), rate_bps(si.get(r, "VAT")))).collect();
        let item_name = |no: &str| items.get(no).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| format!("Item {no}"));

        for (head, lines, mode) in [(cash, "CASHBILLITEM", "Cash"), (y.table("CREDITBILL"), "CREDITBILLITEM", "Credit")] {
            let lt = y.table(lines);
            let mut by_bill: BTreeMap<&str, Vec<&Vec<String>>> = BTreeMap::new();
            for r in &lt.rows {
                by_bill.entry(lt.get(r, "TRANSNO")).or_default().push(r);
            }
            for h in &head.rows {
                let trans = head.get(h, "TRANSNO");
                let mut ls = by_bill.remove(trans).unwrap_or_default();
                ls.sort_by_key(|r| lt.get(r, "SLNO").parse::<i64>().unwrap_or(0));
                let lines: Vec<OldBillLine> = ls
                    .iter()
                    .map(|r| OldBillLine {
                        item: item_name(lt.get(r, "ITEMNO")),
                        tag: lt.text(r, "SERIALNO"),
                        qty: lt.qty(r, "QUANTITY"),
                        rate: lt.paise(r, "RATE"),
                        discount: lt.paise(r, "DISCAMT"),
                        amount: lt.paise(r, "AMOUNT"),
                        tax_bps: vat.get(&(trans.to_string(), lt.get(r, "SLNO").to_string())).copied().unwrap_or(0),
                    })
                    .collect();
                let tax = lines.iter().map(|l| retail_domain::money::div_round(l.amount.0 as i128 * l.tax_bps as i128, 10_000 + l.tax_bps as i128)).sum::<i64>();
                let customer = if mode == "Credit" { accounts.get(head.get(h, "ACCNO")).map(|a| a.name.clone()).unwrap_or_default() } else { head.text(h, "PARTY") };
                let number = if head.get(h, "VCHBILLNO").is_empty() { head.get(h, "VCHNO").to_string() } else { head.get(h, "VCHBILLNO").to_string() };
                let date = head.date(h, "VCHDATE");
                if date.is_empty() {
                    continue;
                }
                let discount = head.paise(h, "DISCOUNT");
                rec.bills.push(OldBill {
                    id: 0,
                    fy: y.fy.clone(),
                    number,
                    date,
                    time: clock(head.get(h, "VCHTIME")),
                    customer,
                    pay_mode: mode.into(),
                    gross: head.paise(h, "AMOUNT") + discount,
                    discount,
                    round_off: head.paise(h, "ROUNDOFF"),
                    total: head.paise(h, "NETAMOUNT"),
                    tax: Paise(tax),
                    pieces: lines.iter().map(|l| l.qty).fold(Qty::ZERO, |a, b| a + b),
                    lines,
                });
            }
        }

        let rb = y.table("RETURNBILL");
        if !rb.rows.is_empty() {
            returns.push((y.fy.clone(), rb.rows.len() as i64));
        }
        let eb = y.table("ESTIMATEBILL");
        estimates.extend(eb.rows.iter().map(|r| eb.get(r, "TRANSNO").to_string()));

        for (head, lines, kind) in [(y.table("PURCHASEMASTER"), "PURCHASEITEM", OldPurchaseKind::Bill), (y.table("PURCHASERETURNMASTER"), "PURCHASERETURNITEM", OldPurchaseKind::Return)] {
            let lt = y.table(lines);
            let mut parts: BTreeMap<&str, (Paise, Paise)> = BTreeMap::new();
            for r in &lt.rows {
                let net = lt.paise(r, "GROSSAMT") - lt.paise(r, "DISCOUNT");
                let e = parts.entry(lt.get(r, "TRANSNO")).or_default();
                e.0 = e.0 + net;
                e.1 = e.1 + (lt.paise(r, "AMOUNT") - net);
            }
            for h in &head.rows {
                let date = head.date(h, "VCHDATE");
                if date.is_empty() {
                    continue;
                }
                let bill_date = plausible_bill_date(&head.date(h, "BILLDATE"), &date);
                // Most vendor bills were entered against the CASH account with the vendor's
                // name typed on the bill: an account's details are the vendor's only when it
                // is the vendor's own account (the same name, or no name typed).
                let typed = head.text(h, "PARTYNAME");
                let own = accounts.get(head.get(h, "ACCNO")).filter(|a| typed.is_empty() || name_key(&a.name) == name_key(&typed));
                let name = if typed.is_empty() { own.map(|a| a.name.clone()).unwrap_or_default() } else { typed };
                let name = if name.is_empty() { "Vendor without a name".to_string() } else { name };
                let g = Some(gstin(head.get(h, "PARTYCSTNO"))).filter(|g| !g.is_empty()).or_else(|| own.map(|a| a.gstin.clone())).unwrap_or_default();
                seen.push(SeenVendor {
                    name,
                    gstin: g,
                    phone: own.map(|a| a.phone.clone()).unwrap_or_default(),
                    address: own.map(|a| a.address.clone()).filter(|a| !a.is_empty()).unwrap_or_else(|| head.text(h, "PARTYADDRESS")),
                    date: bill_date.clone(),
                });
                let (taxable, tax) = parts.get(head.get(h, "TRANSNO")).copied().unwrap_or((head.paise(h, "AMOUNT"), Paise::ZERO));
                raw_purchases.push((
                    OldPurchase { fy: y.fy.clone(), kind, vendor: 0, bill_no: head.text(h, "VCHBILLNO"), bill_date, date, taxable, tax, total: head.paise(h, "NETAMOUNT") },
                    seen.len() - 1,
                ));
            }
        }

        let bm = y.table("BARCODEMASTER");
        for r in &bm.rows {
            let code = bm.text(r, "SERIALNO");
            if code.is_empty() {
                continue;
            }
            tags.insert(code.clone(), OldTag { code, item: item_name(bm.get(r, "ITEMNO")), size: bm.text(r, "SIZE"), price: bm.paise(r, "SALEPRICE"), mrp: bm.paise(r, "MRP") });
        }
    }

    // One vendor however the old program spelt them: the same GSTIN, or the same name in
    // letters and digits, is the same vendor. The latest bill's spelling and details win.
    let mut parent: Vec<usize> = (0..seen.len()).collect();
    let mut first_with: BTreeMap<String, usize> = BTreeMap::new();
    for (i, v) in seen.iter().enumerate() {
        let mut keys = vec![format!("n:{}", name_key(&v.name))];
        if !v.gstin.is_empty() {
            keys.push(format!("g:{}", v.gstin));
        }
        for k in keys {
            match first_with.get(&k) {
                Some(&j) => {
                    let (a, b) = (find(&mut parent, i), find(&mut parent, j));
                    parent[a] = b;
                }
                None => {
                    first_with.insert(k, i);
                }
            }
        }
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for i in 0..seen.len() {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    let mut vendors: Vec<(OldVendor, Vec<usize>)> = groups
        .into_values()
        .map(|mut members| {
            members.sort_by(|a, b| seen[*b].date.cmp(&seen[*a].date).then(b.cmp(a)));
            let latest = |f: fn(&SeenVendor) -> &String| members.iter().map(|&i| f(&seen[i])).find(|s| !s.is_empty()).cloned().unwrap_or_default();
            let v = OldVendor { name: seen[members[0]].name.clone(), gstin: latest(|v| &v.gstin), phone: latest(|v| &v.phone), address: latest(|v| &v.address) };
            (v, members)
        })
        .collect();
    vendors.sort_by(|a, b| a.0.name.to_lowercase().cmp(&b.0.name.to_lowercase()));
    let mut place = vec![0usize; seen.len()];
    for (n, (_, members)) in vendors.iter().enumerate() {
        for &m in members {
            place[m] = n;
        }
    }
    rec.vendors = vendors.into_iter().map(|(v, _)| v).collect();
    rec.purchases = raw_purchases.into_iter().map(|(mut p, i)| {
        p.vendor = place[i];
        p
    }).collect();
    rec.purchases.sort_by(|a, b| a.bill_date.cmp(&b.bill_date).then(a.date.cmp(&b.date)));
    rec.bills.sort_by(|a, b| a.date.cmp(&b.date).then(a.time.cmp(&b.time)).then(a.number.cmp(&b.number)));
    rec.tags = tags.into_values().collect();

    let years_text = |list: &[String]| match (list.first(), list.last()) {
        (Some(a), Some(b)) if a != b => format!(", {a} to {b}"),
        (Some(a), _) => format!(", {a}"),
        _ => String::new(),
    };
    let n: i64 = returns.iter().map(|r| r.1).sum();
    if n > 0 {
        let ys: Vec<String> = returns.iter().map(|r| r.0.clone()).collect();
        rec.left_out.push(format!("{} customer {}{} (not sales, and not taken off the sales)", n, if n == 1 { "return" } else { "returns" }, years_text(&ys)));
    }
    if !estimates.is_empty() {
        let n = estimates.len();
        rec.left_out.push(format!("{n} {} (quotations, not sales)", if n == 1 { "estimate" } else { "estimates" }));
    }
    Ok(rec)
}

// ---------------------------------------------------------------------------------------
// The records file

fn insert_all(conn: &Connection, rec: &OldRecords) -> StoreResult<()> {
    {
        let mut st = conn.prepare("INSERT INTO old_vendors(id, name, gstin, phone, address) VALUES (?1, ?2, ?3, ?4, ?5)")?;
        for (i, v) in rec.vendors.iter().enumerate() {
            st.execute(params![i as i64 + 1, v.name, v.gstin, v.phone, v.address])?;
        }
    }
    {
        let mut bill = conn.prepare("INSERT INTO old_bills(id, fy, number, date, time, customer, pay_mode, gross, discount, round_off, total, tax, pieces) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)")?;
        let mut line = conn.prepare("INSERT INTO old_bill_lines(bill_id, line_no, item, tag, qty, rate, discount, amount, tax_bps) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)")?;
        for (i, b) in rec.bills.iter().enumerate() {
            let id = i as i64 + 1;
            bill.execute(params![id, b.fy, b.number, b.date, b.time, b.customer, b.pay_mode, b.gross.0, b.discount.0, b.round_off.0, b.total.0, b.tax.0, b.pieces.0])?;
            for (n, l) in b.lines.iter().enumerate() {
                line.execute(params![id, n as i64 + 1, l.item, l.tag, l.qty.0, l.rate.0, l.discount.0, l.amount.0, l.tax_bps])?;
            }
        }
    }
    {
        let mut st = conn.prepare("INSERT INTO old_purchases(fy, kind, vendor_id, bill_no, bill_date, date, taxable, tax, total) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)")?;
        for p in &rec.purchases {
            if p.vendor >= rec.vendors.len() {
                return invalid("The records file names a vendor it does not have");
            }
            st.execute(params![p.fy, p.kind.as_str(), p.vendor as i64 + 1, p.bill_no, p.bill_date, p.date, p.taxable.0, p.tax.0, p.total.0])?;
        }
    }
    {
        let mut st = conn.prepare("INSERT INTO old_tags(code, item, size, price, mrp) VALUES (?1, ?2, ?3, ?4, ?5)")?;
        for t in &rec.tags {
            st.execute(params![t.code, t.item, t.size, t.price.0, t.mrp.0])?;
        }
    }
    Ok(())
}

fn load_all(conn: &Connection) -> StoreResult<OldRecords> {
    let mut rec = OldRecords::default();
    let mut st = conn.prepare("SELECT id, name, gstin, phone, address FROM old_vendors ORDER BY id")?;
    let mut ids: BTreeMap<i64, usize> = BTreeMap::new();
    for (n, v) in st.query_map([], |r| Ok((r.get::<_, i64>(0)?, OldVendor { name: r.get(1)?, gstin: r.get(2)?, phone: r.get(3)?, address: r.get(4)? })))?.enumerate() {
        let (id, v) = v?;
        ids.insert(id, n);
        rec.vendors.push(v);
    }
    let mut lines: BTreeMap<i64, Vec<OldBillLine>> = BTreeMap::new();
    let mut st = conn.prepare("SELECT bill_id, item, tag, qty, rate, discount, amount, tax_bps FROM old_bill_lines ORDER BY bill_id, line_no")?;
    for l in st.query_map([], |r| {
        Ok((r.get::<_, i64>(0)?, OldBillLine { item: r.get(1)?, tag: r.get(2)?, qty: Qty(r.get(3)?), rate: Paise(r.get(4)?), discount: Paise(r.get(5)?), amount: Paise(r.get(6)?), tax_bps: r.get(7)? }))
    })? {
        let (id, l) = l?;
        lines.entry(id).or_default().push(l);
    }
    let mut st = conn.prepare(&format!("SELECT {BILL_COLUMNS} FROM old_bills ORDER BY id"))?;
    rec.bills = st.query_map([], map_bill)?.collect::<Result<_, _>>()?;
    for b in &mut rec.bills {
        b.lines = lines.remove(&b.id).unwrap_or_default();
        b.id = 0;
    }
    let mut st = conn.prepare("SELECT fy, kind, vendor_id, bill_no, bill_date, date, taxable, tax, total FROM old_purchases ORDER BY id")?;
    let rows = st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, String>(4)?,
            r.get::<_, String>(5)?,
            Paise(r.get(6)?),
            Paise(r.get(7)?),
            Paise(r.get(8)?),
        ))
    })?;
    for p in rows {
        let (fy, kind, vid, bill_no, bill_date, date, taxable, tax, total) = p?;
        let Some(&vendor) = ids.get(&vid) else { return invalid("The records file names a vendor it does not have") };
        let kind = if kind == "return" { OldPurchaseKind::Return } else { OldPurchaseKind::Bill };
        rec.purchases.push(OldPurchase { fy, kind, vendor, bill_no, bill_date, date, taxable, tax, total });
    }
    let mut st = conn.prepare("SELECT code, item, size, price, mrp FROM old_tags ORDER BY code")?;
    rec.tags = st.query_map([], |r| Ok(OldTag { code: r.get(0)?, item: r.get(1)?, size: r.get(2)?, price: Paise(r.get(3)?), mrp: Paise(r.get(4)?) }))?.collect::<Result<_, _>>()?;
    Ok(rec)
}

const BILL_COLUMNS: &str = "id, fy, number, date, time, customer, pay_mode, gross, discount, round_off, total, tax, pieces";

fn map_bill(r: &rusqlite::Row) -> rusqlite::Result<OldBill> {
    Ok(OldBill {
        id: r.get(0)?,
        fy: r.get(1)?,
        number: r.get(2)?,
        date: r.get(3)?,
        time: r.get(4)?,
        customer: r.get(5)?,
        pay_mode: r.get(6)?,
        gross: Paise(r.get(7)?),
        discount: Paise(r.get(8)?),
        round_off: Paise(r.get(9)?),
        total: Paise(r.get(10)?),
        tax: Paise(r.get(11)?),
        pieces: Qty(r.get(12)?),
        lines: Vec::new(),
    })
}

/// Saves the records as a records file at `path`, replacing any file there.
pub fn write_file(path: &Path, rec: &OldRecords) -> StoreResult<()> {
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    let mut conn = Connection::open(path)?;
    // The same tables as in the shop's database; old_import stays empty in a file.
    conn.execute_batch(crate::db::MIGRATION_023)?;
    conn.execute_batch("CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);")?;
    let tx = conn.transaction()?;
    insert_all(&tx, rec)?;
    for (k, v) in [("format", FILE_FORMAT), ("version", FILE_VERSION), ("shop", &rec.shop), ("source", &rec.source), ("converted_at", &rec.converted_at), ("left_out", &rec.left_out.join("\n"))] {
        tx.execute("INSERT INTO meta(key, value) VALUES (?1, ?2)", (k, v))?;
    }
    tx.commit()?;
    Ok(())
}

/// Reads a records file [`write_file`] made. Anything else is refused with a reason.
pub fn read_file(path: &Path) -> StoreResult<OldRecords> {
    let not_one = || invalid("This is not an old records file. Choose the file the converter made from the old program (it ends in .oldrecords).");
    let Ok(conn) = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX) else { return not_one() };
    let meta = |k: &str| -> Option<String> { conn.query_row("SELECT value FROM meta WHERE key = ?1", [k], |r| r.get(0)).ok() };
    if meta("format").as_deref() != Some(FILE_FORMAT) {
        return not_one();
    }
    if meta("version").as_deref() != Some(FILE_VERSION) {
        return invalid("This old records file was made by a newer version of the app. Update the app, then bring it in.");
    }
    let mut rec = load_all(&conn)?;
    rec.shop = meta("shop").unwrap_or_default();
    rec.source = meta("source").unwrap_or_default();
    rec.converted_at = meta("converted_at").unwrap_or_default();
    rec.left_out = meta("left_out").unwrap_or_default().lines().map(String::from).filter(|l| !l.is_empty()).collect();
    Ok(rec)
}

// ---------------------------------------------------------------------------------------
// In the shop's database

/// One old bill in a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldBillRow {
    pub id: i64,
    pub fy: String,
    pub number: String,
    pub date: String,
    pub time: String,
    pub customer: String,
    pub pieces: Qty,
    pub discount: Paise,
    pub total: Paise,
}

/// Old bills that match a search, and how many and how much in all.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OldBillList {
    pub rows: Vec<OldBillRow>,
    pub matching: i64,
    pub total: Paise,
}

/// Bills from this app and from the old program between two days.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PeriodSales {
    /// Finalized bills in this app.
    pub bills: i64,
    pub total: Paise,
    pub old_bills: i64,
    pub old_total: Paise,
}

impl PeriodSales {
    pub fn all_bills(&self) -> i64 {
        self.bills + self.old_bills
    }
    pub fn all_total(&self) -> Paise {
        self.total + self.old_total
    }
}

/// Purchases from one vendor in the old records: vendor bills less goods sent back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldVendorPurchases {
    pub name: String,
    pub gstin: String,
    pub bills: i64,
    pub taxable: Paise,
    pub tax: Paise,
    pub total: Paise,
    pub returned: Paise,
}

/// The price an old tag was printed with, when the old records have the tag.
pub(crate) fn old_tag_price(conn: &Connection, code: &str) -> StoreResult<Option<Paise>> {
    Ok(conn.query_row("SELECT price FROM old_tags WHERE code = ?1 AND price > 0", [code.trim()], |r| r.get::<_, i64>(0)).optional()?.map(Paise))
}

fn csv_cell(s: &str) -> String {
    if s.contains([',', '"', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

impl Store {
    /// Brings old records in, replacing any brought in before. They never touch the books,
    /// stock, or dues. Owner only.
    pub fn import_old_records(&mut self, owner: &User, rec: &OldRecords) -> StoreResult<OldSummary> {
        require_owner(owner)?;
        if rec.bills.is_empty() && rec.purchases.is_empty() {
            return invalid("The records file has no bills or vendor bills");
        }
        let summary = rec.summary();
        self.tx(|tx| {
            tx.execute_batch("DELETE FROM old_bill_lines; DELETE FROM old_bills; DELETE FROM old_purchases; DELETE FROM old_vendors; DELETE FROM old_tags; DELETE FROM old_import;")?;
            insert_all(tx, rec)?;
            tx.execute(
                "INSERT INTO old_import(id, shop, source, converted_at, left_out, imported_at, imported_by) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6)",
                params![rec.shop, rec.source, rec.converted_at, rec.left_out.join("\n"), now_string(), owner.id],
            )?;
            audit(tx, Some(owner.id), "old_records.import", "old_import", Some(1), &format!("{} bills, {} vendor bills, {} to {}", summary.bills, summary.vendor_bills, summary.first, summary.last))?;
            Ok(())
        })?;
        Ok(summary)
    }

    /// The old records brought in, year by year; None before any are.
    pub fn old_summary(&self) -> StoreResult<Option<OldSummary>> {
        let head: Option<(String, String, String)> = self.conn().query_row("SELECT shop, left_out, imported_at FROM old_import WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
        let Some((shop, left_out, imported_at)) = head else { return Ok(None) };
        let mut years: BTreeMap<String, OldYear> = BTreeMap::new();
        let mut st = self.conn().prepare("SELECT fy, COUNT(*), SUM(total), MIN(date), MAX(date) FROM old_bills GROUP BY fy")?;
        for y in st.query_map([], |r| Ok(OldYear { fy: r.get(0)?, bills: r.get(1)?, sales: Paise(r.get(2)?), first: r.get(3)?, last: r.get(4)?, ..Default::default() }))? {
            let y = y?;
            years.insert(y.fy.clone(), y);
        }
        let mut st = self.conn().prepare("SELECT fy, SUM(kind = 'bill'), SUM(CASE kind WHEN 'bill' THEN total ELSE -total END) FROM old_purchases GROUP BY fy")?;
        for p in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, Paise(r.get(2)?))))? {
            let (fy, n, total) = p?;
            let y = years.entry(fy.clone()).or_insert_with(|| OldYear { fy, ..Default::default() });
            y.vendor_bills = n;
            y.purchases = total;
        }
        let count = |sql: &str| -> StoreResult<i64> { Ok(self.conn().query_row(sql, [], |r| r.get(0))?) };
        Ok(Some(
            OldSummary {
                shop,
                years: years.into_values().collect(),
                vendors: count("SELECT COUNT(*) FROM old_vendors")?,
                tags: count("SELECT COUNT(*) FROM old_tags")?,
                left_out: left_out.lines().map(String::from).filter(|l| !l.is_empty()).collect(),
                imported_at,
                ..Default::default()
            }
            .finish(),
        ))
    }

    pub fn has_old_records(&self) -> StoreResult<bool> {
        Ok(self.conn().query_row("SELECT EXISTS(SELECT 1 FROM old_bills)", [], |r| r.get(0))?)
    }

    /// The first finalized bill in this app on or before `last`, when there is one: old
    /// records that reach that day would count those days twice.
    pub fn first_bill_by(&self, last: &str) -> StoreResult<Option<Date>> {
        let d: Option<String> = self.conn().query_row("SELECT MIN(date) FROM sales_invoices WHERE status = 'final' AND date <= ?1", [last], |r| r.get(0))?;
        d.map(|d| parse_date(&d)).transpose()
    }

    /// The first day with a bill or an entry, old records included: where sales over the
    /// years start.
    pub fn first_sale_date(&self) -> StoreResult<Option<Date>> {
        let d: Option<String> = self.conn().query_row("SELECT MIN(d) FROM (SELECT MIN(date) AS d FROM journals UNION ALL SELECT MIN(date) FROM old_bills)", [], |r| r.get(0))?;
        d.map(|d| parse_date(&d)).transpose()
    }

    /// The first day anything was recorded: an entry in the books, a vendor's bill date (which
    /// can be before the bill was entered), or the old program's bills and vendor bills. All
    /// time on Reports starts here (PRD §19.5 lifetime insights).
    pub fn first_record_date(&self) -> StoreResult<Option<Date>> {
        let d: Option<String> = self.conn().query_row(
            "SELECT MIN(d) FROM (SELECT MIN(date) AS d FROM journals UNION ALL SELECT MIN(bill_date) FROM purchase_bills WHERE status = 'posted'
                UNION ALL SELECT MIN(date) FROM old_bills UNION ALL SELECT MIN(bill_date) FROM old_purchases)",
            [],
            |r| r.get(0),
        )?;
        d.map(|d| parse_date(&d)).transpose()
    }

    /// Bills in `[from, to]`, this app's (finalized) and the old program's.
    pub fn sales_between(&self, from: Date, to: Date) -> StoreResult<PeriodSales> {
        let (f, t) = (fmt_date(from), fmt_date(to));
        let (bills, total): (i64, i64) = self.conn().query_row("SELECT COUNT(*), COALESCE(SUM(total), 0) FROM sales_invoices WHERE status = 'final' AND tailoring_order_id IS NULL AND date BETWEEN ?1 AND ?2", [&f, &t], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let (old_bills, old_total): (i64, i64) = self.conn().query_row("SELECT COUNT(*), COALESCE(SUM(total), 0) FROM old_bills WHERE date BETWEEN ?1 AND ?2", [&f, &t], |r| Ok((r.get(0)?, r.get(1)?)))?;
        // Returns and exchanges are taken off on the day they came back, as sales by day does,
        // and a bill returned in full is no longer counted.
        let (returned, full): (i64, i64) = self.conn().query_row(
            &format!(
                "SELECT COALESCE(SUM(r.total), 0), COALESCE(SUM(CASE WHEN {} THEN 1 ELSE 0 END), 0) FROM sales_returns r JOIN sales_invoices i ON i.id = r.invoice_id
                 WHERE i.tailoring_order_id IS NULL AND r.date BETWEEN ?1 AND ?2",
                crate::sales::full_return_event("r", "i")
            ),
            [&f, &t],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(PeriodSales { bills: bills - full, total: Paise(total - returned), old_bills, old_total: Paise(old_total) })
    }

    /// Old bills, newest first, at most `limit`: all of them, or those on a day ("12-04-2025"),
    /// with a bill number ("102" finds 000102), of a year ("2025-26"), or whose customer,
    /// item names, or tag codes hold the words typed.
    pub fn old_bills(&self, search: &str, limit: usize) -> StoreResult<OldBillList> {
        let q = tidy(search);
        let (filter, arg) = if q.is_empty() {
            ("1".to_string(), String::new())
        } else if q.chars().all(|c| c.is_ascii_digit()) {
            ("(ltrim(number, '0') = ltrim(?1, '0') OR number = ?1)".to_string(), q.clone())
        } else if q.len() == 7 && q.as_bytes()[4] == b'-' && q.chars().filter(|c| c.is_ascii_digit()).count() == 6 {
            ("fy = ?1".to_string(), q.clone())
        } else if let Some(d) = q.contains(['-', '/', ' ']).then(|| parse_date(&q).ok()).flatten() {
            ("date = ?1".to_string(), fmt_date(d))
        } else {
            (
                "(customer LIKE '%' || ?1 || '%' OR number = ?1 OR EXISTS (SELECT 1 FROM old_bill_lines l WHERE l.bill_id = b.id AND (l.item LIKE '%' || ?1 || '%' OR l.tag = ?1)))".to_string(),
                q.clone(),
            )
        };
        let args: Vec<&dyn rusqlite::ToSql> = if arg.is_empty() { vec![] } else { vec![&arg] };
        let (matching, total): (i64, i64) = self.conn().query_row(&format!("SELECT COUNT(*), COALESCE(SUM(total), 0) FROM old_bills b WHERE {filter}"), args.as_slice(), |r| Ok((r.get(0)?, r.get(1)?)))?;
        let mut st = self.conn().prepare(&format!("SELECT id, fy, number, date, time, customer, pieces, discount, total FROM old_bills b WHERE {filter} ORDER BY date DESC, time DESC, id DESC LIMIT {limit}"))?;
        let rows = st
            .query_map(args.as_slice(), |r| {
                Ok(OldBillRow { id: r.get(0)?, fy: r.get(1)?, number: r.get(2)?, date: r.get(3)?, time: r.get(4)?, customer: r.get(5)?, pieces: Qty(r.get(6)?), discount: Paise(r.get(7)?), total: Paise(r.get(8)?) })
            })?
            .collect::<Result<_, _>>()?;
        Ok(OldBillList { rows, matching, total: Paise(total) })
    }

    /// One old bill with its lines.
    pub fn old_bill(&self, id: i64) -> StoreResult<OldBill> {
        let mut b = self.conn().query_row(&format!("SELECT {BILL_COLUMNS} FROM old_bills WHERE id = ?1"), [id], map_bill).optional()?.ok_or_else(|| crate::StoreError::NotFound("Old bill".into()))?;
        let mut st = self.conn().prepare("SELECT item, tag, qty, rate, discount, amount, tax_bps FROM old_bill_lines WHERE bill_id = ?1 ORDER BY line_no")?;
        b.lines = st
            .query_map([id], |r| Ok(OldBillLine { item: r.get(0)?, tag: r.get(1)?, qty: Qty(r.get(2)?), rate: Paise(r.get(3)?), discount: Paise(r.get(4)?), amount: Paise(r.get(5)?), tax_bps: r.get(6)? }))?
            .collect::<Result<_, _>>()?;
        Ok(b)
    }

    /// Old vendor bills by the vendor's bill date in `[from, to]`, per vendor, biggest first:
    /// bills less goods sent back.
    pub fn old_purchases_by_vendor(&self, from: Date, to: Date) -> StoreResult<Vec<OldVendorPurchases>> {
        let mut st = self.conn().prepare(
            "SELECT v.name, v.gstin, SUM(p.kind = 'bill'),
                    SUM(CASE p.kind WHEN 'bill' THEN p.taxable ELSE -p.taxable END),
                    SUM(CASE p.kind WHEN 'bill' THEN p.tax ELSE -p.tax END),
                    SUM(CASE p.kind WHEN 'bill' THEN p.total ELSE -p.total END),
                    SUM(CASE p.kind WHEN 'return' THEN p.total ELSE 0 END)
             FROM old_purchases p JOIN old_vendors v ON v.id = p.vendor_id
             WHERE p.bill_date BETWEEN ?1 AND ?2
             GROUP BY v.id ORDER BY 6 DESC, v.name",
        )?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| {
            Ok(OldVendorPurchases { name: r.get(0)?, gstin: r.get(1)?, bills: r.get(2)?, taxable: Paise(r.get(3)?), tax: Paise(r.get(4)?), total: Paise(r.get(5)?), returned: Paise(r.get(6)?) })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The old vendors as a spreadsheet in the vendor import's layout (PRD §20.1), the one
    /// most recently billed first, for the owner to look over and import. A vendor without a
    /// GSTIN gets the shop's own state, said in the note so it is checked. Mobiles that are
    /// not 10 digits go in the note. Old dues are left empty: the old program's balances are
    /// not reliable.
    pub fn old_vendors_csv(&self) -> StoreResult<String> {
        let shop_state = self.company().ok().map(|c| c.state_code).unwrap_or_default();
        let state_name = crate::setup::state_name(&shop_state).to_string();
        let mut out = String::from("name,mobile,gstin,state,payment days,old dues,note\n");
        let mut st = self.conn().prepare(
            "SELECT v.name, v.phone, v.gstin, COUNT(p.id), MAX(p.bill_date), MIN(p.fy), MAX(p.fy)
             FROM old_vendors v JOIN old_purchases p ON p.vendor_id = v.id AND p.kind = 'bill'
             GROUP BY v.id ORDER BY MAX(p.bill_date) DESC, v.name",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?, r.get::<_, String>(6)?)))?;
        for row in rows {
            let (name, phone, gstin, bills, last, first_fy, last_fy) = row?;
            let mobile = crate::parties::normalize_phone(&phone);
            let mobile = if mobile.len() == 10 { mobile } else { String::new() };
            let years = if first_fy == last_fy { first_fy } else { format!("{first_fy} to {last_fy}") };
            let last_day = parse_date(&last).map(display_date).unwrap_or(last);
            let mut note = format!("Old program: {bills} {} ({years}), last on {last_day}", if bills == 1 { "bill" } else { "bills" });
            if mobile.is_empty() && !phone.is_empty() {
                note.push_str(&format!("; phone {phone}"));
            }
            let state = if gstin.is_empty() && !state_name.is_empty() {
                note.push_str("; state taken as the shop's, check it");
                state_name.clone()
            } else {
                String::new()
            };
            out.push_str(&[name, mobile, gstin, state, String::new(), String::new(), note].iter().map(|c| csv_cell(c)).collect::<Vec<_>>().join(","));
            out.push('\n');
        }
        Ok(out)
    }

    /// An old tag in the records, when they have it.
    pub fn old_tag(&self, code: &str) -> StoreResult<Option<OldTag>> {
        Ok(self
            .conn()
            .query_row("SELECT code, item, size, price, mrp FROM old_tags WHERE code = ?1", [code.trim()], |r| Ok(OldTag { code: r.get(0)?, item: r.get(1)?, size: r.get(2)?, price: Paise(r.get(3)?), mrp: Paise(r.get(4)?) }))
            .optional()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::CompanySetup;

    fn rs(r: i64) -> Paise {
        Paise(r * 100)
    }

    /// A made-up GSTIN with a good checksum.
    fn kaveri_gstin() -> String {
        let base = "29AACCK1234F1Z";
        "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ".chars().map(|c| format!("{base}{c}")).find(|g| retail_domain::gst::validate_gstin(g).is_ok()).unwrap()
    }

    /// Two made-up year files in the old program's layout (not the shop's data).
    pub(crate) fn sample_years() -> Vec<YearTables> {
        let g = kaveri_gstin();
        let mut a = YearTables { fy: "2019-20".into(), ..Default::default() };
        a.tables.insert("ITEMMASTER".into(), "ITEMNO,ITEMNAME,SALEAMT\n1,\"FORMAL SHIRT  40\",899\n2,COTTON TROUSER 32,1199\n".into());
        a.tables.insert(
            "ACCTRANS".into(),
            "ACCNO,ACCNAME,CSTNO,PHONE,ADDRESS1,ADDRESS2\n5,CASH,,0824 999999,SHOP,\n300,\"KAVERI TEXTILES \",,0824 2440011,\"MARKET ROAD\nMANGALURU\",\n301,Ravi Agencies,,,,\n".into(),
        );
        a.tables.insert("SALESITEM".into(), "TRANSNO,SLNO,VAT\n\"Sale[CSH]1\",1,5\n\"Sale[CSH]1\",2,5\n\"Sale[CSH]2\",1,5\n".into());
        a.tables.insert(
            "CASHBILL".into(),
            "TRANSNO,VCHNO,VCHDATE,VCHTIME,PARTY,AMOUNT,VCHBILLNO,DISCOUNT,ROUNDOFF,NETAMOUNT\n\
             \"Sale[CSH]1\",1,\"2019-04-02 00:00:00\",\"10:20 AM\",,1990,\"000001\",108,0,1990\n\
             \"Sale[CSH]2\",2,\"2019-04-02 00:00:00\",\"04:49 PM\",\"Suresh\",899.5,\"000002\",0,0.5,900\n"
                .into(),
        );
        a.tables.insert(
            "CASHBILLITEM".into(),
            "TRANSNO,VCHNO,SLNO,ITEMNO,QUANTITY,RATE,DISCAMT,AMOUNT,SERIALNO\n\
             \"Sale[CSH]1\",1,2,2,1,1199,58,1141,\"A0002S32 1199\"\n\
             \"Sale[CSH]1\",1,1,1,1,899,50,849,A0001S40899\n\
             \"Sale[CSH]2\",2,1,1,1,899.5,0,899.5,A0001S40899\n"
                .into(),
        );
        a.tables.insert("RETURNBILL".into(), "TRANSNO,VCHNO,NETAMOUNT\n\"SlRt[SRT]1\",1,899\n".into());
        a.tables.insert("ESTIMATEBILL".into(), "TRANSNO,VCHNO\n\"Sale[ESL]1\",1\n".into());
        a.tables.insert(
            "PURCHASEMASTER".into(),
            "TRANSNO,VCHNO,VCHDATE,ACCNO,BILLDATE,VCHBILLNO,AMOUNT,NETAMOUNT,PARTYNAME,PARTYCSTNO\n\
             \"Purc[PUR]1\",1,\"2019-04-03 00:00:00\",300,\"2019-04-01 00:00:00\",\"KT-11\",5000,5250,\"KAVERI TEXTILES \",\n\
             \"Purc[PUR]2\",2,\"2019-05-03 00:00:00\",5,\"2209-05-02 00:00:00\",\"RA-7\",800,840,\"RAVI AGENCIES\",\n"
                .into(),
        );
        a.tables.insert("PURCHASEITEM".into(), "TRANSNO,SLNO,GROSSAMT,DISCOUNT,VAT,AMOUNT\n\"Purc[PUR]1\",1,5000,0,5,5250\n\"Purc[PUR]2\",1,800,0,5,840\n".into());
        a.tables.insert("BARCODEMASTER".into(), "TRANSNO,ITEMNO,SIZE,MRP,SALEPRICE,SERIALNO\n1,1,40,899,899,A0001S40899\n".into());

        let mut b = YearTables { fy: "2020-21".into(), ..Default::default() };
        b.tables.insert("ITEMMASTER".into(), "ITEMNO,ITEMNAME\n1,FORMAL SHIRT 40\n".into());
        b.tables.insert("ACCTRANS".into(), format!("ACCNO,ACCNAME,CSTNO,PHONE\n7,Kaveri Textiles,{g},9845012345\n8,KAVERI TEX (NEW),{g},\n"));
        b.tables.insert("CASHBILL".into(), "TRANSNO,VCHNO,VCHDATE,VCHTIME,PARTY,AMOUNT,VCHBILLNO,DISCOUNT,ROUNDOFF,NETAMOUNT\n\"Sale[CSH]1\",1,\"04/01/20 00:00:00\",\"12:05 PM\",,949,\"000001\",0,1,950\n".into());
        b.tables.insert("CASHBILLITEM".into(), "TRANSNO,VCHNO,SLNO,ITEMNO,QUANTITY,RATE,DISCAMT,AMOUNT,SERIALNO\n\"Sale[CSH]1\",1,1,1,1,949,0,949,A0001S40949\n".into());
        b.tables.insert(
            "PURCHASEMASTER".into(),
            format!("TRANSNO,VCHNO,VCHDATE,ACCNO,BILLDATE,VCHBILLNO,AMOUNT,NETAMOUNT,PARTYNAME,PARTYCSTNO\n\
             \"Purc[PUR]1\",1,\"2020-05-03 00:00:00\",7,\"2020-05-02 00:00:00\",\"KT-90\",2000,2100,Kaveri Textiles,\n\
             \"Purc[PUR]2\",2,\"2020-06-03 00:00:00\",8,,\"N-1\",1000,1050,\"KAVERI TEX (NEW)\",{g}\n"
            ),
        );
        b.tables.insert("PURCHASERETURNMASTER".into(), "TRANSNO,VCHNO,VCHDATE,ACCNO,BILLDATE,VCHBILLNO,AMOUNT,NETAMOUNT\n\"PuRt[PRT]1\",1,\"2020-05-10 00:00:00\",7,\"2020-05-10 00:00:00\",\"R-1\",200,210\n".into());
        b.tables.insert("PURCHASERETURNITEM".into(), "TRANSNO,SLNO,GROSSAMT,DISCOUNT,VAT,AMOUNT\n\"PuRt[PRT]1\",1,200,0,5,210\n".into());
        b.tables.insert("ESTIMATEBILL".into(), "TRANSNO,VCHNO\n\"Sale[ESL]1\",1\n\"Sale[ESL]2\",2\n".into());
        b.tables.insert("BARCODEMASTER".into(), "TRANSNO,ITEMNO,SIZE,MRP,SALEPRICE,SERIALNO\n1,1,40,999,949,A0001S40949\n2,1,40,999,949,A0001S40899\n".into());
        vec![b, a]
    }

    fn shop() -> (Store, User) {
        let mut s = Store::open_in_memory().unwrap();
        let owner = s
            .create_company(&CompanySetup { name: "Test Shop".into(), state_code: "29".into(), owner_name: "Owner".into(), owner_pin: "2580".into(), invoice_prefix: "INV".into(), ..Default::default() })
            .unwrap();
        (s, owner)
    }

    #[test]
    fn reads_days_times_and_amounts_the_way_the_old_program_wrote_them() {
        assert_eq!(day("2025-04-10 00:00:00"), "2025-04-10");
        assert_eq!(day("04/10/25 00:00:00"), "2025-04-10");
        assert_eq!(day(""), "");
        assert_eq!(clock("10:48 AM"), "10:48");
        assert_eq!(clock("12:05 AM"), "00:05");
        assert_eq!(clock("12:20 PM"), "12:20");
        assert_eq!(clock("04:49 PM"), "16:49");
        assert_eq!(clock(""), "");
        assert_eq!(amount("548.8200000000001"), Paise(54_882));
        assert_eq!(amount("-0.15"), Paise(-15));
        assert_eq!(rate_bps("5.5"), 550);
        assert_eq!(name_key("Kaveri Textiles "), name_key("KAVERI  TEXTILES"));
    }

    #[test]
    fn the_company_file_lists_each_year_file() {
        let comptrans = "COMPCODE,STARTDATE,ENDDATE,DBNAME,TRANSCODE\n\"0001\",\"04/01/15 00:00:00\",\"03/31/16 00:00:00\",\"Minv0001.001\",\"001\"\n\"0001\",\"04/01/14 00:00:00\",\"03/31/15 00:00:00\",\"Minv0001.000\",\"000\"\n";
        assert_eq!(year_files(comptrans), vec![("2014-15".to_string(), "Minv0001.000".to_string()), ("2015-16".to_string(), "Minv0001.001".to_string())]);
        assert_eq!(shop_name("COMPCODE,COMPNAME\n\"0001\",\"MADE UP  STORES\"\n"), "MADE UP STORES");
    }

    #[test]
    fn converts_bills_vendor_bills_vendors_and_tags() {
        let rec = convert("Made Up Stores", "Royal", &sample_years()).unwrap();
        assert_eq!(rec.bills.len(), 3);
        let first = &rec.bills[0];
        assert_eq!((first.fy.as_str(), first.number.as_str(), first.date.as_str(), first.time.as_str()), ("2019-20", "000001", "2019-04-02", "10:20"));
        assert_eq!((first.gross, first.discount, first.total), (rs(2098), rs(108), rs(1990)));
        // Lines in their order, with the item name as typed, the tag, and the rate's tax.
        assert_eq!(first.lines.iter().map(|l| l.item.as_str()).collect::<Vec<_>>(), ["FORMAL SHIRT 40", "COTTON TROUSER 32"]);
        assert_eq!(first.lines[1].tag, "A0002S32 1199");
        assert_eq!(first.lines[0].tax_bps, 500);
        // 5% inside 849 and inside 1,141: 40.43 + 54.33.
        assert_eq!(first.tax, Paise(4_043 + 5_433));
        assert_eq!(first.pieces, Qty::units(2));
        assert_eq!(rec.bills[1].customer, "Suresh");
        assert_eq!((rec.bills[1].round_off, rec.bills[1].total), (Paise(50), rs(900)));
        // The second year's file writes days month first.
        assert_eq!((rec.bills[2].date.as_str(), rec.bills[2].time.as_str(), rec.bills[2].tax), ("2020-04-01", "12:05", Paise::ZERO));

        // Kaveri's three spellings are one vendor: the same name, then the same GSTIN. The
        // bill typed to Ravi Agencies on the CASH account is Ravi's, without the CASH
        // account's phone.
        assert_eq!(rec.vendors.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["KAVERI TEX (NEW)", "RAVI AGENCIES"]);
        assert_eq!((rec.vendors[1].phone.as_str(), rec.vendors[1].address.as_str()), ("", ""));
        let v = &rec.vendors[0];
        assert_eq!((v.name.as_str(), v.gstin.clone(), v.phone.as_str()), ("KAVERI TEX (NEW)", kaveri_gstin(), "9845012345"));
        assert_eq!(rec.purchases.len(), 5);
        let p = &rec.purchases[0];
        assert_eq!((p.bill_no.as_str(), p.bill_date.as_str(), p.taxable, p.tax, p.total), ("KT-11", "2019-04-01", rs(5000), rs(250), rs(5250)));
        // No bill date typed, or a mistyped year: the day it was entered.
        assert!(rec.purchases.iter().any(|p| p.bill_no == "N-1" && p.bill_date == "2020-06-03"));
        assert!(rec.purchases.iter().any(|p| p.bill_no == "RA-7" && p.bill_date == "2019-05-03"));
        assert_eq!(plausible_bill_date("2019-04-01", "2019-04-03"), "2019-04-01");
        assert!(rec.purchases.iter().any(|p| p.kind == OldPurchaseKind::Return && p.total == rs(210)));

        // A later year's tag replaces the same code.
        assert_eq!(rec.tags.len(), 2);
        let t = rec.tags.iter().find(|t| t.code == "A0001S40899").unwrap();
        assert_eq!((t.price, t.mrp, t.item.as_str()), (rs(949), rs(999), "FORMAL SHIRT 40"));
        assert_eq!(rec.left_out, ["1 customer return, 2019-20 (not sales, and not taken off the sales)", "2 estimates (quotations, not sales)"]);

        let s = rec.summary();
        assert_eq!(s.years.iter().map(|y| (y.fy.as_str(), y.bills, y.sales)).collect::<Vec<_>>(), [("2019-20", 2, rs(2890)), ("2020-21", 1, rs(950))]);
        assert_eq!((s.first.as_str(), s.last.as_str()), ("2019-04-02", "2020-04-01"));
        assert_eq!(s.years[1].purchases, rs(2100 + 1050 - 210));
    }

    #[test]
    fn a_year_file_without_bills_is_refused() {
        let mut y = sample_years();
        y[0].tables.remove("CASHBILL");
        assert!(convert("Shop", "Royal", &y).is_err());
    }

    #[test]
    fn a_records_file_reads_back_as_written_and_nothing_else_is_taken() {
        let dir = std::env::temp_dir().join(format!("old-records-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("shop.oldrecords");
        let rec = convert("Made Up Stores", "Royal", &sample_years()).unwrap();
        write_file(&path, &rec).unwrap();
        assert_eq!(read_file(&path).unwrap(), rec);
        // Written again over the first.
        write_file(&path, &rec).unwrap();
        assert_eq!(read_file(&path).unwrap().bills.len(), 3);
        // A shop database or any other file is not a records file.
        let other = dir.join("shop.sqlite3");
        drop(Store::open(&other).unwrap());
        assert!(read_file(&other).unwrap_err().to_string().contains("not an old records file"));
        std::fs::write(dir.join("notes.txt"), "hello").unwrap();
        assert!(read_file(&dir.join("notes.txt")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bringing_records_in_leaves_the_books_and_stock_alone_and_replaces_earlier_ones() {
        let (mut s, owner) = shop();
        let rec = convert("Made Up Stores", "Royal", &sample_years()).unwrap();
        let before = s.stock_reconciles().unwrap();
        assert!(s.old_summary().unwrap().is_none());
        let sum = s.import_old_records(&owner, &rec).unwrap();
        assert_eq!(sum.bills, 3);
        assert!(s.books_balance().unwrap());
        assert_eq!(s.stock_reconciles().unwrap(), before);
        let journals: i64 = s.conn().query_row("SELECT COUNT(*) FROM journals", [], |r| r.get(0)).unwrap();
        assert_eq!(journals, 0);
        // Brought in again: replaced, not added.
        s.import_old_records(&owner, &rec).unwrap();
        let saved = s.old_summary().unwrap().unwrap();
        assert_eq!((saved.bills, saved.sales, saved.vendor_bills, saved.vendors, saved.tags), (3, rs(3840), 4, 2, 2));
        assert_eq!(saved.years, sum.years);
        assert_eq!(saved.left_out, rec.left_out);
        assert!(!saved.imported_at.is_empty());
        assert!(s.has_old_records().unwrap());
        assert_eq!(s.first_sale_date().unwrap(), Some(time::macros::date!(2019 - 04 - 02)));
        // All time starts at the old vendor bill dated a day before the first old bill.
        assert_eq!(s.first_record_date().unwrap(), Some(time::macros::date!(2019 - 04 - 01)));

        // Only the owner brings records in.
        let cashier = s.add_cashier(&owner, "Asha", "1357").unwrap();
        let cashier = s.users().unwrap().into_iter().find(|u| u.id == cashier).unwrap();
        assert!(s.import_old_records(&cashier, &rec).is_err());
        assert!(s.import_old_records(&owner, &OldRecords::default()).is_err());
    }

    #[test]
    fn old_bills_are_found_by_number_day_year_and_words() {
        let (mut s, owner) = shop();
        s.import_old_records(&owner, &convert("Shop", "Royal", &sample_years()).unwrap()).unwrap();
        let numbers = |q: &str| s.old_bills(q, 50).unwrap().rows.into_iter().map(|r| format!("{} {}", r.fy, r.number)).collect::<Vec<_>>();
        assert_eq!(numbers(""), ["2020-21 000001", "2019-20 000002", "2019-20 000001"]);
        assert_eq!(numbers("2"), ["2019-20 000002"]);
        assert_eq!(numbers("000001"), ["2020-21 000001", "2019-20 000001"]);
        assert_eq!(numbers("02-04-2019"), ["2019-20 000002", "2019-20 000001"]);
        assert_eq!(numbers("2020-21"), ["2020-21 000001"]);
        assert_eq!(numbers("trouser"), ["2019-20 000001"]);
        assert_eq!(numbers("suresh"), ["2019-20 000002"]);
        assert_eq!(numbers("A0001S40949"), ["2020-21 000001"]);
        assert!(numbers("nothing like this").is_empty());
        let all = s.old_bills("", 1).unwrap();
        assert_eq!((all.rows.len(), all.matching, all.total), (1, 3, rs(3840)));
        let bill = s.old_bill(all.rows[0].id).unwrap();
        assert_eq!(bill.lines.len(), 1);
        assert_eq!(bill.lines[0].tag, "A0001S40949");
    }

    #[test]
    fn sales_over_the_years_count_old_bills_apart_from_this_apps() {
        let (mut s, owner) = shop();
        s.import_old_records(&owner, &convert("Shop", "Royal", &sample_years()).unwrap()).unwrap();
        let p = s.sales_between(time::macros::date!(2019 - 04 - 01), time::macros::date!(2020 - 03 - 31)).unwrap();
        assert_eq!((p.bills, p.old_bills, p.old_total, p.all_total()), (0, 2, rs(2890), rs(2890)));
        // The books' own Sales by day has none of them.
        assert!(s.sales_by_day(time::macros::date!(2019 - 04 - 01), time::macros::date!(2020 - 04 - 30)).unwrap().is_empty());
        assert!(s.sales_by_month(time::macros::date!(2019 - 04 - 01), time::macros::date!(2020 - 04 - 30)).unwrap().is_empty());
        let days = s.sales_by_day_with_old(time::macros::date!(2019 - 04 - 01), time::macros::date!(2020 - 04 - 30)).unwrap();
        assert_eq!(days.iter().map(|d| (d.date.as_str(), d.bills, d.old_bills, d.total)).collect::<Vec<_>>(), [("2020-04-01", 1, 1, rs(950)), ("2019-04-02", 2, 2, rs(2890))]);
        // The old program kept no cost: no profit is made up for its bills.
        assert_eq!(days[1].profit(), Paise::ZERO);
        assert_eq!(days[1].taxable, rs(2890) - Paise(4_043 + 5_433 + 4_283));
        let months = s.sales_by_month_with_old(time::macros::date!(2019 - 04 - 01), time::macros::date!(2020 - 04 - 30)).unwrap();
        assert_eq!(months.iter().map(|m| (m.year, m.month, m.bills, m.old_bills)).collect::<Vec<_>>(), [(2019, 4, 2, 2), (2020, 4, 1, 1)]);
        assert_eq!(months[0].profit(), Paise::ZERO);

        let vendors = s.old_purchases_by_vendor(time::macros::date!(2020 - 04 - 01), time::macros::date!(2021 - 03 - 31)).unwrap();
        assert_eq!(vendors.len(), 1);
        assert_eq!((vendors[0].bills, vendors[0].total, vendors[0].returned, vendors[0].taxable), (2, rs(2100 + 1050 - 210), rs(210), rs(2000 + 1000 - 200)));
    }

    #[test]
    fn old_vendors_go_out_in_the_vendor_import_layout_and_import_cleanly() {
        let (mut s, owner) = shop();
        s.import_old_records(&owner, &convert("Shop", "Royal", &sample_years()).unwrap()).unwrap();
        let csv = s.old_vendors_csv().unwrap();
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines[0], "name,mobile,gstin,state,payment days,old dues,note");
        assert_eq!(lines[1], format!("KAVERI TEX (NEW),9845012345,{},,,,\"Old program: 3 bills (2019-20 to 2020-21), last on 03 Jun 2020\"", kaveri_gstin()));
        // Ravi has no GSTIN: the shop's state, said in the note.
        assert_eq!(lines[2], "RAVI AGENCIES,,,Karnataka,,,\"Old program: 1 bill (2019-20), last on 03 May 2019; state taken as the shop's, check it\"");
        let check = s.check_party_import(crate::import_parties::PartyKind::Vendors, &csv).unwrap();
        assert!(check.errors.is_empty(), "{:?}", check.errors);
        assert_eq!(check.new_rows.len(), 2);
    }
}
