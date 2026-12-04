//! GST return files for the accountant (PRD §19.2 GST/accountant-ready exports).
//!
//! For one month: the GSTR-1 sections the accountant files from (B2B, B2C large and small,
//! credit notes, the HSN summary split into B2B and B2C, documents issued) and a purchase
//! register with input GST by vendor GSTIN, as CSV text with the column names of the GST
//! offline tool's templates. Nothing is filed or sent anywhere.
//!
//! Every amount comes from the same bill, credit-note, and vendor-bill rows as
//! [`Store::gst_summary`], [`Store::hsn_summary`], and [`Store::purchase_gst`], and
//! [`GstReturn::matches_reports`] says whether the files add up to those reports.

use std::collections::BTreeMap;

use retail_domain::gst::{SupplyKind, pct, split_tax};
use retail_domain::{Paise, Qty};
use time::{Date, Month};

use crate::clock::fmt_date;
use crate::reports::DocSeries;
use crate::setup::state_name;
use crate::{Store, StoreResult};

/// Inter-state bills to unregistered buyers above this value go in "B2C large" (GSTR-1
/// table 5; the limit is ₹1 lakh from August 2024). Confirm with the accountant.
pub const B2CL_ABOVE: Paise = Paise::from_rupees(100_000);

/// The GST portal refuses bill and note numbers longer than this.
pub const MAX_NUMBER_LEN: usize = 16;

/// One GST rate on one bill, credit note, or vendor bill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocRate {
    pub gstin: String,
    pub party: String,
    pub number: String,
    /// `YYYY-MM-DD`.
    pub date: String,
    /// The whole document's total, repeated on each of its rate rows as the templates expect.
    /// Negative for debit notes in the purchase register.
    pub value: Paise,
    /// Two-digit state code of the place of supply.
    pub place: String,
    pub rate_bps: i64,
    pub taxable: Paise,
    pub cgst: Paise,
    pub sgst: Paise,
    pub igst: Paise,
    /// "Invoice" or "Debit note" in the purchase register; empty for sales.
    pub kind: &'static str,
}

impl DocRate {
    pub fn tax(&self) -> Paise {
        self.cgst + self.sgst + self.igst
    }
}

/// B2C small sales for one place of supply and rate, less credit notes against them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct B2csRow {
    pub place: String,
    pub rate_bps: i64,
    pub taxable: Paise,
    pub cgst: Paise,
    pub sgst: Paise,
    pub igst: Paise,
}

/// One HSN/SAC code, unit, and rate in the HSN summary, after returns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HsnLine {
    pub hsn: String,
    /// GST unit quantity code, e.g. `PCS-PIECES`; `NA` for services.
    pub uqc: String,
    pub qty: Qty,
    pub rate_bps: i64,
    pub taxable: Paise,
    pub cgst: Paise,
    pub sgst: Paise,
    pub igst: Paise,
}

impl HsnLine {
    pub fn tax(&self) -> Paise {
        self.cgst + self.sgst + self.igst
    }
}

/// Value before GST and the three taxes, added up.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TaxTotals {
    pub taxable: Paise,
    pub cgst: Paise,
    pub sgst: Paise,
    pub igst: Paise,
}

impl TaxTotals {
    pub fn tax(&self) -> Paise {
        self.cgst + self.sgst + self.igst
    }
    fn add(&mut self, sign: i64, taxable: Paise, cgst: Paise, sgst: Paise, igst: Paise) {
        self.taxable += Paise(sign * taxable.0);
        self.cgst += Paise(sign * cgst.0);
        self.sgst += Paise(sign * sgst.0);
        self.igst += Paise(sign * igst.0);
    }
}

/// Everything in one month's GST return files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GstReturn {
    pub from: Date,
    pub to: Date,
    pub shop: String,
    pub gstin: String,
    pub state: String,
    pub gst_registered: bool,
    pub b2b: Vec<DocRate>,
    pub b2cl: Vec<DocRate>,
    pub b2cs: Vec<B2csRow>,
    pub cdnr: Vec<DocRate>,
    pub cdnur: Vec<DocRate>,
    pub hsn_b2b: Vec<HsnLine>,
    pub hsn_b2c: Vec<HsnLine>,
    pub docs: Vec<DocSeries>,
    /// Vendor bills, then debit notes (goods sent back) with negative amounts.
    pub purchases: Vec<DocRate>,
    /// Things the accountant should look at before filing.
    pub warnings: Vec<String>,
    /// True when sales and HSN amounts equal Reports → GST and HSN, and input GST equals
    /// the vendor-bill figure, for the same dates.
    pub matches_reports: bool,
}

/// First and last day of a calendar month.
pub fn month_range(year: i32, month: Month) -> (Date, Date) {
    let from = Date::from_calendar_date(year, month, 1).unwrap_or(Date::MIN);
    let to = Date::from_calendar_date(year, month, time::util::days_in_month(month, year)).unwrap_or(from);
    (from, to)
}

/// Folder name for a month's files, sorting in date order: `GST 2026-10 October`.
pub fn folder_name(from: Date) -> String {
    format!("GST {:04}-{:02} {}", from.year(), from.month() as u8, from.month())
}

/// GST unit quantity code for the shop's unit of an item.
pub fn uqc(unit: &str, is_service: bool) -> &'static str {
    if is_service {
        return "NA";
    }
    match unit.trim().to_ascii_uppercase().as_str() {
        "PCS" | "PC" | "PIECE" | "PIECES" | "" => "PCS-PIECES",
        "MTR" | "M" | "METRE" | "METER" | "METRES" | "METERS" => "MTR-METERS",
        "NOS" | "NO" | "NUMBER" | "NUMBERS" => "NOS-NUMBERS",
        "SET" | "SETS" => "SET-SETS",
        "PRS" | "PAIR" | "PAIRS" => "PRS-PAIRS",
        "BOX" | "BOXES" => "BOX-BOX",
        "DOZ" | "DOZEN" | "DOZENS" => "DOZ-DOZENS",
        _ => "OTH-OTHERS",
    }
}

/// Where a sale is taxed: the buyer's state for an inter-state sale, the shop's otherwise.
fn place_of_supply(shop_state: &str, gstin: &str, customer_state: &str, supply: &str) -> String {
    if supply == "inter" {
        if !customer_state.trim().is_empty() {
            return customer_state.trim().to_string();
        }
        if let Some(code) = gstin.get(..2) {
            return code.to_string();
        }
    }
    shop_state.to_string()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    B2b,
    B2cl,
    B2cs,
}

fn section(gstin: &str, supply: &str, bill_total: Paise) -> Section {
    if !gstin.trim().is_empty() {
        Section::B2b
    } else if supply == "inter" && bill_total > B2CL_ABOVE {
        Section::B2cl
    } else {
        Section::B2cs
    }
}

/// One sales line or credit-note line with what it needs to be filed.
struct SaleLine {
    /// Bill number, or the credit note's number.
    number: String,
    date: String,
    /// Bill total, or the credit note's total.
    value: Paise,
    gstin: String,
    party: String,
    customer_state: String,
    supply: String,
    /// Total of the original bill (decides B2C large).
    bill_total: Paise,
    rate_bps: i64,
    hsn: String,
    is_service: bool,
    unit: String,
    qty: Qty,
    taxable: Paise,
    cgst: Paise,
    sgst: Paise,
    igst: Paise,
}

/// Adds a line into a per-document, per-rate table, keeping date and number order.
fn add_doc(map: &mut BTreeMap<(String, String, i64), DocRate>, l: &SaleLine, place: &str) {
    let e = map.entry((l.date.clone(), l.number.clone(), l.rate_bps)).or_insert_with(|| DocRate {
        gstin: l.gstin.clone(),
        party: l.party.clone(),
        number: l.number.clone(),
        date: l.date.clone(),
        value: l.value,
        place: place.to_string(),
        rate_bps: l.rate_bps,
        taxable: Paise::ZERO,
        cgst: Paise::ZERO,
        sgst: Paise::ZERO,
        igst: Paise::ZERO,
        kind: "",
    });
    e.taxable += l.taxable;
    e.cgst += l.cgst;
    e.sgst += l.sgst;
    e.igst += l.igst;
}

fn add_hsn(map: &mut BTreeMap<(String, &'static str, i64), HsnLine>, l: &SaleLine, sign: i64) {
    let code = uqc(&l.unit, l.is_service);
    let e = map.entry((l.hsn.clone(), code, l.rate_bps)).or_insert_with(|| HsnLine {
        hsn: l.hsn.clone(),
        uqc: code.to_string(),
        qty: Qty::ZERO,
        rate_bps: l.rate_bps,
        taxable: Paise::ZERO,
        cgst: Paise::ZERO,
        sgst: Paise::ZERO,
        igst: Paise::ZERO,
    });
    // The portal takes no quantity for services.
    if !l.is_service {
        e.qty = Qty(e.qty.0 + sign * l.qty.0);
    }
    e.taxable += Paise(sign * l.taxable.0);
    e.cgst += Paise(sign * l.cgst.0);
    e.sgst += Paise(sign * l.sgst.0);
    e.igst += Paise(sign * l.igst.0);
}

fn nonzero_hsn(map: BTreeMap<(String, &'static str, i64), HsnLine>) -> Vec<HsnLine> {
    map.into_values().filter(|h| !(h.qty.is_zero() && h.taxable.is_zero() && h.tax().is_zero())).collect()
}

impl Store {
    /// Builds the GST return files for the dates given (normally one calendar month).
    pub fn gst_return(&self, from: Date, to: Date) -> StoreResult<GstReturn> {
        self.books_open()?;
        let company = self.company()?;
        let shop_state = company.state_code.clone();
        let (f, t) = (fmt_date(from), fmt_date(to));

        let sale_line = |r: &rusqlite::Row<'_>| -> rusqlite::Result<SaleLine> {
            Ok(SaleLine {
                number: r.get(0)?,
                date: r.get(1)?,
                value: Paise(r.get(2)?),
                gstin: r.get(3)?,
                party: r.get(4)?,
                customer_state: r.get(5)?,
                supply: r.get(6)?,
                bill_total: Paise(r.get(7)?),
                rate_bps: r.get(8)?,
                hsn: r.get(9)?,
                is_service: r.get::<_, i64>(10)? != 0,
                unit: r.get(11)?,
                qty: Qty(r.get(12)?),
                taxable: Paise(r.get(13)?),
                cgst: Paise(r.get(14)?),
                sgst: Paise(r.get(15)?),
                igst: Paise(r.get(16)?),
            })
        };
        let sales: Vec<SaleLine> = {
            let mut st = self.conn().prepare(
                "SELECT i.number, i.date, i.total, i.customer_gstin, i.customer_name, i.customer_state, i.supply, i.total,
                        l.rate_bps, l.hsn, l.is_service, COALESCE(p.unit, ''), l.qty, l.taxable, l.cgst, l.sgst, l.igst
                 FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
                 LEFT JOIN variants v ON v.id = l.variant_id LEFT JOIN products p ON p.id = v.product_id
                 WHERE i.status = 'final' AND i.tailoring_book = 0 AND i.date BETWEEN ?1 AND ?2 ORDER BY i.date, i.id, l.line_no",
            )?;
            let rows = st.query_map([&f, &t], sale_line)?;
            rows.collect::<Result<_, _>>()?
        };
        let notes: Vec<SaleLine> = {
            let mut st = self.conn().prepare(
                "SELECT sr.number, sr.date, sr.total, i.customer_gstin, i.customer_name, i.customer_state, i.supply, i.total,
                        l.rate_bps, l.hsn, l.is_service, COALESCE(p.unit, ''), r.qty, r.taxable, r.cgst, r.sgst, r.igst
                 FROM sales_return_lines r JOIN sales_returns sr ON sr.id = r.return_id
                 JOIN sales_lines l ON l.id = r.invoice_line_id JOIN sales_invoices i ON i.id = sr.invoice_id
                 LEFT JOIN variants v ON v.id = l.variant_id LEFT JOIN products p ON p.id = v.product_id
                 WHERE sr.date BETWEEN ?1 AND ?2 ORDER BY sr.date, sr.id, r.id",
            )?;
            let rows = st.query_map([&f, &t], sale_line)?;
            rows.collect::<Result<_, _>>()?
        };

        let mut b2b = BTreeMap::new();
        let mut b2cl = BTreeMap::new();
        let mut cdnr = BTreeMap::new();
        let mut cdnur = BTreeMap::new();
        let mut b2cs: BTreeMap<(String, i64), B2csRow> = BTreeMap::new();
        let mut hsn_b2b = BTreeMap::new();
        let mut hsn_b2c = BTreeMap::new();
        let mut zero_rated = 0usize;
        for (lines, sign) in [(&sales, 1i64), (&notes, -1i64)] {
            for l in lines {
                let place = place_of_supply(&shop_state, &l.gstin, &l.customer_state, &l.supply);
                let sec = section(&l.gstin, &l.supply, l.bill_total);
                if l.rate_bps == 0 && !l.taxable.is_zero() {
                    zero_rated += 1;
                }
                match (sec, sign > 0) {
                    (Section::B2b, true) => add_doc(&mut b2b, l, &place),
                    (Section::B2b, false) => add_doc(&mut cdnr, l, &place),
                    (Section::B2cl, true) => add_doc(&mut b2cl, l, &place),
                    (Section::B2cl, false) => add_doc(&mut cdnur, l, &place),
                    (Section::B2cs, _) => {
                        let e = b2cs.entry((place.clone(), l.rate_bps)).or_insert_with(|| B2csRow {
                            place: place.clone(),
                            rate_bps: l.rate_bps,
                            taxable: Paise::ZERO,
                            cgst: Paise::ZERO,
                            sgst: Paise::ZERO,
                            igst: Paise::ZERO,
                        });
                        e.taxable += Paise(sign * l.taxable.0);
                        e.cgst += Paise(sign * l.cgst.0);
                        e.sgst += Paise(sign * l.sgst.0);
                        e.igst += Paise(sign * l.igst.0);
                    }
                }
                add_hsn(if sec == Section::B2b { &mut hsn_b2b } else { &mut hsn_b2c }, l, sign);
            }
        }
        let b2cs: Vec<B2csRow> = b2cs.into_values().filter(|r| !(r.taxable.is_zero() && (r.cgst + r.sgst + r.igst).is_zero())).collect();
        let hsn_b2b = nonzero_hsn(hsn_b2b);
        let hsn_b2c = nonzero_hsn(hsn_b2c);

        let purchases = self.purchase_register(&f, &t, &shop_state)?;
        let docs = self.documents_issued(from, to)?;

        let mut warnings = Vec::new();
        if !company.gst_registered {
            warnings.push("The shop is not registered for GST in Settings, so these files have nothing to file.".to_string());
        }
        let long: Vec<&str> = docs
            .iter()
            .flat_map(|d| [d.first.as_str(), d.last.as_str()])
            .chain(b2b.values().chain(b2cl.values()).chain(cdnr.values()).chain(cdnur.values()).map(|d| d.number.as_str()))
            .filter(|n| n.chars().count() > MAX_NUMBER_LEN)
            .collect();
        if let Some(first) = long.first() {
            warnings.push(format!(
                "Bill numbers like {first} are longer than {MAX_NUMBER_LEN} characters, which the GST portal refuses. Use a shorter bill prefix in Settings for new bills, and ask your accountant about these."
            ));
        }
        if zero_rated > 0 {
            warnings.push("Some sales are at 0% GST. They are in these files at 0%; ask your accountant whether they are nil rated or exempt (table 8).".to_string());
        }
        if b2cs.iter().any(|r| r.taxable.is_negative()) || hsn_b2b.iter().chain(&hsn_b2c).any(|h| h.taxable.is_negative()) {
            warnings.push("Returns this month are more than sales for some rate or HSN code, so those rows are negative. Ask your accountant how to show them.".to_string());
        }
        let no_gstin = purchases.iter().filter(|p| p.kind == "Invoice" && p.gstin.is_empty() && !p.tax().is_zero()).map(|p| (p.party.as_str(), p.number.as_str())).collect::<std::collections::BTreeSet<_>>().len();
        if no_gstin > 0 {
            warnings.push(format!(
                "{no_gstin} vendor {} GST but no vendor GSTIN. Add the vendor's GSTIN under Vendors & tailors, or the input GST may not be claimed.",
                if no_gstin == 1 { "bill has" } else { "bills have" }
            ));
        }
        if purchases.iter().any(|p| p.kind == "Invoice" && p.number.trim().is_empty()) {
            warnings.push("Some vendor bills have no bill number. Your accountant needs it to match them with GSTR-2B.".to_string());
        }

        let mut out = GstReturn {
            from,
            to,
            shop: if company.legal_name.trim().is_empty() { company.name.clone() } else { company.legal_name.clone() },
            gstin: company.gstin.clone(),
            state: shop_state,
            gst_registered: company.gst_registered,
            b2b: b2b.into_values().collect(),
            b2cl: b2cl.into_values().collect(),
            b2cs,
            cdnr: cdnr.into_values().collect(),
            cdnur: cdnur.into_values().collect(),
            hsn_b2b,
            hsn_b2c,
            docs,
            purchases,
            warnings,
            matches_reports: false,
        };
        out.matches_reports = self.gst_return_matches(&out)?;
        if !out.matches_reports {
            out.warnings.insert(0, "These files do not add up to Reports → GST for the same month. Do not send them; tell whoever looks after the app.".to_string());
        }
        Ok(out)
    }

    /// Vendor bills by bill date and debit notes by date, one row per document and rate.
    fn purchase_register(&self, f: &str, t: &str, shop_state: &str) -> StoreResult<Vec<DocRate>> {
        let mut out: Vec<DocRate> = Vec::new();
        let mut push = |kind: &'static str, sign: i64, (gstin, party, number, date, value, supply, rate_bps, taxable, tax): (String, String, String, String, i64, SupplyKind, i64, i64, i64)| {
            // Same split as the bill itself, line by line, so the totals match to the paisa.
            let split = split_tax(Paise(tax), supply);
            if let Some(last) = out.last_mut().filter(|d| d.kind == kind && d.number == number && d.date == date && d.party == party && d.rate_bps == rate_bps) {
                last.taxable += Paise(sign * taxable);
                last.cgst += Paise(sign * split.cgst.0);
                last.sgst += Paise(sign * split.sgst.0);
                last.igst += Paise(sign * split.igst.0);
                return;
            }
            out.push(DocRate {
                gstin,
                party,
                number,
                date,
                value: Paise(sign * value),
                place: shop_state.to_string(),
                rate_bps,
                taxable: Paise(sign * taxable),
                cgst: Paise(sign * split.cgst.0),
                sgst: Paise(sign * split.sgst.0),
                igst: Paise(sign * split.igst.0),
                kind,
            });
        };
        let mut st = self.conn().prepare(
            "SELECT v.gstin, v.name, b.supplier_bill_no, b.bill_date, b.total, b.supply, l.gst_rate_bps, l.taxable, l.tax
             FROM purchase_lines l JOIN purchase_bills b ON b.id = l.bill_id JOIN vendors v ON v.id = b.vendor_id
             WHERE b.status = 'posted' AND b.bill_date BETWEEN ?1 AND ?2 ORDER BY b.bill_date, b.id, l.gst_rate_bps, l.line_no",
        )?;
        let rows = st.query_map([f, t], |r| {
            let supply = if r.get::<_, String>(5)? == "inter" { SupplyKind::InterState } else { SupplyKind::IntraState };
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, supply, r.get(6)?, r.get(7)?, r.get(8)?))
        })?;
        for row in rows {
            push("Invoice", 1, row?);
        }
        let mut st = self.conn().prepare(
            "SELECT v.gstin, v.name, pr.number, pr.date, pr.total, pr.igst, l.gst_rate_bps, l.taxable, l.tax
             FROM purchase_return_lines l JOIN purchase_returns pr ON pr.id = l.return_id JOIN vendors v ON v.id = pr.vendor_id
             WHERE pr.date BETWEEN ?1 AND ?2 ORDER BY pr.date, pr.id, l.gst_rate_bps, l.id",
        )?;
        let rows = st.query_map([f, t], |r| {
            let supply = if r.get::<_, i64>(5)? != 0 { SupplyKind::InterState } else { SupplyKind::IntraState };
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, supply, r.get(6)?, r.get(7)?, r.get(8)?))
        })?;
        for row in rows {
            push("Debit note", -1, row?);
        }
        Ok(out)
    }

    /// Whether the files add up to the GST, HSN, and input GST reports for the same dates.
    fn gst_return_matches(&self, g: &GstReturn) -> StoreResult<bool> {
        let mut report = TaxTotals::default();
        for r in self.gst_summary(g.from, g.to)? {
            report.add(1, r.taxable, r.cgst, r.sgst, r.igst);
        }
        let mut hsn_report = TaxTotals::default();
        for r in self.hsn_summary(g.from, g.to)? {
            hsn_report.add(1, r.taxable, r.cgst, r.sgst, r.igst);
        }
        let (in_taxable, in_tax) = self.purchase_gst(g.from, g.to)?;
        let input = g.input_totals();
        Ok(g.sales_totals() == report && g.hsn_totals() == hsn_report && input.taxable == in_taxable && input.tax() == in_tax)
    }
}

/// Rupees with two decimals and no grouping, as the templates want.
fn amt(p: Paise) -> String {
    p.to_plain()
}

/// `2026-10-05` -> `05-Oct-2026`.
fn gst_date(iso: &str) -> String {
    const MON: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut p = iso.split('-');
    match (p.next(), p.next().and_then(|m| m.parse::<usize>().ok()), p.next()) {
        (Some(y), Some(m), Some(d)) if (1..=12).contains(&m) => format!("{d}-{}-{y}", MON[m - 1]),
        _ => iso.to_string(),
    }
}

/// `29` -> `29-Karnataka`.
fn place_text(code: &str) -> String {
    let name = state_name(code);
    if name.is_empty() { code.to_string() } else { format!("{code}-{name}") }
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

fn csv(headers: &[&str], rows: impl IntoIterator<Item = Vec<String>>) -> String {
    let mut out = headers.iter().map(|h| csv_field(h)).collect::<Vec<_>>().join(",");
    out.push_str("\r\n");
    for r in rows {
        out.push_str(&r.iter().map(|f| csv_field(f)).collect::<Vec<_>>().join(","));
        out.push_str("\r\n");
    }
    out
}

const HSN_HEADERS: [&str; 11] = [
    "HSN",
    "Description",
    "UQC",
    "Total Quantity",
    "Total Value",
    "Rate",
    "Taxable Value",
    "Integrated Tax Amount",
    "Central Tax Amount",
    "State/UT Tax Amount",
    "Cess Amount",
];

fn hsn_rows(lines: &[HsnLine]) -> Vec<Vec<String>> {
    lines
        .iter()
        .map(|h| {
            vec![
                h.hsn.clone(),
                String::new(),
                h.uqc.clone(),
                h.qty.to_string(),
                amt(h.taxable + h.tax()),
                pct(h.rate_bps),
                amt(h.taxable),
                amt(h.igst),
                amt(h.cgst),
                amt(h.sgst),
                String::new(),
            ]
        })
        .collect()
}

impl GstReturn {
    /// Month and year, e.g. "October 2026".
    pub fn month_label(&self) -> String {
        format!("{} {}", self.from.month(), self.from.year())
    }

    /// Sales less credit notes over every section; equals Reports → GST for the dates.
    pub fn sales_totals(&self) -> TaxTotals {
        let mut t = TaxTotals::default();
        for d in self.b2b.iter().chain(&self.b2cl) {
            t.add(1, d.taxable, d.cgst, d.sgst, d.igst);
        }
        for d in self.cdnr.iter().chain(&self.cdnur) {
            t.add(-1, d.taxable, d.cgst, d.sgst, d.igst);
        }
        for r in &self.b2cs {
            t.add(1, r.taxable, r.cgst, r.sgst, r.igst);
        }
        t
    }

    /// Both HSN tabs added up; equals Reports → HSN for the dates.
    pub fn hsn_totals(&self) -> TaxTotals {
        let mut t = TaxTotals::default();
        for h in self.hsn_b2b.iter().chain(&self.hsn_b2c) {
            t.add(1, h.taxable, h.cgst, h.sgst, h.igst);
        }
        t
    }

    /// Vendor bills less debit notes.
    pub fn input_totals(&self) -> TaxTotals {
        let mut t = TaxTotals::default();
        for p in &self.purchases {
            t.add(1, p.taxable, p.cgst, p.sgst, p.igst);
        }
        t
    }

    /// Distinct documents in a per-rate table.
    pub fn count(rows: &[DocRate]) -> usize {
        rows.iter().map(|d| (d.kind, d.date.as_str(), d.number.as_str(), d.party.as_str())).collect::<std::collections::BTreeSet<_>>().len()
    }

    /// The files to save: (file name, contents). Every section is written, even when empty,
    /// so the accountant always gets the same set.
    pub fn files(&self, made_on: Date) -> Vec<(String, String)> {
        let b2b = csv(
            &[
                "GSTIN/UIN of Recipient",
                "Receiver Name",
                "Invoice Number",
                "Invoice date",
                "Invoice Value",
                "Place Of Supply",
                "Reverse Charge",
                "Applicable % of Tax Rate",
                "Invoice Type",
                "E-Commerce GSTIN",
                "Rate",
                "Taxable Value",
                "Cess Amount",
            ],
            self.b2b.iter().map(|d| {
                vec![
                    d.gstin.clone(),
                    d.party.clone(),
                    d.number.clone(),
                    gst_date(&d.date),
                    amt(d.value),
                    place_text(&d.place),
                    "N".into(),
                    String::new(),
                    "Regular B2B".into(),
                    String::new(),
                    pct(d.rate_bps),
                    amt(d.taxable),
                    String::new(),
                ]
            }),
        );
        let b2cl = csv(
            &["Invoice Number", "Invoice date", "Invoice Value", "Place Of Supply", "Applicable % of Tax Rate", "Rate", "Taxable Value", "Cess Amount", "E-Commerce GSTIN"],
            self.b2cl.iter().map(|d| vec![d.number.clone(), gst_date(&d.date), amt(d.value), place_text(&d.place), String::new(), pct(d.rate_bps), amt(d.taxable), String::new(), String::new()]),
        );
        let b2cs = csv(
            &["Type", "Place Of Supply", "Applicable % of Tax Rate", "Rate", "Taxable Value", "Cess Amount", "E-Commerce GSTIN"],
            self.b2cs.iter().map(|r| vec!["OE".into(), place_text(&r.place), String::new(), pct(r.rate_bps), amt(r.taxable), String::new(), String::new()]),
        );
        let cdnr = csv(
            &[
                "GSTIN/UIN of Recipient",
                "Receiver Name",
                "Note Number",
                "Note Date",
                "Note Type",
                "Place Of Supply",
                "Reverse Charge",
                "Note Supply Type",
                "Note Value",
                "Applicable % of Tax Rate",
                "Rate",
                "Taxable Value",
                "Cess Amount",
            ],
            self.cdnr.iter().map(|d| {
                vec![
                    d.gstin.clone(),
                    d.party.clone(),
                    d.number.clone(),
                    gst_date(&d.date),
                    "C".into(),
                    place_text(&d.place),
                    "N".into(),
                    "Regular B2B".into(),
                    amt(d.value),
                    String::new(),
                    pct(d.rate_bps),
                    amt(d.taxable),
                    String::new(),
                ]
            }),
        );
        let cdnur = csv(
            &["UR Type", "Note Number", "Note Date", "Note Type", "Place Of Supply", "Note Value", "Applicable % of Tax Rate", "Rate", "Taxable Value", "Cess Amount"],
            self.cdnur.iter().map(|d| vec!["B2CL".into(), d.number.clone(), gst_date(&d.date), "C".into(), place_text(&d.place), amt(d.value), String::new(), pct(d.rate_bps), amt(d.taxable), String::new()]),
        );
        let docs = csv(
            &["Nature of Document", "Sr. No. From", "Sr. No. To", "Total Number", "Cancelled"],
            self.docs.iter().map(|d| {
                let nature = if d.kind == "Bills" { "Invoices for outward supply" } else { "Credit Note" };
                vec![nature.into(), d.first.clone(), d.last.clone(), d.issued.to_string(), d.cancelled.to_string()]
            }),
        );
        let purchases = csv(
            &[
                "GSTIN of Supplier",
                "Supplier Name",
                "Document Type",
                "Invoice Number",
                "Invoice date",
                "Invoice Value",
                "Place Of Supply",
                "Reverse Charge",
                "Rate",
                "Taxable Value",
                "Integrated Tax Paid",
                "Central Tax Paid",
                "State/UT Tax Paid",
                "Cess Paid",
            ],
            self.purchases.iter().map(|p| {
                vec![
                    p.gstin.clone(),
                    p.party.clone(),
                    p.kind.into(),
                    p.number.clone(),
                    gst_date(&p.date),
                    amt(p.value),
                    place_text(&p.place),
                    "N".into(),
                    pct(p.rate_bps),
                    amt(p.taxable),
                    amt(p.igst),
                    amt(p.cgst),
                    amt(p.sgst),
                    String::new(),
                ]
            }),
        );
        vec![
            ("Read me.txt".into(), self.read_me(made_on)),
            ("b2b.csv".into(), b2b),
            ("b2cl.csv".into(), b2cl),
            ("b2cs.csv".into(), b2cs),
            ("cdnr.csv".into(), cdnr),
            ("cdnur.csv".into(), cdnur),
            ("hsn(b2b).csv".into(), csv(&HSN_HEADERS, hsn_rows(&self.hsn_b2b))),
            ("hsn(b2c).csv".into(), csv(&HSN_HEADERS, hsn_rows(&self.hsn_b2c))),
            ("docs.csv".into(), docs),
            ("purchases.csv".into(), purchases),
        ]
    }

    /// Plain-language lines describing what is in the files, for the screen and the read-me.
    pub fn summary_lines(&self) -> Vec<String> {
        let sales = self.sales_totals();
        let input = self.input_totals();
        let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let b2b_taxable: Paise = self.b2b.iter().map(|d| d.taxable).sum();
        let b2c_taxable: Paise = self.b2cs.iter().map(|r| r.taxable).sum::<Paise>() + self.b2cl.iter().map(|d| d.taxable).sum::<Paise>() - self.cdnur.iter().map(|d| d.taxable).sum::<Paise>();
        let customers = self.b2b.iter().map(|d| d.gstin.as_str()).collect::<std::collections::BTreeSet<_>>().len();
        let mut out = vec![
            if self.b2b.is_empty() {
                "No bills to GST-registered customers (B2B).".to_string()
            } else {
                format!(
                    "B2B: {} to {}, value before GST {}.",
                    plural(Self::count(&self.b2b), "bill", "bills"),
                    plural(customers, "GST-registered customer", "GST-registered customers"),
                    b2b_taxable.format_inr()
                )
            },
            format!("Other sales (B2C): value before GST {} after their returns.", b2c_taxable.format_inr()),
        ];
        if !self.b2cl.is_empty() {
            out.push(format!("{} over {} to buyers in other states (B2C large).", plural(Self::count(&self.b2cl), "bill", "bills"), B2CL_ABOVE.format_inr().trim_end_matches(".00")));
        }
        let notes = Self::count(&self.cdnr) + Self::count(&self.cdnur);
        if notes > 0 {
            out.push(format!("{} for returns against B2B or B2C large bills.", plural(notes, "credit note", "credit notes")));
        }
        // One line for every number range used, so a busy month still fits on screen.
        let ranges: Vec<String> = self
            .docs
            .iter()
            .map(|d| {
                let cancelled = if d.cancelled > 0 { format!(", {} cancelled", d.cancelled) } else { String::new() };
                format!("{} {} to {} ({}{cancelled})", d.kind.to_lowercase(), d.first, d.last, d.issued)
            })
            .collect();
        if !ranges.is_empty() {
            out.push(format!("Numbers used: {}.", ranges.join("; ")));
        }
        let bills = self.purchases.iter().filter(|p| p.kind == "Invoice").map(|p| (p.date.as_str(), p.number.as_str(), p.party.as_str())).collect::<std::collections::BTreeSet<_>>().len();
        let debit = self.purchases.iter().filter(|p| p.kind == "Debit note").map(|p| p.number.as_str()).collect::<std::collections::BTreeSet<_>>().len();
        let debit_text = if debit == 0 { String::new() } else { format!(" less {}", plural(debit, "debit note", "debit notes")) };
        out.push(format!("Vendor bills: {}{debit_text}, input GST {}.", plural(bills, "bill", "bills"), input.tax().format_inr()));
        out.push(format!(
            "GST on sales {} (CGST {}, SGST {}, IGST {}) on value before GST {}.",
            sales.tax().format_inr(),
            sales.cgst.format_inr(),
            sales.sgst.format_inr(),
            sales.igst.format_inr(),
            sales.taxable.format_inr()
        ));
        out
    }

    fn read_me(&self, made_on: Date) -> String {
        let mut s = String::new();
        let mut line = |t: &str| {
            s.push_str(t);
            s.push_str("\r\n");
        };
        line(&format!("GST return files for {}", self.month_label()));
        let gstin = if self.gstin.is_empty() { String::new() } else { format!(", GSTIN {}", self.gstin) };
        line(&format!("{}{gstin}, {}", self.shop, place_text(&self.state)));
        line(&format!("Made by Local Retail on {}. For the accountant. Nothing has been filed or sent to the GST portal.", gst_date(&fmt_date(made_on))));
        line("");
        line("What is in this folder");
        for l in self.summary_lines() {
            line(&format!("- {l}"));
        }
        if self.matches_reports {
            line("- These amounts are the same as Reports -> GST and Reports -> HSN in the app for this month.");
        }
        line("");
        line("Files (columns follow the GST offline tool's GSTR-1 templates; check them against the version you use)");
        for (name, what) in [
            ("b2b.csv", "Bills to GST-registered customers, one row per bill and GST rate (table 4A)."),
            ("b2cl.csv", &format!("Bills over {} to unregistered buyers in other states (table 5).", B2CL_ABOVE.format_inr().trim_end_matches(".00"))),
            ("b2cs.csv", "All other sales to unregistered buyers, by place of supply and rate, after their returns (table 7)."),
            ("cdnr.csv", "Credit notes for returns against B2B bills (table 9B)."),
            ("cdnur.csv", "Credit notes for returns against B2C large bills (table 9B)."),
            ("hsn(b2b).csv", "HSN summary of B2B sales after returns (table 12, B2B tab)."),
            ("hsn(b2c).csv", "HSN summary of all other sales after returns (table 12, B2C tab)."),
            ("docs.csv", "Bill and credit note number ranges, with cancelled bills (table 13)."),
            ("purchases.csv", "Vendor bills by bill date and debit notes (goods sent back) with input GST, by vendor GSTIN, to match with GSTR-2B. Debit notes are negative."),
        ] {
            line(&format!("{name:<15}{what}"));
        }
        line("A file with only the column names has nothing to report for that section.");
        if !self.warnings.is_empty() {
            line("");
            line("Please check");
            for w in &self.warnings {
                line(&format!("- {}", w.replace('→', "->")));
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_match_the_templates() {
        assert_eq!(gst_date("2026-10-05"), "05-Oct-2026");
        assert_eq!(place_text("29"), "29-Karnataka");
        assert_eq!(place_text("97"), "97");
        assert_eq!(uqc("MTR", false), "MTR-METERS");
        assert_eq!(uqc("pcs", false), "PCS-PIECES");
        assert_eq!(uqc("PCS", true), "NA");
        assert_eq!(uqc("bundle", false), "OTH-OTHERS");
        assert_eq!(csv(&["A", "B"], [vec!["x, y".to_string(), "say \"hi\"".to_string()]]), "A,B\r\n\"x, y\",\"say \"\"hi\"\"\"\r\n");
        let (from, to) = month_range(2028, Month::February);
        assert_eq!((fmt_date(from), fmt_date(to)), ("2028-02-01".to_string(), "2028-02-29".to_string()));
        assert_eq!(folder_name(from), "GST 2028-02 February");
    }

    #[test]
    fn sections_follow_gstin_state_and_value() {
        assert!(section("29AAAAA0000A1ZY", "intra", Paise::from_rupees(500)) == Section::B2b);
        assert!(section("", "inter", Paise::from_rupees(100_001)) == Section::B2cl);
        assert!(section("", "inter", Paise::from_rupees(100_000)) == Section::B2cs, "exactly ₹1 lakh is still small");
        assert!(section("", "intra", Paise::from_rupees(500_000)) == Section::B2cs, "same-state sales are never B2C large");
        assert_eq!(place_of_supply("29", "", "", "intra"), "29");
        assert_eq!(place_of_supply("29", "", "33", "inter"), "33");
        assert_eq!(place_of_supply("29", "27AAAAA0000A1Z5", "", "inter"), "27");
    }
}
