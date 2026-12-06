//! Selling price, margin, and the vendor's own codes on vendor bill lines (PRD §9.3a, B3): a
//! new selling price is kept with the draft and set on the item only when the bill is added
//! to stock, never above the MRP; the margin and the safe price are worked out for each line;
//! the vendor's code is remembered for that vendor when the bill goes in, and finds the item
//! on their next bill whatever its capitals, spaces, or dashes.

use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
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

struct Shop {
    s: Store,
    owner: User,
    metro: i64,
    kanchi: i64,
    m: i64,
    l: i64,
}

fn shop() -> Shop {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(
            &owner,
            &ProductInput {
                sub_item: String::new(),
                item: "Vest".into(),
                model: "8820".into(),
                brand: "Jockey".into(),
                kind: ProductKind::Garment,
                hsn: "610910".into(),
                unit: "PCS".into(),
                variants: vec![
                    VariantInput { size: "M".into(), price: rs(350), mrp: rs(399), ..Default::default() },
                    VariantInput { size: "L".into(), price: rs(350), mrp: rs(399), ..Default::default() },
                ],
                ..Default::default()
            },
        )
        .unwrap();
    let v = s.product_variants(pid).unwrap();
    let metro = s.save_vendor(&owner, None, &VendorInput { name: "METRO APPAREL".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let kanchi = s.save_vendor(&owner, None, &VendorInput { name: "Kanchi Traders".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    Shop { s, owner, metro, kanchi, m: v[0].variant_id, l: v[1].variant_id }
}

fn bill(vendor: i64, lines: Vec<PurchaseLineDraft>) -> PurchaseDraft {
    PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: "MA-7".into(),
        bill_date: retail_store::clock::today(),
        received_date: retail_store::clock::today(),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines,
    }
}

fn line(vid: i64, rate: i64, sell: i64, code: &str) -> PurchaseLineDraft {
    PurchaseLineDraft { variant_id: vid, qty: Qty::units(6), rate: rs(rate), gst_rate_bps: 500, sell_price: rs(sell), vendor_code: code.into(), ..Default::default() }
}

#[test]
fn a_new_selling_price_waits_for_the_bill_to_go_into_stock() {
    let Shop { mut s, owner, metro, m, l, .. } = shop();
    let id = s.save_purchase_draft(&owner, None, &bill(metro, vec![line(m, 250, 375, " JV-8820  M "), line(l, 250, 0, "")])).unwrap();
    let draft = s.purchase_draft(id).unwrap();
    assert_eq!(draft.lines[0].sell_price, rs(375));
    assert_eq!(draft.lines[0].vendor_code, "JV-8820 M", "kept with single spaces");
    assert_eq!(draft.lines[1].sell_price, Paise::ZERO);
    // A draft changes nothing on the item.
    assert_eq!(s.variant(m).unwrap().price, rs(350));
    s.post_purchase(&owner, id, &[]).unwrap();
    assert_eq!(s.variant(m).unwrap().price, rs(375), "the new price is set when the bill goes in");
    assert_eq!(s.variant(l).unwrap().price, rs(350), "no new price keeps the item's");
    healthy(&s);
}

#[test]
fn a_selling_price_above_the_mrp_raises_the_mrp_and_one_below_zero_is_refused() {
    let Shop { mut s, owner, metro, m, .. } = shop();
    // The MRP moves with a new price (the user, 2026-12-06): above it, it rises to it.
    let id = s.save_purchase_draft(&owner, None, &bill(metro, vec![line(m, 250, 450, "")])).unwrap();
    s.post_purchase(&owner, id, &[]).unwrap();
    let v = s.variant(m).unwrap();
    assert_eq!((v.price, v.mrp), (rs(450), rs(450)));
    let e = s.save_purchase_draft(&owner, None, &bill(metro, vec![line(m, 250, -5, "")])).unwrap_err().to_string();
    assert!(e.contains("above zero"), "{e}");
}

#[test]
fn each_line_shows_its_margin_and_the_safe_price() {
    let Shop { s, m, .. } = shop();
    // Buying at ₹250 and selling at ₹350 with GST: ₹333.33 before GST, a 25% margin.
    let at = s.bill_line_margin(m, rs(250), 0, 500, Paise::ZERO).unwrap();
    assert_eq!(at.cost, rs(250));
    assert_eq!(at.price, rs(350));
    assert_eq!(at.margin_bps, Some(2_500));
    assert!(!at.below_safe);
    // A 10% line discount lowers the cost; a new price is used when typed.
    let at = s.bill_line_margin(m, rs(250), 1_000, 500, rs(300)).unwrap();
    assert_eq!(at.cost, rs(225));
    assert_eq!(at.price, rs(300));
    // The safe price keeps the shop's minimum margin (10% at first) with GST on top.
    let low = s.bill_line_margin(m, rs(320), 0, 500, Paise::ZERO).unwrap();
    assert!(low.below_safe && low.safe_price > rs(350), "{low:?}");
    assert!(low.margin_bps.unwrap() < 1_000);
}

#[test]
fn the_vendors_code_is_remembered_for_that_vendor_when_the_bill_goes_in() {
    let Shop { mut s, owner, metro, kanchi, m, l } = shop();
    let id = s.save_purchase_draft(&owner, None, &bill(metro, vec![line(m, 250, 0, "JV-8820"), line(l, 250, 0, "JV-8820")])).unwrap();
    assert!(s.find_by_vendor_code(metro, "JV-8820").unwrap().is_empty(), "a draft remembers nothing yet");
    s.post_purchase(&owner, id, &[]).unwrap();
    for typed in ["JV-8820", "jv 8820", "JV8820"] {
        let found: Vec<i64> = s.find_by_vendor_code(metro, typed).unwrap().iter().map(|v| v.variant_id).collect();
        assert_eq!(found, [m, l], "{typed}");
    }
    assert!(s.find_by_vendor_code(kanchi, "JV-8820").unwrap().is_empty(), "another vendor's codes are their own");
    assert_eq!(s.vendor_code(metro, m).unwrap(), "JV-8820");
    // Their next bill with a new code for one size keeps the newest.
    let id = s.save_purchase_draft(&owner, None, &bill(metro, vec![line(m, 260, 0, "JV-8820-M")])).unwrap();
    s.post_purchase(&owner, id, &[]).unwrap();
    assert_eq!(s.vendor_code(metro, m).unwrap(), "JV-8820-M");
    assert_eq!(s.find_by_vendor_code(metro, "jv8820m").unwrap().len(), 1);
    healthy(&s);
}

#[test]
fn adding_the_bill_to_stock_lines_up_one_tag_per_piece_unless_they_carry_the_brands_barcode() {
    let Shop { mut s, owner, metro, m, l, .. } = shop();
    s.attach_barcode(&owner, l, "8901234567893").unwrap();
    let mut branded = line(l, 250, 0, "");
    branded.no_tags = true;
    let id = s.save_purchase_draft(&owner, None, &bill(metro, vec![line(m, 250, 375, ""), branded])).unwrap();
    assert!(s.purchase_draft(id).unwrap().lines[1].no_tags, "kept with the draft");
    assert!(s.tags_to_print().unwrap().is_empty(), "a draft lines up no tags");
    s.post_purchase(&owner, id, &[]).unwrap();
    let waiting = s.tags_to_print().unwrap();
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!((waiting[0].variant_id, waiting[0].qty), (m, Qty::units(6)));
    assert_eq!(waiting[0].reason, "New from METRO APPAREL's bill MA-7");
    healthy(&s);
}
