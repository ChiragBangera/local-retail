//! Printable documents: A4 GST invoice, 58/80 mm thermal receipt, and tailoring slip.
//!
//! Callers pass fully formatted text (money, dates, quantities); templates only lay it out,
//! so a printed bill always matches the screen exactly (PRD §18).

pub mod qr;

use image::ImageEncoder;

use retail_domain::tags::{TagCode, TagLayout};
use serde::Serialize;
use typst_layout::PagedDocument;
use typst_as_lib::TypstEngine;
use typst_as_lib::typst_kit_options::TypstKitFontOptions;

const COMMON: &str = include_str!("../templates/common.typ");
const INVOICE: &str = include_str!("../templates/invoice.typ");
const RECEIPT: &str = include_str!("../templates/receipt.typ");
const SLIP: &str = include_str!("../templates/slip.typ");
const NOTE: &str = include_str!("../templates/note.typ");
const TAGS: &str = include_str!("../templates/tags.typ");
const ANNUAL: &str = include_str!("../templates/annual.typ");
const STATEMENT: &str = include_str!("../templates/statement.typ");
const REPORT: &str = include_str!("../templates/report.typ");

/// A UPI QR for the exact amount still to pay (UPI QR PRD §7), or on a bill already paid by
/// UPI the same QR marked paid (UPI QR PRD §5.4). Never more than one on a document.
#[derive(Debug, Clone, Default, Serialize)]
pub struct UpiQr {
    /// The QR as SVG (see [`qr::QrMatrix::svg`]).
    pub svg: String,
    /// e.g. "Scan to pay ₹1,499.00 by UPI".
    pub caption: String,
    /// e.g. "Demo Silks · demosilks@sbi".
    pub payee: String,
    /// e.g. "Bill INV/2026-27/0042".
    pub note: String,
    /// The `upi://pay` link, printed as a tappable "Pay … by UPI" on PDFs meant to be shared
    /// on a phone; empty on paper.
    pub link: String,
    /// e.g. "Pay ₹1,499.00 by UPI", the text of the link.
    pub link_text: String,
    /// Printed in a box above a QR already paid ("PAID · Do not pay again"); empty on a QR
    /// still to pay.
    pub mark: String,
}

impl UpiQr {
    /// Builds the QR for a UPI payment request. `shared` adds the tappable link.
    pub fn new(req: &retail_domain::upi::UpiRequest, shared: bool) -> Result<UpiQr, DocError> {
        let link = req.link();
        let matrix = qr::QrMatrix::encode(&link).map_err(DocError)?;
        let amount = req.amount.format_inr();
        Ok(UpiQr {
            svg: matrix.svg(),
            caption: format!("Scan to pay {amount} by UPI"),
            payee: format!("{} · {}", req.payee_name.trim(), req.upi_id),
            note: req.note.clone(),
            link_text: if shared { format!("Pay {amount} by UPI") } else { String::new() },
            link: if shared { link } else { String::new() },
            mark: String::new(),
        })
    }

    /// The QR a bill paid by UPI was printed with, marked paid, so a copy prints the bill as
    /// it was paid (the user, 2026-12-04). It never carries the tappable link.
    pub fn paid(req: &retail_domain::upi::UpiRequest) -> Result<UpiQr, DocError> {
        let mut q = UpiQr::new(req, false)?;
        q.caption = format!("Paid {} by UPI", req.amount.format_inr());
        q.mark = "PAID · Do not pay again".into();
        Ok(q)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct InvoiceLine {
    pub no: String,
    pub description: String,
    pub hsn: String,
    pub qty: String,
    pub price: String,
    pub discount: String,
    pub rate: String,
    pub amount: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TaxRow {
    pub rate: String,
    pub taxable: String,
    pub cgst: String,
    pub sgst: String,
    pub igst: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct InvoiceData {
    pub shop_name: String,
    pub shop_address: String,
    pub shop_phone: String,
    pub shop_gstin: String,
    /// "Tax invoice" or "Bill of supply".
    pub title: String,
    /// Under the Composition Scheme, "COMPOSITION TAXABLE PERSON, NOT ELIGIBLE TO COLLECT TAX
    /// ON SUPPLIES", printed at the top in bold (CGST Rule 5(1)); empty otherwise.
    pub declaration: String,
    pub number: String,
    pub date: String,
    pub customer_name: String,
    pub customer_phone: String,
    pub customer_gstin: String,
    pub place_of_supply: String,
    pub lines: Vec<InvoiceLine>,
    pub tax_rows: Vec<TaxRow>,
    pub inter_state: bool,
    /// (label, value) pairs shown above the total.
    pub totals: Vec<(String, String)>,
    pub total: String,
    pub amount_words: String,
    /// How a bill paid at once was paid, a line each. A bill with a money box has none.
    pub payments: Vec<String>,
    /// A bill that had money left to pay: its total, each payment with its day, and what is
    /// left, in one box in place of the total and the payments. A stitching bill always.
    pub money: Option<MoneyBox>,
    pub footer: String,
    /// e.g. "Return by 26 Nov 2026 · Exchange by 19 Dec 2026".
    pub policy: String,
    /// Code 128 bars of the bill number, so the bill can be scanned at returns.
    pub bill_bars: String,
    /// Receipt width: "58" or "80".
    pub width: String,
    /// Set on a cancelled bill, e.g. "Cancelled on 19 Nov 2026 at 15:42". Printed large.
    pub cancelled: String,
    /// The QR for what is still to pay on this bill, if anything.
    pub upi: Option<UpiQr>,
    /// A stitching bill of the tailoring business: its order and money (Tailoring module §9).
    pub stitching: Option<StitchingPrint>,
}

/// The stitching order a tailoring bill is for.
#[derive(Debug, Clone, Default, Serialize)]
pub struct StitchingPrint {
    /// e.g. "TO/2026-27/0004".
    pub order: String,
    pub booked: String,
}

/// What a stitching order or a bill not paid at once comes to, what was paid on it, and what
/// is left: the box on both copies of the slip and on the bill.
#[derive(Debug, Clone, Default, Serialize)]
pub struct MoneyBox {
    pub total: String,
    pub paid: Vec<PaidRow>,
    /// Still to pay; empty once it is paid in full.
    pub left: String,
    /// What it says when nothing is left: "PAID IN FULL" when empty. Goods that came back
    /// may have cleared it instead.
    pub settled: String,
}

/// Money paid on it: "Advance paid ₹500".
#[derive(Debug, Clone, Default, Serialize)]
pub struct PaidRow {
    pub label: String,
    pub amount: String,
    /// The day and way of each payment in it: "22 Nov 2026 · Cash".
    pub when: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SlipJob {
    pub job_type: String,
    pub description: String,
    pub fabric: String,
    pub measurements: Vec<(String, String)>,
    pub instructions: String,
    pub charge: String,
}

/// A short note on the bill printer (the owner's recovery code, Users and Access PRD §15 Q7).
#[derive(Debug, Clone, Default, Serialize)]
pub struct NoteData {
    pub shop_name: String,
    pub title: String,
    /// The one big line; empty for none.
    pub big: String,
    /// A QR code (SVG) under the title, such as the backup recovery key's; empty for none.
    pub qr: String,
    /// Lines in a fixed-width font under the QR, such as the key written out in groups.
    pub code: Vec<String>,
    pub lines: Vec<String>,
    pub footer: String,
    /// "58" or "80".
    pub width: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SlipData {
    pub shop_name: String,
    pub number: String,
    pub booked: String,
    pub customer_name: String,
    pub customer_phone: String,
    pub trial: String,
    pub due: String,
    pub jobs: Vec<SlipJob>,
    /// None for work that is not charged.
    pub money: Option<MoneyBox>,
    /// "58" or "80".
    pub width: String,
    /// The QR for the balance to pay on delivery, on the customer copy only.
    pub upi: Option<UpiQr>,
}

#[derive(Debug)]
pub struct DocError(pub String);

impl std::fmt::Display for DocError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for DocError {}

/// DejaVu Sans Mono (Bitstream Vera licence, see fonts/DejaVu-LICENSE.txt).
static MONO: &[u8] = include_bytes!("../fonts/DejaVuSansMono.ttf");

/// Holds the Typst engine (font scanning is done once).
pub struct Renderer {
    engine: TypstEngine,
}

impl Renderer {
    /// Scans system fonts (Segoe UI, Helvetica, Noto, DejaVu, and Indic fonts) and adds the
    /// one font we ship: DejaVu Sans Mono for the item code under barcodes on price tags.
    /// Typst's own bundled fonts (math and Computer Modern, ~10 MB) are not used.
    pub fn new() -> Renderer {
        let engine = TypstEngine::builder()
            .with_static_source_file_resolver([("common.typ", COMMON), ("invoice.typ", INVOICE), ("receipt.typ", RECEIPT), ("slip.typ", SLIP), ("note.typ", NOTE), ("tags.typ", TAGS), ("annual.typ", ANNUAL), ("statement.typ", STATEMENT), ("report.typ", REPORT)])
            .fonts([MONO])
            .search_fonts_with(TypstKitFontOptions::default().include_system_fonts(true))
            .build();
        Renderer { engine }
    }

    fn layout(&self, template: &str, json: String) -> Result<PagedDocument, DocError> {
        let mut inputs = typst::foundations::Dict::new();
        inputs.insert("data".into(), typst::foundations::IntoValue::into_value(json));
        self.engine.compile_with_input(template, inputs).output.map_err(|e| DocError(format!("could not lay out the document: {e:?}")))
    }

    fn render(&self, template: &str, json: String) -> Result<Vec<u8>, DocError> {
        let doc = self.layout(template, json)?;
        typst_pdf::pdf(&doc, &Default::default()).map_err(|e| DocError(format!("could not make the PDF: {e:?}")))
    }

    pub fn invoice_a4(&self, data: &InvoiceData) -> Result<Vec<u8>, DocError> {
        self.render("invoice.typ", serde_json::to_string(data).map_err(|e| DocError(e.to_string()))?)
    }

    pub fn receipt(&self, data: &InvoiceData) -> Result<Vec<u8>, DocError> {
        self.render("receipt.typ", serde_json::to_string(data).map_err(|e| DocError(e.to_string()))?)
    }

    pub fn tailoring_slip(&self, data: &SlipData) -> Result<Vec<u8>, DocError> {
        self.render("slip.typ", serde_json::to_string(data).map_err(|e| DocError(e.to_string()))?)
    }

    /// Every page drawn at `px_per_mm` pixels per millimetre: width, height, and premultiplied
    /// RGBA pixels.
    fn pixmaps(&self, template: &str, json: String, px_per_mm: f64) -> Result<Vec<(u32, u32, Vec<u8>)>, DocError> {
        let doc = self.layout(template, json)?;
        let opts = typst_render::RenderOptions { pixel_per_pt: typst::utils::Scalar::new(px_per_mm * 25.4 / 72.0), render_bleed: false };
        Ok(doc
            .pages()
            .iter()
            .map(|p| {
                let px = typst_render::render(p, &opts);
                (px.width(), px.height(), px.data().to_vec())
            })
            .collect())
    }

    /// Every page drawn at `px_per_mm` for showing on screen: width, height, and premultiplied
    /// RGBA pixels (a bill seen in the app as it prints).
    pub fn pictures(&self, doc: PrintDoc<'_>, px_per_mm: f64) -> Result<Vec<(u32, u32, Vec<u8>)>, DocError> {
        let (template, json) = doc.source()?;
        self.pixmaps(template, json, px_per_mm)
    }

    /// Every page as a PNG at `dpi` on white paper, for printing through the operating system
    /// without a PDF program (Windows).
    pub fn pngs(&self, doc: PrintDoc<'_>, dpi: f64) -> Result<Vec<Vec<u8>>, DocError> {
        self.pngs_as(doc, dpi, false)
    }

    /// Pictures of the pages for a thermal or label printer: pure black and white, nothing
    /// grey, so the printer's driver has nothing to dither or blur (the shop's bills printed
    /// soft through the Windows driver, 2026-11-24).
    pub fn pngs_mono(&self, doc: PrintDoc<'_>, dpi: f64) -> Result<Vec<Vec<u8>>, DocError> {
        self.pngs_as(doc, dpi, true)
    }

    fn pngs_as(&self, doc: PrintDoc<'_>, dpi: f64, mono: bool) -> Result<Vec<Vec<u8>>, DocError> {
        let (template, json) = doc.source()?;
        let mut out = Vec::new();
        for (w, h, rgba) in self.pixmaps(template, json, dpi / 25.4)? {
            // Over white: premultiplied colour plus the white showing through.
            let mut rgb: Vec<u8> = rgba.chunks(4).flat_map(|p| [p[0], p[1], p[2]].map(|c| c.saturating_add(255 - p[3]))).collect();
            if mono {
                // Each dot black or white, by how dark it is (as the printer dots are made).
                for px in rgb.chunks_mut(3) {
                    let lum = (px[0] as u32 * 299 + px[1] as u32 * 587 + px[2] as u32 * 114) / 1000;
                    let v = if lum < 160 { 0 } else { 255 };
                    px.copy_from_slice(&[v, v, v]);
                }
            }
            let mut png = Vec::new();
            image::codecs::png::PngEncoder::new(&mut png)
                .write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)
                .map_err(|e| DocError(format!("could not make the picture: {e}")))?;
            out.push(png);
        }
        Ok(out)
    }

    /// The PDF of a document to print.
    pub fn pdf(&self, doc: PrintDoc<'_>) -> Result<Vec<u8>, DocError> {
        let (template, json) = doc.source()?;
        self.render(template, json)
    }

    /// A bill or slip for a thermal printer as ESC/POS printer dots (see [`escpos`]):
    /// `width_mm` is the printer's print line (72 or 48 mm).
    pub fn escpos(&self, doc: PrintDoc<'_>, width_mm: f64) -> Result<Vec<u8>, DocError> {
        let (template, json) = doc.source()?;
        let dots = (width_mm * escpos::DOTS_PER_MM).round() as u32;
        let pages: Vec<escpos::Bitmap> = self.pixmaps(template, json, escpos::DOTS_PER_MM)?.iter().map(|(w, h, rgba)| escpos::Bitmap::from_rgba(*w, *h, rgba, dots)).collect();
        // A stitching slip's copies (customer's, tailor's) are cut apart: a cut after each.
        if matches!(doc, PrintDoc::Slip(_)) {
            return Ok(pages.iter().flat_map(|p| escpos::job(std::slice::from_ref(p), true)).collect());
        }
        Ok(escpos::job(&pages, true))
    }

    /// Price tags for a label printer as TSPL commands (see [`tspl`]), one bitmap per row of
    /// labels at 8 dots per millimetre.
    pub fn tspl(&self, sheet: &TagSheet, feed: tspl::Feed) -> Result<Vec<u8>, DocError> {
        let (template, json) = PrintDoc::Tags(sheet).source()?;
        let across = sheet.across.max(1) as f64;
        let width_mm = sheet.width_mm * across + sheet.gap_mm * (across - 1.0);
        let rows: Vec<escpos::Bitmap> = self.pixmaps(template, json, escpos::DOTS_PER_MM)?.iter().map(|(w, h, rgba)| escpos::Bitmap::from_rgba(*w, *h, rgba, w.div_ceil(8) * 8)).collect();
        Ok(tspl::job(&rows, width_mm, sheet.height_mm, sheet.gap_down_mm, feed))
    }
}

/// A document to print as a PDF, pictures, or printer dots.
#[derive(Clone, Copy)]
pub enum PrintDoc<'a> {
    InvoiceA4(&'a InvoiceData),
    Receipt(&'a InvoiceData),
    Slip(&'a SlipData),
    Tags(&'a TagSheet),
    Note(&'a NoteData),
}

impl PrintDoc<'_> {
    fn source(&self) -> Result<(&'static str, String), DocError> {
        let json = |r: Result<String, serde_json::Error>| r.map_err(|e| DocError(e.to_string()));
        Ok(match self {
            PrintDoc::InvoiceA4(d) => ("invoice.typ", json(serde_json::to_string(d))?),
            PrintDoc::Receipt(d) => ("receipt.typ", json(serde_json::to_string(d))?),
            PrintDoc::Slip(d) => ("slip.typ", json(serde_json::to_string(d))?),
            PrintDoc::Tags(d) => ("tags.typ", json(serde_json::to_string(d))?),
            PrintDoc::Note(d) => ("note.typ", json(serde_json::to_string(d))?),
        })
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct StatementRow {
    pub date: String,
    pub what: String,
    pub detail: String,
    pub charged: String,
    pub paid: String,
    pub balance: String,
}

/// A customer's or vendor's statement of account (PRD §19.1), A4.
#[derive(Debug, Clone, Default, Serialize)]
pub struct StatementData {
    pub shop_name: String,
    pub shop_gstin: String,
    /// e.g. "Statement of account".
    pub title: String,
    pub period: String,
    pub generated: String,
    pub party_name: String,
    pub party_info: String,
    /// Column names, e.g. "Billed" and "Paid" for a customer.
    pub charged_label: String,
    pub paid_label: String,
    /// e.g. "Owed on 1 Apr 2026".
    pub opening_label: String,
    pub opening: String,
    pub rows: Vec<StatementRow>,
    /// e.g. "Asha owes ₹1,250.00".
    pub closing_text: String,
    pub note: String,
    /// The QR for the total owed now, on a customer's statement only.
    pub upi: Option<UpiQr>,
}

impl Renderer {
    pub fn statement(&self, data: &StatementData) -> Result<Vec<u8>, DocError> {
        self.render("statement.typ", serde_json::to_string(data).map_err(|e| DocError(e.to_string()))?)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SummaryRow {
    pub label: String,
    pub value: String,
    /// Totals and results are printed bold.
    pub strong: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SummarySection {
    pub title: String,
    pub note: String,
    pub rows: Vec<SummaryRow>,
}

/// Annual business summary for the accountant (PRD §19.2): A4, laid out in two columns.
#[derive(Debug, Clone, Default, Serialize)]
pub struct AnnualSummary {
    pub shop_name: String,
    pub shop_gstin: String,
    /// e.g. "Business summary 2026-27".
    pub title: String,
    /// e.g. "1 Apr 2026 to 19 Nov 2026".
    pub period: String,
    /// e.g. "Made by Local Retail on 19 Nov 2026 at 15:42".
    pub generated: String,
    /// One line on whether the books balance and stock matches the accounts.
    pub check: String,
    /// Sections in the left and right columns.
    pub left: Vec<SummarySection>,
    pub right: Vec<SummarySection>,
}

impl Renderer {
    pub fn annual_summary(&self, data: &AnnualSummary) -> Result<Vec<u8>, DocError> {
        self.render("annual.typ", serde_json::to_string(data).map_err(|e| DocError(e.to_string()))?)
    }
}

/// One column of a printed report.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ReportColumn {
    pub label: String,
    /// Numbers are right-aligned.
    pub right: bool,
    /// Takes the space left over (usually the item or name column).
    pub wide: bool,
}

/// One headline figure of a printed report: "Discount given", "₹4,215", and its note.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ReportFigure {
    pub label: String,
    pub value: String,
    pub note: String,
}

/// One line of a printed report: a cell per column. A "group" line prints its first cell as
/// a heading across the page; a "total" line is printed bold.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ReportRow {
    pub cells: Vec<String>,
    /// "", "group", or "total".
    pub style: String,
    /// A smaller second line under the first cell, as on the screen's report rows.
    pub sub: String,
}

/// Any report as an A4 table (PRD §19.4 Print and Save PDF). Long reports run over pages
/// with the column headings repeated.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ReportDoc {
    pub shop_name: String,
    pub shop_gstin: String,
    pub title: String,
    /// e.g. "As of 31 Mar 2026" or "1 Oct 2026 to 31 Oct 2026".
    pub period: String,
    pub generated: String,
    /// The report's summary line, printed above the table.
    pub summary: String,
    /// The headline figures the screen shows over the table, printed between the summary and
    /// the table; none for most reports.
    pub figures: Vec<ReportFigure>,
    pub columns: Vec<ReportColumn>,
    pub rows: Vec<ReportRow>,
    /// Small print under the table.
    pub note: String,
}

impl Renderer {
    pub fn report(&self, data: &ReportDoc) -> Result<Vec<u8>, DocError> {
        self.render("report.typ", serde_json::to_string(data).map_err(|e| DocError(e.to_string()))?)
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Tag {
    pub shop_name: String,
    pub brand: String,
    pub name: String,
    pub detail: String,
    /// The product's other details chosen in the tag design, "Cotton · Slim fit"; empty for
    /// none.
    pub extra: String,
    pub price: String,
    pub mrp: String,
    pub code: String,
    /// Code 128 bar pattern as '1' (bar) and '0' (space) modules; empty on a QR tag.
    pub bars: String,
    /// The QR code as SVG; empty on a barcode tag.
    pub qr: String,
}

impl Tag {
    /// Draws the item's code the way the design asks: a QR code or a Code 128 barcode.
    pub fn with_code(mut self, layout: &TagLayout) -> Result<Tag, DocError> {
        match layout.code {
            TagCode::Qr => {
                let m = qr::QrMatrix::encode(&self.code).map_err(|_| DocError("This code is too long for a QR tag".into()))?;
                self.qr = m.svg_with_quiet(TAG_QR_QUIET);
                self.bars.clear();
            }
            TagCode::Barcode => {
                self.bars = code128_bars(&self.code).ok_or_else(|| DocError("This code has characters a barcode cannot print. Choose QR code".into()))?;
                self.qr.clear();
            }
        }
        Ok(self)
    }
}

/// White modules around a tag's QR code. Two are enough for a shop scanner and the label's
/// own clear edge adds more; four (the full standard) would make the code a fifth bigger.
pub const TAG_QR_QUIET: usize = 2;

/// The width of the code's thinnest bar or smallest square on the label, in millimetres, as
/// the tag template draws it: a barcode across the label's width, a QR code at its size (less
/// the line of text above it). A label printer prints 8 dots a millimetre: a bar needs two
/// whole dots (0.25 mm) to keep its width on paper, and a QR square a little more, or shop
/// scanners start to misread.
pub fn code_module_mm(tag: &Tag, layout: &TagLayout) -> f64 {
    let mm = |tenths: u32| tenths as f64 / 10.0;
    match layout.code {
        TagCode::Barcode => {
            let m = tag.bars.len().max(1) as f64;
            (mm(layout.width) - 3.0) / m
        }
        TagCode::Qr => {
            let Ok(q) = qr::QrMatrix::encode(&tag.code) else { return 0.0 };
            let k = (mm(layout.height) / 25.0).clamp(0.8, 1.5);
            let side = if layout.lines.code { mm(layout.qr).min(mm(layout.height) - 3.0 - 2.8 * k) } else { mm(layout.qr) };
            side / (q.size + 2 * TAG_QR_QUIET) as f64
        }
    }
}

/// The smallest bar and square [`code_module_mm`] allows.
pub const MIN_BAR_MM: f64 = 0.25;
pub const MIN_QR_MODULE_MM: f64 = 0.3;

/// Which lines print, as the template reads them.
#[derive(Debug, Clone, Default, Serialize)]
pub struct TagShow {
    pub shop: bool,
    pub brand: bool,
    pub name: bool,
    pub detail: bool,
    pub price: bool,
    pub mrp: bool,
    pub code: bool,
}

/// A run of price tags laid out for the shop's label roll (PRD §7.3).
#[derive(Debug, Clone, Default, Serialize)]
pub struct TagSheet {
    /// One label, in millimetres.
    pub width_mm: f64,
    pub height_mm: f64,
    /// Labels side by side on the roll, and the gap between them.
    pub across: u32,
    pub gap_mm: f64,
    /// The gap down the roll to the next row of labels.
    pub gap_down_mm: f64,
    /// The QR code's side; 0 on barcode tags.
    pub qr_mm: f64,
    pub upside_down: bool,
    pub nudge_x_mm: f64,
    pub nudge_y_mm: f64,
    pub show: TagShow,
    pub tags: Vec<Tag>,
}

impl TagSheet {
    pub fn new(layout: &TagLayout, tags: Vec<Tag>) -> TagSheet {
        let mm = |tenths: i64| tenths as f64 / 10.0;
        let l = &layout.lines;
        TagSheet {
            width_mm: mm(layout.width.into()),
            height_mm: mm(layout.height.into()),
            across: layout.across,
            gap_mm: mm(layout.gap.into()),
            gap_down_mm: mm(layout.gap_down.into()),
            qr_mm: if layout.code == TagCode::Qr { mm(layout.qr.into()) } else { 0.0 },
            upside_down: layout.upside_down,
            nudge_x_mm: mm(layout.nudge_x.into()),
            nudge_y_mm: mm(layout.nudge_y.into()),
            show: TagShow { shop: l.shop, brand: l.brand, name: l.name, detail: l.detail, price: l.price, mrp: l.mrp, code: l.code },
            tags,
        }
    }
}

/// A picture of a tag sheet's first row, for the screen.
#[derive(Debug, Clone)]
pub struct TagPicture {
    pub width: u32,
    pub height: u32,
    /// Pixels row by row, four bytes each (red, green, blue, alpha, premultiplied).
    pub rgba: Vec<u8>,
}

impl Renderer {
    /// One row of labels per page, sized for a label printer roll.
    pub fn tags(&self, sheet: &TagSheet) -> Result<Vec<u8>, DocError> {
        self.render("tags.typ", serde_json::to_string(sheet).map_err(|e| DocError(e.to_string()))?)
    }

    /// The first row of tags as pixels, laid out by the same template that prints them, so the
    /// preview on screen is what the printer gets. `px_per_mm` sets the picture's size.
    pub fn tags_picture(&self, sheet: &TagSheet, px_per_mm: f64) -> Result<TagPicture, DocError> {
        let doc = self.layout("tags.typ", serde_json::to_string(sheet).map_err(|e| DocError(e.to_string()))?)?;
        let page = doc.pages().first().ok_or_else(|| DocError("no tag to show".into()))?;
        let opts = typst_render::RenderOptions { pixel_per_pt: typst::utils::Scalar::new(px_per_mm * 25.4 / 72.0), render_bleed: false };
        let pixmap = typst_render::render(page, &opts);
        Ok(TagPicture { width: pixmap.width(), height: pixmap.height(), rgba: pixmap.data().to_vec() })
    }
}

/// Code 128 bar widths for values 0..=105, then the stop pattern.
const CODE128: [&str; 107] = [
    "212222", "222122", "222221", "121223", "121322", "131222", "122213", "122312", "132212", "221213", "221312", "231212", "112232", "122132",
    "122231", "113222", "123122", "123221", "223211", "221132", "221231", "213212", "223112", "312131", "311222", "321122", "321221", "312212",
    "322112", "322211", "212123", "212321", "232121", "111323", "131123", "131321", "112313", "132113", "132311", "211313", "231113", "231311",
    "112133", "112331", "132131", "113123", "113321", "133121", "313121", "211331", "231131", "213113", "213311", "213131", "311123", "311321",
    "331121", "312113", "312311", "332111", "314111", "221411", "431111", "111224", "111422", "121124", "121421", "141122", "141221", "112214",
    "112412", "122114", "122411", "142112", "142211", "241211", "221114", "413111", "241112", "134111", "111242", "121142", "121241", "114212",
    "124112", "124211", "411212", "421112", "421211", "212141", "214121", "412121", "111143", "111341", "131141", "114113", "114311", "411113",
    "411311", "113141", "114131", "311141", "411131", "211412", "211214", "211232", "2331112",
];

/// Encodes printable ASCII as Code 128 (code set B) modules, with quiet zones.
/// Returns None for characters outside printable ASCII.
pub fn code128_bars(text: &str) -> Option<String> {
    // All digits, an even count: set C, two digits to a symbol (half the width).
    let set_c = text.len() >= 4 && text.len() % 2 == 0 && text.chars().all(|c| c.is_ascii_digit());
    let mut values = vec![if set_c { 105u32 } else { 104u32 }];
    if set_c {
        for pair in text.as_bytes().chunks(2) {
            values.push(((pair[0] - b'0') * 10 + (pair[1] - b'0')) as u32);
        }
    }
    for ch in text.chars().filter(|_| !set_c) {
        let c = ch as u32;
        if !(32..=126).contains(&c) {
            return None;
        }
        values.push(c - 32);
    }
    let checksum = values.iter().enumerate().map(|(i, v)| if i == 0 { *v } else { *v * i as u32 }).sum::<u32>() % 103;
    values.push(checksum);
    values.push(106);
    let mut out = String::from("0000000000");
    for v in values {
        for (i, w) in CODE128[v as usize].chars().enumerate() {
            let bit = if i % 2 == 0 { '1' } else { '0' };
            for _ in 0..w.to_digit(10).unwrap() {
                out.push(bit);
            }
        }
    }
    out.push_str("0000000000");
    Some(out)
}

impl Default for Renderer {
    fn default() -> Self {
        Renderer::new()
    }
}

pub mod escpos;
pub mod tspl;

const ONES: [&str; 20] = [
    "", "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten", "Eleven", "Twelve", "Thirteen", "Fourteen", "Fifteen",
    "Sixteen", "Seventeen", "Eighteen", "Nineteen",
];
const TENS: [&str; 10] = ["", "", "Twenty", "Thirty", "Forty", "Fifty", "Sixty", "Seventy", "Eighty", "Ninety"];

fn below_hundred(n: u64) -> String {
    if n < 20 {
        ONES[n as usize].to_string()
    } else if n % 10 == 0 {
        TENS[(n / 10) as usize].to_string()
    } else {
        format!("{}-{}", TENS[(n / 10) as usize], ONES[(n % 10) as usize])
    }
}

fn below_thousand(n: u64) -> String {
    match (n / 100, n % 100) {
        (0, r) => below_hundred(r),
        (h, 0) => format!("{} Hundred", ONES[h as usize]),
        (h, r) => format!("{} Hundred {}", ONES[h as usize], below_hundred(r)),
    }
}

/// Indian numbering in words: crore, lakh, thousand.
pub fn number_in_words(n: u64) -> String {
    if n == 0 {
        return "Zero".into();
    }
    let mut parts = Vec::new();
    let crore = n / 10_000_000;
    let lakh = (n / 100_000) % 100;
    let thousand = (n / 1_000) % 100;
    let rest = n % 1_000;
    if crore > 0 {
        parts.push(format!("{} Crore", number_in_words(crore)));
    }
    if lakh > 0 {
        parts.push(format!("{} Lakh", below_hundred(lakh)));
    }
    if thousand > 0 {
        parts.push(format!("{} Thousand", below_hundred(thousand)));
    }
    if rest > 0 {
        parts.push(below_thousand(rest));
    }
    parts.join(" ")
}

/// `Rupees One Thousand Four Hundred Thirty-Eight and Fifty Paise Only`.
pub fn amount_in_words(paise: i64) -> String {
    let p = paise.unsigned_abs();
    let (r, ps) = (p / 100, p % 100);
    let mut s = format!("Rupees {}", number_in_words(r));
    if ps > 0 {
        s.push_str(&format!(" and {} Paise", below_hundred(ps)));
    }
    s.push_str(" Only");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words() {
        assert_eq!(amount_in_words(143_800), "Rupees One Thousand Four Hundred Thirty-Eight Only");
        assert_eq!(amount_in_words(12_345_678_950), "Rupees Twelve Crore Thirty-Four Lakh Fifty-Six Thousand Seven Hundred Eighty-Nine and Fifty Paise Only");
        assert_eq!(number_in_words(100_000), "One Lakh");
        assert_eq!(number_in_words(0), "Zero");
    }

    #[test]
    fn code128_table_is_consistent() {
        for (i, p) in CODE128.iter().enumerate() {
            let sum: u32 = p.chars().map(|c| c.to_digit(10).unwrap()).sum();
            assert_eq!(sum, if i == 106 { 13 } else { 11 }, "pattern {i}");
        }
        let unique: std::collections::HashSet<_> = CODE128.iter().collect();
        assert_eq!(unique.len(), 107);
        // "PJJ123C" is the classic worked example: checksum value 54.
        let bars = code128_bars("PJJ123C").unwrap();
        assert_eq!(bars.len(), 20 + 11 * 9 + 13);
        assert!(code128_bars("é").is_none());
        // Digits in pairs (set C): start C 105 (211232), 26 (321221), 27 (312212), 00 (212222),
        // 01 (222122), check (105 + 26 + 54 + 0 + 4) % 103 = 86 (411212), stop.
        let c = code128_bars("26270001").unwrap();
        let widths = |p: &str| p.chars().enumerate().map(|(i, w)| (if i % 2 == 0 { "1" } else { "0" }).repeat(w.to_digit(10).unwrap() as usize)).collect::<String>();
        let want = format!("0000000000{}{}{}{}{}{}{}0000000000", widths("211232"), widths("321221"), widths("312212"), widths("212222"), widths("222122"), widths("411212"), widths("2331112"));
        assert_eq!(c, want);
        assert_eq!(c.len(), 20 + 6 * 11 + 13);
    }

    #[test]
    fn renders_upi_qr_on_every_document() {
        let r = Renderer::new();
        let req = retail_domain::upi::UpiRequest {
            upi_id: "demosilks@sbi".into(),
            payee_name: "Demo Silks".into(),
            amount: retail_domain::Paise(49_900),
            note: "Bill INV/2026-27/0042".into(),
            reference: "INV/2026-27/0042".into(),
            merchant_code: String::new(),
        };
        let paper = UpiQr::new(&req, false).unwrap();
        let shared = UpiQr::new(&req, true).unwrap();
        assert_eq!(paper.caption, "Scan to pay ₹499.00 by UPI");
        assert!(paper.link.is_empty() && shared.link.starts_with("upi://pay?pa=demosilks@sbi") && shared.link_text == "Pay ₹499.00 by UPI");
        let bill = InvoiceData {
            shop_name: "Demo Silks".into(),
            title: "Tax invoice".into(),
            number: "INV/2026-27/0042".into(),
            customer_name: "Walk-in customer".into(),
            lines: vec![InvoiceLine { no: "1".into(), description: "Cotton kurti".into(), qty: "1".into(), amount: "₹1,499.00".into(), ..Default::default() }],
            total: "₹1,499".into(),
            // A copy of a split bill: cash, UPI with its reference (a note line, no amount),
            // and the UPI still to pay (the user, 2026-12-04).
            payments: vec!["Paid by Cash ₹800.00".into(), "Paid by UPI to SBI current account ₹200.00".into(), "UPI ref 4123 4567 8901".into(), "To pay by UPI ₹499.00".into()],
            width: "58".into(),
            upi: Some(paper.clone()),
            ..Default::default()
        };
        let mut pdfs = vec![
            ("upi-receipt-58.pdf", r.receipt(&bill).unwrap()),
            ("upi-receipt-80.pdf", r.receipt(&InvoiceData { width: "80".into(), ..bill.clone() }).unwrap()),
            ("upi-invoice.pdf", r.invoice_a4(&InvoiceData { upi: Some(shared.clone()), ..bill.clone() }).unwrap()),
        ];
        let slip = SlipData { shop_name: "Demo Silks".into(), number: "TO/2026-27/0001".into(), money: Some(MoneyBox { total: "₹499".into(), left: "₹499".into(), ..Default::default() }), width: "80".into(), upi: Some(paper.clone()), ..Default::default() };
        pdfs.push(("upi-slip.pdf", r.tailoring_slip(&slip).unwrap()));
        let st = StatementData { shop_name: "Demo Silks".into(), title: "Statement of account".into(), closing_text: "Asha owes ₹499.00".into(), upi: Some(shared), ..Default::default() };
        pdfs.push(("upi-statement.pdf", r.statement(&st).unwrap()));
        for (_, pdf) in &pdfs {
            assert!(pdf.starts_with(b"%PDF"));
        }
        // The link is in the shared PDFs only.
        let has_link = |pdf: &[u8]| pdf.windows(10).any(|w| w == b"upi://pay?");
        assert!(!has_link(&pdfs[0].1) && has_link(&pdfs[2].1) && has_link(&pdfs[4].1));
        // A copy of a bill paid by UPI: the same QR, boxed as paid, and never a link, even
        // on a PDF shared to a phone (UPI QR PRD §5.4).
        let done = UpiQr::paid(&req).unwrap();
        assert_eq!((done.caption.as_str(), done.mark.as_str(), done.svg == paper.svg), ("Paid ₹499.00 by UPI", "PAID · Do not pay again", true));
        assert!(done.link.is_empty() && done.link_text.is_empty() && paper.mark.is_empty());
        let paid_bill = InvoiceData { payments: vec!["Paid by Cash ₹1,000.00".into(), "Paid by UPI to SBI current account ₹499.00".into(), "UPI ref 4123 4567 8901".into()], upi: Some(done), ..bill.clone() };
        pdfs.push(("upi-paid-receipt-58.pdf", r.receipt(&paid_bill).unwrap()));
        pdfs.push(("upi-paid-receipt-80.pdf", r.receipt(&InvoiceData { width: "80".into(), ..paid_bill.clone() }).unwrap()));
        pdfs.push(("upi-paid-invoice.pdf", r.invoice_a4(&paid_bill).unwrap()));
        assert!(pdfs[5..].iter().all(|(_, pdf)| pdf.starts_with(b"%PDF") && !has_link(pdf)));
        if let Some(dir) = std::env::var_os("RETAIL_DOCS_DUMP") {
            for (name, pdf) in &pdfs {
                std::fs::write(std::path::PathBuf::from(&dir).join(name), pdf).unwrap();
            }
        }
    }

    /// A composition shop's bill of supply (GST Composition module): no GST column or tax rows,
    /// on A4 and on both receipt widths (the composition words are not printed, the owner's
    /// choice). `DOCS_SAMPLE_DIR` keeps
    /// pictures to look at.
    #[test]
    fn a_composition_bill_is_a_bill_of_supply() {
        let r = Renderer::new();
        let bill = InvoiceData {
            shop_name: "Demo Silks".into(),
            shop_address: "Main Road, Udupi".into(),
            shop_gstin: "29AAAAA0000A1ZY".into(),
            title: "Bill of supply".into(),
            // Not printed: the owner's choice (2026-11-26).
            declaration: String::new(),
            number: "INV/2026-27/0007".into(),
            date: "26 Nov 2026".into(),
            customer_name: "Walk-in customer".into(),
            place_of_supply: "Karnataka (29)".into(),
            lines: vec![
                InvoiceLine { no: "1".into(), description: "Jockey Vest US 20 · M".into(), hsn: "610910".into(), qty: "2".into(), price: "₹499.00".into(), amount: "₹998.00".into(), ..Default::default() },
                InvoiceLine { no: "2".into(), description: "Raymond Formal Shirt · 40".into(), hsn: "620520".into(), qty: "1".into(), price: "₹1,899.00".into(), discount: "₹100.00".into(), amount: "₹1,799.00".into(), ..Default::default() },
            ],
            totals: vec![("Price before discount".into(), "₹2,897.00".into()), ("Discount".into(), "−₹100.00".into())],
            total: "₹2,797".into(),
            amount_words: "Two thousand seven hundred ninety-seven rupees only".into(),
            payments: vec!["Paid by Cash ₹2,797.00".into()],
            policy: "Exchange by 3 Dec 2026".into(),
            bill_bars: code128_bars("26270007").unwrap(),
            footer: "Thank you for shopping with us.".into(),
            width: "80".into(),
            ..Default::default()
        };
        let a4 = r.pngs(PrintDoc::InvoiceA4(&bill), 100.0).unwrap();
        let r80 = r.pngs(PrintDoc::Receipt(&bill), 203.2).unwrap();
        let b58 = InvoiceData { width: "58".into(), ..bill.clone() };
        let r58 = r.pngs(PrintDoc::Receipt(&b58), 203.2).unwrap();
        assert!(a4[0].starts_with(b"\x89PNG") && r80[0].starts_with(b"\x89PNG") && r58[0].starts_with(b"\x89PNG"));
        if let Ok(dir) = std::env::var("DOCS_SAMPLE_DIR") {
            std::fs::write(format!("{dir}/composition-a4.png"), &a4[0]).unwrap();
            std::fs::write(format!("{dir}/composition-80.png"), &r80[0]).unwrap();
            std::fs::write(format!("{dir}/composition-58.png"), &r58[0]).unwrap();
        }
    }

    /// What a page says, its lines joined as they are drawn.
    fn text_of(r: &Renderer, template: &str, data: String) -> String {
        fn walk(frame: &typst::layout::Frame, out: &mut String) {
            for (_, item) in frame.items() {
                match item {
                    typst::layout::FrameItem::Group(g) => walk(&g.frame, out),
                    typst::layout::FrameItem::Text(t) => {
                        out.push_str(&t.text);
                        out.push(' ');
                    }
                    _ => {}
                }
            }
        }
        r.layout(template, data)
            .unwrap()
            .pages()
            .iter()
            .map(|p| {
                let mut out = String::new();
                walk(&p.frame, &mut out);
                out
            })
            .collect::<Vec<_>>()
            .join("\u{c}")
    }

    fn paid(label: &str, amount: &str, when: &[&str]) -> PaidRow {
        PaidRow { label: label.into(), amount: amount.into(), when: when.iter().map(|w| w.to_string()).collect() }
    }

    /// A stitching bill is the tailoring business's own (Tailoring module §9): its name, no
    /// GSTIN or GST, the order it is for, and one box with the total, what was paid and when,
    /// and what is left (the user, 2026-12-20). `DOCS_SAMPLE_DIR` keeps the pictures.
    #[test]
    fn a_stitching_bill_is_the_tailoring_business_own() {
        let r = Renderer::new();
        let req = retail_domain::upi::UpiRequest {
            upi_id: "demosilks@sbi".into(),
            payee_name: "Demo Silks".into(),
            amount: retail_domain::Paise(10_000),
            note: "Bill TL/2026-27/0001".into(),
            reference: "TL/2026-27/0001".into(),
            merchant_code: String::new(),
        };
        let bill = InvoiceData {
            shop_name: "Demo Tailors".into(),
            shop_address: "Main Road, Udupi".into(),
            title: "Bill".into(),
            number: "TL/2026-27/0001".into(),
            date: "26 Nov 2026".into(),
            customer_name: "Priya Rao".into(),
            customer_phone: "9845077665".into(),
            lines: vec![
                InvoiceLine { no: "1".into(), description: "Blouse stitching – Silk blouse, princess cut".into(), hsn: "998821".into(), qty: "1".into(), price: "₹550".into(), amount: "₹550".into(), ..Default::default() },
                InvoiceLine { no: "2".into(), description: "Saree Fall and Pico stitching".into(), hsn: "998821".into(), qty: "1".into(), price: "₹150".into(), amount: "₹150".into(), ..Default::default() },
            ],
            total: "₹700".into(),
            amount_words: "Seven hundred rupees only".into(),
            footer: "Thank you for choosing Demo Tailors.".into(),
            bill_bars: code128_bars("26270001").unwrap_or_default(),
            width: "80".into(),
            upi: Some(UpiQr::new(&req, false).unwrap()),
            stitching: Some(StitchingPrint {
                order: "TO/2026-27/0004".into(),
                booked: "22 Nov 2026".into(),
            }),
            money: Some(MoneyBox {
                total: "₹700".into(),
                paid: vec![paid("Advance paid", "₹200", &["22 Nov 2026 · Cash"]), paid("Paid at hand over", "₹400", &["26 Nov 2026 · UPI"])],
                left: "₹100".into(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let full = InvoiceData {
            upi: None,
            money: bill.money.clone().map(|m| MoneyBox { paid: vec![paid("Advance paid", "₹200", &["22 Nov 2026 · Cash"]), paid("Paid at hand over", "₹500", &["26 Nov 2026 · Cash"])], left: String::new(), ..m }),
            ..bill.clone()
        };
        for (template, b) in [("receipt.typ", &bill), ("invoice.typ", &bill), ("receipt.typ", &full), ("invoice.typ", &full)] {
            let says = text_of(&r, template, serde_json::to_string(b).unwrap());
            for word in ["Priya Rao", "9845077665", "TO/2026-27/0004", "Total", "₹700", "Advance paid", "₹200", "22 Nov 2026 · Cash", "Paid at hand over"] {
                assert!(says.contains(word), "{word} is not on {template}: {says}");
            }
            let owed = says.contains("LEFT TO PAY") && says.contains("₹100");
            assert_eq!((owed, says.contains("PAID IN FULL")), if b.upi.is_some() { (true, false) } else { (false, true) }, "{says}");
        }
        if let Ok(dir) = std::env::var("DOCS_SAMPLE_DIR") {
            let narrow = InvoiceData { width: "58".into(), ..bill.clone() };
            for (name, doc, dpi) in [("stitching-a4", PrintDoc::InvoiceA4(&bill), 100.0), ("stitching-80", PrintDoc::Receipt(&bill), 203.2), ("stitching-58", PrintDoc::Receipt(&narrow), 203.2), ("stitching-paid", PrintDoc::Receipt(&full), 203.2)] {
                std::fs::write(format!("{dir}/{name}.png"), &r.pngs(doc, dpi).unwrap()[0]).unwrap();
            }
        }
    }

    /// A shop bill with money left to pay prints the stitching bill's box: the total, each
    /// payment with its day, and what is left or that it is paid in full. A bill paid at once
    /// has no box. `DOCS_SAMPLE_DIR` keeps the pictures.
    #[test]
    fn a_part_paid_bill_says_what_is_left_in_a_box() {
        let r = Renderer::new();
        let bill = InvoiceData {
            shop_name: "Demo Silks".into(),
            shop_address: "Main Road, Udupi".into(),
            title: "Bill of supply".into(),
            number: "INV/2026-27/0042".into(),
            date: "24 Dec 2026".into(),
            customer_name: "Asha Rao".into(),
            customer_phone: "9845077665".into(),
            lines: vec![InvoiceLine { no: "1".into(), description: "Shirt · Size M · Blue".into(), hsn: "620520".into(), qty: "1".into(), price: "₹1,100.00".into(), discount: "₹100.00".into(), amount: "₹1,000.00".into(), ..Default::default() }],
            totals: vec![("Price before discount".into(), "₹1,100.00".into()), ("Discount".into(), "−₹100.00".into())],
            total: "₹1,000.00".into(),
            amount_words: "One thousand rupees only".into(),
            footer: "Thank you for shopping with us.".into(),
            policy: "Return by 31 Dec 2026 · Exchange by 23 Jan 2027".into(),
            bill_bars: code128_bars("26270042").unwrap_or_default(),
            width: "80".into(),
            money: Some(MoneyBox { total: "₹1,000".into(), paid: vec![paid("Paid", "₹500", &["24 Dec 2026 · Cash"])], left: "₹500".into(), ..Default::default() }),
            ..Default::default()
        };
        let none = InvoiceData { money: Some(MoneyBox { total: "₹1,000".into(), left: "₹1,000".into(), ..Default::default() }), ..bill.clone() };
        let full = InvoiceData {
            money: Some(MoneyBox { total: "₹1,000".into(), paid: vec![paid("Paid", "₹500", &["24 Dec 2026 · Cash"]), paid("Paid later", "₹500", &["2 Jan 2027 · UPI to SBI current account", "UPI ref 4123 4567 8901"])], left: String::new(), ..Default::default() }),
            ..bill.clone()
        };
        let returned = InvoiceData { width: "58".into(), money: Some(MoneyBox { total: "₹1,000".into(), paid: vec![paid("Goods returned", "₹1,000", &[])], settled: "NOTHING LEFT".into(), ..Default::default() }), ..bill.clone() };
        let at_once = InvoiceData { money: None, payments: vec!["Paid by Cash ₹1,000.00".into()], ..bill.clone() };
        for template in ["receipt.typ", "invoice.typ"] {
            let says = |b: &InvoiceData| text_of(&r, template, serde_json::to_string(b).unwrap());
            let (left, nothing, paid_up, plain) = (says(&bill), says(&none), says(&full), says(&at_once));
            for word in ["Price before discount", "Discount", "Total", "24 Dec 2026 · Cash", "LEFT TO PAY", "₹500"] {
                assert!(left.contains(word), "{word} is not on {template}: {left}");
            }
            assert_eq!(left.matches("Total").count(), 1, "one total on {template}: {left}");
            assert!(nothing.contains("Nothing paid yet") && nothing.contains("LEFT TO PAY") && !nothing.contains("advance"), "{nothing}");
            assert!(paid_up.contains("PAID IN FULL") && paid_up.contains("Paid later") && paid_up.contains("UPI ref 4123 4567 8901") && !paid_up.contains("LEFT"), "{paid_up}");
            let back = says(&returned);
            assert!(back.contains("NOTHING LEFT") && !back.contains("PAID IN FULL"), "{back}");
            assert!(!plain.contains("PAID IN FULL") && !plain.contains("LEFT") && plain.contains("Paid by Cash"), "{plain}");
        }
        if let Ok(dir) = std::env::var("DOCS_SAMPLE_DIR") {
            let narrow = InvoiceData { width: "58".into(), ..bill.clone() };
            for (name, doc, dpi) in [("part-paid-a4", PrintDoc::InvoiceA4(&bill), 100.0), ("part-paid-80", PrintDoc::Receipt(&bill), 203.2), ("part-paid-58", PrintDoc::Receipt(&narrow), 203.2), ("part-paid-full", PrintDoc::Receipt(&full), 203.2), ("part-paid-returned-58", PrintDoc::Receipt(&returned), 203.2)] {
                std::fs::write(format!("{dir}/{name}.png"), &r.pngs(doc, dpi).unwrap()[0]).unwrap();
            }
        }
    }

    /// A stitching slip's two copies part (the user, 2026-11-26): each is its own page with a
    /// cut after it. Both name the customer and say the total, what was paid and when, and
    /// what is left (2026-12-20: the shop keeps the tailor copy in its stitching book).
    #[test]
    fn both_copies_of_a_slip_say_what_is_owed() {
        let r = Renderer::new();
        let req = retail_domain::upi::UpiRequest {
            upi_id: "demosilks@sbi".into(),
            payee_name: "Demo Silks".into(),
            amount: retail_domain::Paise(35_000),
            note: "Stitching TO/2026-27/0004".into(),
            reference: "TO/2026-27/0004".into(),
            merchant_code: String::new(),
        };
        let slip = SlipData {
            shop_name: "Demo Tailors".into(),
            number: "TO/2026-27/0004".into(),
            booked: "26 Nov 2026".into(),
            customer_name: "Priya Rao".into(),
            customer_phone: "9845077665".into(),
            trial: "Tue 1 Dec 2026".into(),
            due: "Thu 3 Dec 2026".into(),
            jobs: vec![
                SlipJob {
                    job_type: "Blouse".into(),
                    description: "Silk, princess cut".into(),
                    fabric: "Customer's own cloth".into(),
                    measurements: [("Bust", "34"), ("Waist", "30"), ("Shoulder", "14 1/2"), ("Sleeve Length", "10"), ("Front Neck", "7")].map(|(a, b)| (a.to_string(), b.to_string())).to_vec(),
                    instructions: "Deep back neck".into(),
                    charge: "₹550".into(),
                },
                SlipJob { job_type: "Saree Fall and Pico".into(), fabric: "Cloth from our shop".into(), charge: "₹150".into(), ..Default::default() },
            ],
            money: Some(MoneyBox { total: "₹700".into(), paid: vec![paid("Advance paid", "₹350", &["26 Nov 2026 · Cash ₹200", "28 Nov 2026 · UPI ₹150"])], left: "₹350".into(), ..Default::default() }),
            width: "80".into(),
            upi: Some(UpiQr::new(&req, false).unwrap()),
        };
        let none = SlipData { money: Some(MoneyBox { total: "₹12,500".into(), left: "₹12,500".into(), ..Default::default() }), customer_name: "Venkataramana Subrahmanya Bhat".into(), upi: None, ..slip.clone() };
        let full = SlipData { money: Some(MoneyBox { total: "₹700".into(), paid: vec![paid("Advance paid", "₹700", &["26 Nov 2026 · Cash"])], left: String::new(), ..Default::default() }), upi: None, ..slip.clone() };
        let free = SlipData { money: None, upi: None, ..slip.clone() };
        let pages = |d: &SlipData| -> Vec<String> { text_of(&r, "slip.typ", serde_json::to_string(d).unwrap()).split('\u{c}').map(String::from).collect() };
        let both = pages(&slip);
        assert_eq!(both.len(), 2, "customer copy and tailor copy");
        for copy in &both {
            for word in ["Priya Rao", "9845077665", "Thu 3 Dec 2026", "Total", "₹700", "Advance paid", "26 Nov 2026 · Cash ₹200", "28 Nov 2026 · UPI ₹150", "₹350", "Shoulder", "14 1/2", "Deep back neck"] {
                assert!(copy.contains(word), "{word} is not on the copy: {copy}");
            }
        }
        assert!(both[0].contains("LEFT TO PAY") && both[0].contains("bring this slip"));
        assert!(both[1].contains("TO COLLECT") && !both[1].contains("bring this slip"));
        assert!(pages(&none).iter().all(|c| c.contains("No advance paid") && c.contains("₹12,500")));
        assert!(pages(&full).iter().all(|c| c.contains("PAID IN FULL") && !c.contains("TO COLLECT") && !c.contains("LEFT TO PAY")));
        assert!(pages(&free).iter().all(|c| !c.contains("Total") && !c.contains("PAID")), "nothing about money on work that is not charged");
        let job = r.escpos(PrintDoc::Slip(&slip), 72.0).unwrap();
        assert_eq!(job.windows(2).filter(|w| w == &[0x1D, 0x56]).count(), 2, "a cut after each copy");
        if let Ok(dir) = std::env::var("DOCS_SAMPLE_DIR") {
            let narrow = SlipData { width: "58".into(), ..slip.clone() };
            let narrow_none = SlipData { width: "58".into(), ..none.clone() };
            for (name, d) in [("slip", &slip), ("slip-none", &none), ("slip-full", &full), ("slip-free", &free), ("slip-58", &narrow), ("slip-none-58", &narrow_none)] {
                for (i, png) in r.pngs(PrintDoc::Slip(d), 203.2).unwrap().iter().enumerate() {
                    std::fs::write(format!("{dir}/{name}-{}.png", ["customer", "tailor"][i]), png).unwrap();
                }
            }
        }
    }

    /// A receipt as printer dots (ESC/POS) is the print line wide, and reads back to the same
    /// receipt the PDF shows; a page picture is a PNG. `DOCS_SAMPLE_DIR` keeps the dots as a
    /// picture to look at.
    #[test]
    fn receipts_go_to_thermal_printers_as_dots() {
        let r = Renderer::new();
        let bill = InvoiceData {
            shop_name: "Demo Silks".into(),
            title: "Tax invoice".into(),
            number: "INV/2026-27/0042".into(),
            customer_name: "Walk-in customer".into(),
            lines: vec![InvoiceLine { no: "1".into(), description: "Cotton kurti".into(), qty: "1".into(), amount: "₹1,499.00".into(), ..Default::default() }],
            total: "₹1,499".into(),
            payments: vec!["Paid by Cash ₹1,499.00".into()],
            width: "80".into(),
            bill_bars: code128_bars("26270042").unwrap(),
            footer: "Thank you".into(),
            ..Default::default()
        };
        for (width, mm, dots) in [("80", 72.0, 576), ("58", 48.0, 384)] {
            let b = InvoiceData { width: width.into(), ..bill.clone() };
            let job = r.escpos(PrintDoc::Receipt(&b), mm).unwrap();
            let (page, cut) = escpos::decode(&job).unwrap();
            assert!(cut);
            assert_eq!(page.width, dots);
            let black = page.bits.iter().map(|b| b.count_ones() as usize).sum::<usize>();
            assert!(page.height > 300 && black > 2_000, "{} rows, {black} dots", page.height);
            if let Ok(dir) = std::env::var("DOCS_SAMPLE_DIR") {
                let mut img = image::GrayImage::new(page.width, page.height);
                for y in 0..page.height {
                    for x in 0..page.width {
                        let on = page.bits[(y * page.width / 8 + x / 8) as usize] & (0x80 >> (x % 8)) != 0;
                        img.put_pixel(x, y, image::Luma([if on { 0 } else { 255 }]));
                    }
                }
                img.save(format!("{dir}/escpos-receipt-{width}.png")).unwrap();
                std::fs::write(format!("{dir}/escpos-receipt-{width}.bin"), &job).unwrap();
            }
        }
        let pngs = r.pngs(PrintDoc::InvoiceA4(&bill), 150.0).unwrap();
        assert!(!pngs.is_empty() && pngs[0].starts_with(b"\x89PNG"));
    }

    #[test]
    fn renders_all_documents() {
        let r = Renderer::new();
        let data = InvoiceData {
            shop_name: "Demo Silks".into(),
            title: "Tax invoice".into(),
            number: "INV/2026-27/0001".into(),
            date: "18 Nov 2026".into(),
            customer_name: "Lakshmi Rao".into(),
            place_of_supply: "Karnataka (29)".into(),
            lines: vec![InvoiceLine { no: "1".into(), description: "Mysore silk saree · Maroon".into(), hsn: "5007".into(), qty: "1".into(), price: "₹7,900".into(), discount: "".into(), rate: "5%".into(), amount: "₹7,900.00".into() }],
            tax_rows: vec![TaxRow { rate: "5%".into(), taxable: "₹7,523.81".into(), cgst: "₹188.10".into(), sgst: "₹188.09".into(), igst: "".into() }],
            totals: vec![("Value before GST".into(), "₹7,523.81".into())],
            total: "₹7,900".into(),
            amount_words: amount_in_words(790_000),
            payments: vec!["Paid by UPI ₹7,900.00".into()],
            policy: "Return by 25 Nov 2026 · Exchange by 18 Dec 2026".into(),
            bill_bars: code128_bars("INV/2026-27/0001").unwrap(),
            width: "80".into(),
            ..Default::default()
        };
        let a4 = r.invoice_a4(&data).unwrap();
        assert!(a4.starts_with(b"%PDF"));
        for width in ["58", "80"] {
            let note = NoteData { shop_name: "Demo Silks".into(), title: "Owner's recovery code".into(), big: "K7QM-4PXR-9TWD".into(), lines: vec!["For Ramesh".into(), "Made on 22 Nov 2026".into()], footer: "Keep at home.".into(), width: width.into(), ..Default::default() };
            assert!(r.pdf(PrintDoc::Note(&note)).unwrap().starts_with(b"%PDF"));
            let key = "AGE-SECRET-KEY-PQ-1XX76JRALNLXDMEW0CRK45QMCCH4X06SE84UN3VPM33W6HWDX0H3SK3ZQFR";
            let qr = qr::QrMatrix::encode(key).unwrap().svg();
            let slip = NoteData { shop_name: "Demo Silks".into(), title: "Backup recovery key".into(), qr, code: vec!["AGE-SECRET-KEY-PQ-1".into(), "XX76J RALNL XDMEW 0CRK4".into()], lines: vec!["Made on 13 Dec 2026".into()], footer: "Keep at home.".into(), width: width.into(), ..Default::default() };
            assert!(r.pdf(PrintDoc::Note(&slip)).unwrap().starts_with(b"%PDF"));
        }
        assert!(r.receipt(&data).unwrap().starts_with(b"%PDF"));
        // Receipts and slips are exactly the printer's print line (72 mm on 80 mm paper, 48 mm
        // on 58 mm paper), so nothing is cut off at actual size or shrunk to fit.
        for (paper, line_mm) in [("80", 72.0), ("58", 48.0)] {
            let receipt = serde_json::to_string(&InvoiceData { width: paper.into(), ..data.clone() }).unwrap();
            let slip = serde_json::to_string(&SlipData { width: paper.into(), ..Default::default() }).unwrap();
            for (template, json) in [("receipt.typ", receipt), ("slip.typ", slip)] {
                let w = r.layout(template, json).unwrap().pages()[0].frame.width().to_mm();
                assert!((w - line_mm).abs() < 0.01, "{template} on {paper} mm paper is {w} mm wide");
            }
        }
        // A cancelled bill prints with its cancellation line, on both layouts.
        let cancelled = InvoiceData { cancelled: "Cancelled on 18 Nov 2026 at 15:42".into(), policy: String::new(), bill_bars: String::new(), ..data.clone() };
        let c_a4 = r.invoice_a4(&cancelled).unwrap();
        let c_receipt = r.receipt(&InvoiceData { width: "58".into(), ..cancelled }).unwrap();
        assert!(c_a4.starts_with(b"%PDF") && c_receipt.starts_with(b"%PDF"));
        // For visual review: RETAIL_DOCS_DUMP=<folder> cargo test -p retail_docs
        if let Some(dir) = std::env::var_os("RETAIL_DOCS_DUMP") {
            let dir = std::path::PathBuf::from(dir);
            for (name, pdf) in [("invoice.pdf", &a4), ("cancelled-invoice.pdf", &c_a4), ("cancelled-receipt.pdf", &c_receipt)] {
                std::fs::write(dir.join(name), pdf).unwrap();
            }
        }
        let slip = SlipData {
            shop_name: "Demo Silks".into(),
            number: "TO/2026-27/0001".into(),
            customer_name: "Lakshmi".into(),
            due: "21 Nov 2026".into(),
            jobs: vec![SlipJob { job_type: "Blouse".into(), measurements: vec![("Bust".into(), "34".into()), ("Waist".into(), "30".into())], charge: "₹650".into(), ..Default::default() }],
            width: "80".into(),
            ..Default::default()
        };
        assert!(r.tailoring_slip(&slip).unwrap().starts_with(b"%PDF"));
        // Price tags (PRD §7.3): a QR tag on the shop's 50.8 × 27.4 mm roll, two across and
        // upside down, and a barcode tag; the picture is the same layout as the print.
        use retail_domain::tags::{TagCode, TagLayout};
        let tag = Tag { shop_name: "Demo Silks".into(), brand: "Biba".into(), name: "Cotton Kurti".into(), detail: "M · Teal".into(), price: "₹949".into(), mrp: "MRP ₹1,199".into(), code: "200000000017".into(), ..Default::default() };
        let qr_layout = TagLayout { width: 508, height: 274, qr: 180, ..Default::default() };
        let qr_tag = tag.clone().with_code(&qr_layout).unwrap();
        assert!(qr_tag.qr.starts_with("<svg") && qr_tag.bars.is_empty());
        let two = TagLayout { across: 2, gap: 30, upside_down: true, nudge_x: -10, ..qr_layout };
        let bar_layout = TagLayout { code: TagCode::Barcode, ..TagLayout::default() };
        let bar_tag = tag.clone().with_code(&bar_layout).unwrap();
        assert!(bar_tag.qr.is_empty() && !bar_tag.bars.is_empty());
        let qr_pdf = r.tags(&TagSheet::new(&qr_layout, vec![qr_tag.clone(); 2])).unwrap();
        let two_pdf = r.tags(&TagSheet::new(&two, vec![qr_tag.clone(); 3])).unwrap();
        let bar_pdf = r.tags(&TagSheet::new(&bar_layout, vec![bar_tag])).unwrap();
        assert!(qr_pdf.starts_with(b"%PDF") && two_pdf.starts_with(b"%PDF") && bar_pdf.starts_with(b"%PDF"));
        // Other details chosen in the design print on a line of their own, beside a QR code
        // and above a barcode (the user, 2026-11-26).
        let with_extra = Tag { extra: "Menswear · Cotton".into(), ..qr_tag.clone() };
        assert!(r.tags(&TagSheet::new(&qr_layout, vec![with_extra])).unwrap().starts_with(b"%PDF"));
        let bar_extra = Tag { extra: "Menswear · Cotton".into(), ..tag.clone() }.with_code(&bar_layout).unwrap();
        assert!(r.tags(&TagSheet::new(&bar_layout, vec![bar_extra])).unwrap().starts_with(b"%PDF"));
        // Three tags two across make two rows, so two pages.
        assert_eq!(r.layout("tags.typ", serde_json::to_string(&TagSheet::new(&two, vec![qr_tag.clone(); 3])).unwrap()).unwrap().pages().len(), 2);
        let pic = r.tags_picture(&TagSheet::new(&two, vec![qr_tag.clone(); 2]), 8.0).unwrap();
        // Two 50.8 mm labels and a 3 mm gap at 8 px/mm, 27.4 mm tall.
        assert!((pic.width as i64 - 836).abs() <= 2 && (pic.height as i64 - 219).abs() <= 2, "{}x{}", pic.width, pic.height);
        assert_eq!(pic.rgba.len(), (pic.width * pic.height * 4) as usize);
        assert!(pic.rgba.chunks(4).any(|p| p[0] < 40), "the picture has dark marks");
        // For a label printer as TSPL: one bitmap per row, the row's full width (two labels and
        // the gap: 104.6 mm), 8 dots per millimetre.
        let job = r.tspl(&TagSheet::new(&two, vec![qr_tag.clone(); 3]), tspl::Feed::Steps).unwrap();
        assert!(job.starts_with(b"SIZE 104.6 mm,30.8 mm\r\nGAP 0,0\r\n"), "{}", String::from_utf8_lossy(&job[..40]));
        let rows = tspl::decode(&job).unwrap();
        assert_eq!(rows.len(), 2);
        // Lined up on every sticker, the same pictures go with the sticker and its gap apart.
        let lined = r.tspl(&TagSheet::new(&two, vec![qr_tag.clone(); 3]), tspl::Feed::Gaps { learn: false }).unwrap();
        assert!(lined.starts_with(b"SIZE 104.6 mm,27.4 mm\r\nGAP 3.4 mm,0 mm\r\n"), "{}", String::from_utf8_lossy(&lined[..45]));
        assert_eq!(tspl::decode(&lined).unwrap(), rows);
        assert!(rows.iter().all(|b| b.width >= 832 && (b.height as i64 - 219).abs() <= 1 && b.bits.iter().any(|x| *x != 0)), "{}x{}", rows[0].width, rows[0].height);
        assert!(tag.clone().with_code(&TagLayout { code: TagCode::Barcode, ..TagLayout::default() }).is_ok());
        assert!(Tag { code: "कोड".into(), ..tag }.with_code(&bar_layout).is_err());
        let row = |l: &str, v: &str, strong: bool| SummaryRow { label: l.into(), value: v.into(), strong };
        let year = AnnualSummary {
            shop_name: "Demo Silks".into(),
            title: "Business summary 2026-27".into(),
            period: "1 Apr 2026 to 19 Nov 2026".into(),
            generated: "Made on 19 Nov 2026".into(),
            check: "Books balance. Stock matches the accounts.".into(),
            left: (0..3)
                .map(|i| SummarySection { title: format!("Section {i}"), note: "Before GST".into(), rows: (0..8).map(|j| row(&format!("Line {j}"), "₹1,23,456.00", j == 7)).collect() })
                .collect(),
            right: (0..3)
                .map(|i| SummarySection { title: format!("Section {i}"), note: String::new(), rows: (0..12).map(|j| row(&format!("Line {j}"), "₹1,23,456.00", j == 11)).collect() })
                .collect(),
            ..Default::default()
        };
        let annual = r.annual_summary(&year).unwrap();
        assert!(annual.starts_with(b"%PDF"));
        let st = StatementData {
            shop_name: "Demo Silks".into(),
            title: "Statement of account".into(),
            party_name: "Asha".into(),
            charged_label: "Billed".into(),
            paid_label: "Paid".into(),
            opening_label: "Owed before".into(),
            opening: "₹0.00".into(),
            rows: (0..60)
                .map(|i| StatementRow { date: "19 Nov 2026".into(), what: format!("Bill INV/2026-27/{i:04}"), detail: "upi".into(), charged: "₹949.00".into(), paid: "₹500.00".into(), balance: "₹449.00".into() })
                .collect(),
            closing_text: "Asha owes ₹26,940.00".into(),
            ..Default::default()
        };
        let statement = r.statement(&st).unwrap();
        assert!(statement.starts_with(b"%PDF"));
        // A report long enough to run over several pages, with group headings and totals.
        let col = |label: &str, right: bool, wide: bool| ReportColumn { label: label.into(), right, wide };
        let mut rows = Vec::new();
        for g in ["Menswear", "Sarees", "Womenswear"] {
            rows.push(ReportRow { cells: vec![g.into()], style: "group".into(), sub: String::new() });
            rows.extend((0..40).map(|i| ReportRow { cells: vec![format!("Cotton kurti {i}"), "M · Teal".into(), format!("KUR-{i:03}"), "3".into(), "₹520.00".into(), "₹1,560.00".into()], style: String::new(), sub: if i % 7 == 0 { "Bought on KSW/1187 · last sold 12 Oct 2026, a longer second line that has to wrap inside the item column".into() } else { String::new() } }));
            rows.push(ReportRow { cells: vec![format!("{g} total"), "40 items".into(), String::new(), "120".into(), String::new(), "₹62,400.00".into()], style: "total".into(), sub: String::new() });
        }
        let report = ReportDoc {
            shop_name: "Demo Silks".into(),
            shop_gstin: "29AAAAA0000A1ZY".into(),
            title: "Stock valuation".into(),
            period: "As of 31 Mar 2026".into(),
            generated: "Made by Local Retail on 19 Nov 2026 at 15:42".into(),
            summary: "120 items, ₹1,87,200.00 at cost. Matches the stock value in the books.".into(),
            figures: vec![ReportFigure { label: "Stock at cost".into(), value: "₹1,87,200".into(), note: "120 items".into() }, ReportFigure { label: "Items".into(), value: "120".into(), note: String::new() }],
            columns: vec![col("Item", false, true), col("Size and colour", false, false), col("Code", false, false), col("Quantity", true, false), col("Average cost", true, false), col("Value at cost", true, false)],
            rows,
            note: "Valued at weighted-average cost, before GST.".into(),
        };
        let report_pdf = r.report(&report).unwrap();
        assert!(report_pdf.starts_with(b"%PDF"));
        let pages = r.layout("report.typ", serde_json::to_string(&report).unwrap()).unwrap().pages().len();
        assert!(pages >= 3, "123 lines run over several pages, got {pages}");
        // A report with nothing in it still prints its title, period, and summary.
        let empty = ReportDoc { rows: vec![], figures: vec![], summary: "No returns or cancellations today.".into(), ..report.clone() };
        assert!(r.report(&empty).unwrap().starts_with(b"%PDF"));
        if let Ok(dir) = std::env::var("DOCS_SAMPLE_DIR") {
            std::fs::write(format!("{dir}/invoice.pdf"), &a4).unwrap();
            std::fs::write(format!("{dir}/receipt.pdf"), r.receipt(&data).unwrap()).unwrap();
            std::fs::write(format!("{dir}/slip.pdf"), r.tailoring_slip(&slip).unwrap()).unwrap();
            std::fs::write(format!("{dir}/tags.pdf"), &qr_pdf).unwrap();
            std::fs::write(format!("{dir}/tags-two-across.pdf"), &two_pdf).unwrap();
            std::fs::write(format!("{dir}/tags-barcode.pdf"), &bar_pdf).unwrap();
            std::fs::write(format!("{dir}/annual.pdf"), &annual).unwrap();
            std::fs::write(format!("{dir}/statement.pdf"), &statement).unwrap();
            std::fs::write(format!("{dir}/report.pdf"), &report_pdf).unwrap();
        }
    }
}
