//! GST return files for the accountant (PRD §19.2): every section adds up to the GST, HSN,
//! and input GST reports on screen, and the files use the GST offline tool's columns.

use retail_domain::accounting::PaymentMode;
use retail_domain::gst::validate_gstin;
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::{fmt_date, today};
use retail_store::gst_export::{GstReturn, TaxTotals, month_range};
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft, PurchaseReturnLine};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}

/// A valid GSTIN for a state: the first 14 characters plus the right check character.
fn gstin(state: &str, pan: &str) -> String {
    let base = format!("{state}{pan}1Z");
    "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ".chars().map(|c| format!("{base}{c}")).find(|g| validate_gstin(g).is_ok()).unwrap()
}

fn product(s: &mut Store, owner: &User, name: &str, kind: ProductKind, hsn: &str, price: i64) -> i64 {
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                sub_item: String::new(),
                item: name.into(), model: String::new(),
                brand: String::new(),
                department: String::new(),
                category: String::new(),
                kind,
                hsn: hsn.into(),
                unit: if kind == ProductKind::Fabric { "MTR".into() } else { "PCS".into() },
                reorder_level: 0,
                attributes: vec![],
                variants: vec![VariantInput { size: "Free".into(), color: "Red".into(), price: rs(price), mrp: rs(price), ..Default::default() }],
            },
        )
        .unwrap();
    s.product_variants(pid).unwrap()[0].variant_id
}

struct Shop {
    s: Store,
    owner: User,
    kurti: i64,
    saree: i64,
    fabric: i64,
    local_vendor: i64,
}

fn shop(prefix: &str) -> Shop {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup {
            name: "Lakshmi Silks".into(),
            gst_registered: true,
            gstin: "29AAAAA0000A1ZY".into(),
            state_code: "29".into(),
            owner_name: "O".into(),
            owner_pin: "4826".into(),
            invoice_prefix: prefix.into(),
            ..Default::default()
        })
        .unwrap();
    let kurti = product(&mut s, &owner, "Cotton Kurti", ProductKind::Garment, "620444", 949);
    let saree = product(&mut s, &owner, "Kanchipuram bridal saree", ProductKind::Saree, "500720", 1_20_000);
    let fabric = product(&mut s, &owner, "Cotton running fabric", ProductKind::Fabric, "520812", 180);

    // A local vendor bill with two GST rates, and an inter-state vendor with no GSTIN.
    let local_vendor = s.save_vendor(&owner, None, &VendorInput { name: "METRO APPAREL".into(), state_code: "29".into(), gstin: gstin("29", "BBBBB0000B"), ..Default::default() }).unwrap();
    let far_vendor = s.save_vendor(&owner, None, &VendorInput { name: "KANCHI WEAVERS".into(), state_code: "33".into(), ..Default::default() }).unwrap();
    let line = |variant_id, qty, rate, gst| PurchaseLineDraft { variant_id, qty: Qty::units(qty), rate: rs(rate), discount_bps: 0, gst_rate_bps: gst, ..Default::default() };
    for (vendor, no, lines) in [
        (local_vendor, "MA-2611-014", vec![line(kurti, 20, 520, 500), line(fabric, 50, 90, 500), line(kurti, 2, 2_800, 1_800)]),
        (far_vendor, "KW/1187", vec![line(saree, 2, 80_000, 500)]),
    ] {
        let draft = PurchaseDraft { vendor_id: vendor, supplier_bill_no: no.into(), bill_date: today(), received_date: today(), bill_discount: Default::default(), round_off: Paise::ZERO, notes: String::new(), lines };
        let bill = s.save_purchase_draft(&owner, None, &draft).unwrap();
        s.post_purchase(&owner, bill, &[]).unwrap();
    }
    Shop { s, owner, kurti, saree, fabric, local_vendor }
}

/// One bill; returns the bill id.
fn sell(sh: &mut Shop, lines: &[(Option<i64>, Qty)], customer: Option<CartCustomer>) -> i64 {
    let lines = lines
        .iter()
        .map(|(vid, qty)| match vid {
            Some(vid) => {
                let v = sh.s.variant(*vid).unwrap();
                CartLine { variant_id: Some(*vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: qty.0, discount: CartDiscount::None, rate_override_bps: None }
            }
            None => CartLine { variant_id: None, description: "Blouse stitching".into(), hsn: "998821".into(), is_service: true, unit_price: rs(450).0, qty: qty.0, discount: CartDiscount::None, rate_override_bps: None },
        })
        .collect();
    let cart = Cart { lines, customer, ..Default::default() };
    let total = sh.s.preview_sale(&cart).unwrap().totals.grand_total;
    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    sh.s.finalize_sale(&sh.owner, &cart, &co).unwrap().invoice_id
}

fn give_back(sh: &mut Shop, invoice_id: i64, line: usize, qty: Qty) {
    let line_id = sh.s.return_info(invoice_id).unwrap().lines[line].line_id;
    let req = ReturnRequest {
        invoice_id,
        lines: vec![(line_id, qty)],
        reason: "Colour not liked".into(),
        destination: Destination::Available,
        settlement: Settlement::Refund(PaymentMode::Cash),
        client_key: new_client_key(),
        late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
    };
    sh.s.post_return(&sh.owner, &req).unwrap();
}

fn customer(name: &str, gstin: &str, state: &str) -> Option<CartCustomer> {
    Some(CartCustomer { id: None, name: name.into(), phone: String::new(), gstin: gstin.into(), state_code: state.into() })
}

fn totals(rows: impl IntoIterator<Item = (Paise, Paise, Paise, Paise)>) -> TaxTotals {
    let mut t = TaxTotals::default();
    for (taxable, cgst, sgst, igst) in rows {
        t.taxable += taxable;
        t.cgst += cgst;
        t.sgst += sgst;
        t.igst += igst;
    }
    t
}

/// A busy month: B2B bills in and out of the state, counter sales with stitching, metres of
/// fabric, a ₹1.2 lakh saree to a buyer from Tamil Nadu, returns against each kind, a
/// cancelled bill, and goods sent back to a vendor.
fn busy_month() -> (Shop, GstReturn, String, String) {
    let mut sh = shop("INV");
    let (kurti, saree, fabric) = (sh.kurti, sh.saree, sh.fabric);
    let local_b2b = gstin("29", "CCCCC1111C");
    let far_b2b = gstin("27", "DDDDD2222D");

    let b2b_local = sell(&mut sh, &[(Some(kurti), Qty::units(3))], customer("Sri Boutique", &local_b2b, "29"));
    sell(&mut sh, &[(Some(kurti), Qty::units(2)), (Some(fabric), Qty::units(4))], customer("Pune Fashions", &far_b2b, "27"));
    let counter = sell(&mut sh, &[(Some(kurti), Qty::units(2)), (None, Qty::ONE)], None);
    sell(&mut sh, &[(Some(fabric), Qty::parse("2.5").unwrap())], None);
    let big = sell(&mut sh, &[(Some(saree), Qty::ONE)], customer("Meenakshi", "", "33"));
    let mistake = sell(&mut sh, &[(Some(kurti), Qty::ONE)], None);
    let ok = OwnerOverride { owner: sh.owner.clone(), reason: "Wrong colour scanned".into() };
    let owner = sh.owner.clone();
    sh.s.cancel_bill(&owner, mistake, &ok).unwrap();

    give_back(&mut sh, b2b_local, 0, Qty::ONE);
    give_back(&mut sh, counter, 0, Qty::ONE);
    give_back(&mut sh, big, 0, Qty::ONE);

    let back = PurchaseReturnLine { variant_id: kurti, qty: Qty::units(2), rate: rs(520), gst_rate_bps: 500 };
    let vendor = sh.local_vendor;
    sh.s.post_purchase_return(&owner, vendor, &[back], "Stitching came apart", None).unwrap();
    healthy(&sh.s);

    let (from, to) = month_range(today().year(), today().month());
    let g = sh.s.gst_return(from, to).unwrap();
    (sh, g, local_b2b, far_b2b)
}

#[test]
fn every_section_adds_up_to_the_reports_on_screen() {
    let (sh, g, _, _) = busy_month();
    let (from, to) = (g.from, g.to);
    assert!(g.matches_reports, "warnings: {:?}", g.warnings);

    // Sales less credit notes = Reports → GST, rate by rate and in total.
    let report = totals(sh.s.gst_summary(from, to).unwrap().into_iter().map(|r| (r.taxable, r.cgst, r.sgst, r.igst)));
    assert_eq!(g.sales_totals(), report);
    assert!(report.igst.0 > 0 && report.cgst.0 > 0, "both kinds of tax in this month");
    for rate in sh.s.gst_summary(from, to).unwrap() {
        let mine: Paise = g.b2b.iter().chain(&g.b2cl).filter(|d| d.rate_bps == rate.rate_bps).map(|d| d.taxable).sum::<Paise>()
            + g.b2cs.iter().filter(|r| r.rate_bps == rate.rate_bps).map(|r| r.taxable).sum::<Paise>()
            - g.cdnr.iter().chain(&g.cdnur).filter(|d| d.rate_bps == rate.rate_bps).map(|d| d.taxable).sum::<Paise>();
        assert_eq!(mine, rate.taxable, "value before GST at {} bps", rate.rate_bps);
    }

    // Both HSN tabs together = Reports → HSN, code by code (goods quantities too).
    let hsn = sh.s.hsn_summary(from, to).unwrap();
    assert_eq!(g.hsn_totals(), totals(hsn.iter().map(|r| (r.taxable, r.cgst, r.sgst, r.igst))));
    for r in &hsn {
        let mine: Vec<_> = g.hsn_b2b.iter().chain(&g.hsn_b2c).filter(|h| h.hsn == r.hsn && h.rate_bps == r.rate_bps).collect();
        assert_eq!(mine.iter().map(|h| h.taxable).sum::<Paise>(), r.taxable, "HSN {}", r.hsn);
        if r.hsn != "998821" {
            assert_eq!(Qty(mine.iter().map(|h| h.qty.0).sum()), r.qty, "HSN {} quantity", r.hsn);
        }
    }

    // Vendor bills less debit notes = the input GST figure.
    let (in_taxable, in_tax) = sh.s.purchase_gst(from, to).unwrap();
    assert_eq!(g.input_totals().taxable, in_taxable);
    assert_eq!(g.input_totals().tax(), in_tax);
}

#[test]
fn bills_and_notes_go_in_the_right_sections() {
    let (_sh, g, local_b2b, far_b2b) = busy_month();
    let shop_state = "29";

    // B2B: one row per bill and rate, with the buyer's GSTIN and place of supply.
    assert_eq!(GstReturn::count(&g.b2b), 2);
    let local = g.b2b.iter().find(|d| d.gstin == local_b2b).unwrap();
    assert_eq!((local.place.as_str(), local.igst), (shop_state, Paise::ZERO));
    assert!(local.cgst.0 > 0 && local.cgst + local.sgst == local.tax());
    let far: Vec<_> = g.b2b.iter().filter(|d| d.gstin == far_b2b).collect();
    assert_eq!(far.len(), 1, "kurti and fabric are both 5%, so one rate row");
    assert_eq!(far[0].place, "27");
    assert!(far[0].igst.0 > 0 && far[0].cgst.is_zero());
    assert!(far[0].value > far[0].taxable, "invoice value includes GST");

    // The return against a B2B bill is a credit note for that buyer.
    assert_eq!(g.cdnr.len(), 1);
    assert_eq!(g.cdnr[0].gstin, local_b2b);
    assert!(g.cdnr[0].number != local.number);

    // The ₹1.2 lakh saree to Tamil Nadu is B2C large, and its return goes in cdnur.
    assert_eq!(g.b2cl.len(), 1);
    assert_eq!(g.b2cl[0].place, "33");
    assert!(g.b2cl[0].igst.0 > 0);
    assert_eq!(g.cdnur.len(), 1);
    assert_eq!(g.cdnur[0].taxable, g.b2cl[0].taxable, "the whole saree came back");

    // Counter sales: one row per place and rate, after the kurti that came back.
    assert!(g.b2cs.iter().all(|r| r.place == shop_state));
    assert!(g.b2cs.iter().all(|r| r.taxable.0 > 0));

    // HSN: stitching is a service with no quantity; fabric is in metres.
    let stitching = g.hsn_b2c.iter().find(|h| h.hsn == "998821").unwrap();
    assert_eq!((stitching.uqc.as_str(), stitching.qty), ("NA", Qty::ZERO));
    let fabric = g.hsn_b2c.iter().find(|h| h.hsn == "520812").unwrap();
    assert_eq!((fabric.uqc.as_str(), fabric.qty), ("MTR-METERS", Qty::parse("2.5").unwrap()));
    let b2b_fabric = g.hsn_b2b.iter().find(|h| h.hsn == "520812").unwrap();
    assert_eq!(b2b_fabric.qty, Qty::units(4));
    let b2b_kurti = g.hsn_b2b.iter().find(|h| h.hsn == "620444").unwrap();
    assert_eq!((b2b_kurti.uqc.as_str(), b2b_kurti.qty), ("PCS-PIECES", Qty::units(4)), "3 + 2 sold to businesses, 1 returned");
    assert!(g.hsn_b2c.iter().all(|h| h.hsn != "500720"), "the saree was sold and returned, so its row is left out");

    // Documents issued: all six bills, one cancelled, and three credit notes.
    let bills = g.docs.iter().find(|d| d.kind == "Bills").unwrap();
    assert_eq!((bills.issued, bills.cancelled), (6, 1));
    assert_eq!(g.docs.iter().find(|d| d.kind == "Credit notes").unwrap().issued, 3);

    // Purchases: one row per vendor bill and rate, the debit note negative.
    let metro: Vec<_> = g.purchases.iter().filter(|p| p.kind == "Invoice" && p.party == "METRO APPAREL").collect();
    assert_eq!(metro.len(), 2, "5% and 18% on one bill");
    assert!(metro.iter().all(|p| !p.gstin.is_empty() && p.igst.is_zero() && p.value == metro[0].value));
    let kanchi = g.purchases.iter().find(|p| p.party == "KANCHI WEAVERS").unwrap();
    assert!(kanchi.igst.0 > 0 && kanchi.gstin.is_empty());
    let debit = g.purchases.iter().find(|p| p.kind == "Debit note").unwrap();
    assert_eq!(debit.taxable, -rs(1_040));
    assert!(debit.value.is_negative() && debit.cgst.is_negative());

    // The vendor with no GSTIN is flagged; nothing else is.
    assert_eq!(g.warnings.len(), 1, "{:?}", g.warnings);
    assert!(g.warnings[0].contains("no vendor GSTIN"));
}

#[test]
fn files_use_the_offline_tool_columns() {
    let (_sh, g, local_b2b, _) = busy_month();
    let files = g.files(today());
    let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["Read me.txt", "b2b.csv", "b2cl.csv", "b2cs.csv", "cdnr.csv", "cdnur.csv", "hsn(b2b).csv", "hsn(b2c).csv", "docs.csv", "purchases.csv"]);
    let file = |n: &str| files.iter().find(|(name, _)| name == n).map(|(_, c)| c.as_str()).unwrap();
    // GST_SAMPLE_DIR=<folder> keeps a copy of the files for a person to look at.
    if let Ok(dir) = std::env::var("GST_SAMPLE_DIR") {
        for (name, text) in &files {
            std::fs::write(std::path::Path::new(&dir).join(name), text).unwrap();
        }
    }

    let b2b = file("b2b.csv");
    assert!(b2b.starts_with("GSTIN/UIN of Recipient,Receiver Name,Invoice Number,Invoice date,Invoice Value,Place Of Supply,Reverse Charge,Applicable % of Tax Rate,Invoice Type,E-Commerce GSTIN,Rate,Taxable Value,Cess Amount\r\n"));
    let d = today();
    let date = format!("{:02}-{}-{}", d.day(), &d.month().to_string()[..3], d.year());
    let row = b2b.lines().find(|l| l.starts_with(&local_b2b)).unwrap();
    assert!(row.contains(&format!(",{date},")) && row.contains(",29-Karnataka,N,,Regular B2B,,5,"), "{row}");
    assert!(file("b2cs.csv").lines().nth(1).unwrap().starts_with("OE,29-Karnataka,,5,"));
    assert!(file("b2cl.csv").contains(",33-Tamil Nadu,,5,"));
    assert!(file("cdnr.csv").lines().nth(1).unwrap().contains(",C,29-Karnataka,N,Regular B2B,"));
    assert!(file("cdnur.csv").lines().nth(1).unwrap().starts_with("B2CL,"));
    assert!(file("hsn(b2c).csv").starts_with("HSN,Description,UQC,Total Quantity,Total Value,Rate,Taxable Value,Integrated Tax Amount,Central Tax Amount,State/UT Tax Amount,Cess Amount\r\n"));
    assert!(file("hsn(b2c).csv").contains("520812,,MTR-METERS,2.5,"));
    assert!(file("hsn(b2c).csv").contains("998821,,NA,0,"));
    assert!(file("docs.csv").contains("Invoices for outward supply,INV/"));
    assert!(file("docs.csv").contains(",6,1\r\n"));
    assert!(file("purchases.csv").contains(",Debit note,"));
    assert!(file("purchases.csv").contains(",-1040.00,"));
    // Plain numbers that spreadsheets can add, no rupee signs or grouping.
    for (name, text) in files.iter().filter(|(n, _)| n.ends_with(".csv")) {
        assert!(!text.contains('₹'), "{name}");
    }
    let read_me = file("Read me.txt");
    assert!(read_me.contains("Nothing has been filed"));
    assert!(read_me.contains("same as Reports -> GST"));
    assert!(read_me.contains("Please check"));
}

#[test]
fn a_quiet_month_and_a_shop_without_gst() {
    let (sh, _, _, _) = busy_month();
    // Last month: nothing happened, the files are headers only, and it still adds up.
    let (from, _) = month_range(today().year(), today().month());
    let before = from.previous_day().unwrap();
    let (f, t) = month_range(before.year(), before.month());
    let g = sh.s.gst_return(f, t).unwrap();
    assert!(g.matches_reports && g.warnings.is_empty(), "{:?}", g.warnings);
    assert!(g.b2b.is_empty() && g.b2cs.is_empty() && g.docs.is_empty() && g.purchases.is_empty());
    assert!(g.files(today()).iter().filter(|(n, _)| n.ends_with(".csv")).all(|(_, c)| c.lines().count() == 1));
    assert_eq!(fmt_date(g.from), fmt_date(f));

    let mut s = Store::open_in_memory().unwrap();
    s.create_company(&CompanySetup { name: "Small".into(), gst_registered: false, state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    let (f, t) = month_range(today().year(), today().month());
    let g = s.gst_return(f, t).unwrap();
    assert!(!g.gst_registered && g.warnings[0].contains("not registered"));
}

#[test]
fn long_bill_numbers_are_flagged() {
    let mut sh = shop("LAKSHMISILKS");
    let kurti = sh.kurti;
    sell(&mut sh, &[(Some(kurti), Qty::ONE)], None);
    let (f, t) = month_range(today().year(), today().month());
    let g = sh.s.gst_return(f, t).unwrap();
    assert!(g.matches_reports);
    assert!(g.warnings.iter().any(|w| w.contains("longer than 16 characters")), "{:?}", g.warnings);
}
