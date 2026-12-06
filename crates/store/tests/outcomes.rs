//! Outcome records: a discounted line keeps what the app knew when it was given, and an
//! order from What should I order? keeps what was suggested; both read back with what
//! happened since.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::Store;

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn sell(s: &mut Store, owner: &User, vid: i64, off: i64, approve: bool) -> i64 {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: if off > 0 { CartDiscount::Amount(rs(off).0) } else { CartDiscount::None }, rate_override_bps: None }],
        discount_reason: if off > 0 { "Regular customer".into() } else { String::new() },
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let stock_override = approve.then(|| OwnerOverride { owner: owner.clone(), reason: "Old stock, clear it".into() });
    s.finalize_sale(owner, &cart, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override, tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap()
        .invoice_id
}

#[test]
fn discounts_and_orders_keep_what_was_known_and_how_they_turned_out() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "Ramesh".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(
            &owner,
            &ProductInput {
                sub_item: String::new(),
                item: "Kurti".into(), model: String::new(),
                brand: String::new(),
                department: String::new(),
                category: String::new(),
                kind: ProductKind::Garment,
                hsn: "620444".into(),
                unit: "PCS".into(),
                reorder_level: 5,
                attributes: vec![],
                variants: vec![VariantInput { size: "M".into(), color: "Teal".into(), price: rs(2_000), mrp: rs(2_199), ..Default::default() }],
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    let metro = s.save_vendor(&owner, None, &VendorInput { name: "Metro".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let draft = PurchaseDraft {
        vendor_id: metro,
        supplier_bill_no: "MA-1".into(),
        bill_date: today(),
        received_date: today(),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(8), rate: rs(500), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
    };
    let bill = s.save_purchase_draft(&owner, None, &draft).unwrap();
    s.post_purchase(&owner, bill, &[]).unwrap();

    // Full price: nothing recorded. ₹200 off: above the safe price. ₹1,500 off: below it,
    // with the owner's approval.
    sell(&mut s, &owner, vid, 0, false);
    let a = sell(&mut s, &owner, vid, 200, false);
    sell(&mut s, &owner, vid, 1_500, true);
    let t = today();
    let out = s.discount_outcomes(t, t).unwrap();
    assert_eq!(out.len(), 2, "only discounted lines");
    let (low, ok) = (&out[0], &out[1]);
    assert!(!ok.below_safe && ok.approved_by.is_empty());
    assert_eq!((ok.listed, ok.sold_each, ok.stock_before, ok.age_days, ok.sold_30d), (rs(2_000), rs(1_800), Qty::units(7), Some(0), Qty::ONE));
    assert!(ok.safe_price > Paise::ZERO && ok.safe_price < ok.sold_each);
    assert!(low.below_safe && low.approved_by == "Ramesh" && low.sold_each < low.safe_price);
    assert_eq!((low.stock_before, low.sold_30d), (Qty::units(6), Qty::units(2)));
    // Since then: the ₹200 one came back, and another sold after it.
    let line = s.return_info(a).unwrap().lines[0].line_id;
    s.post_return(&owner, &ReturnRequest { invoice_id: a, lines: vec![(line, Qty::ONE)], reason: "Changed mind".into(), destination: Destination::Available, settlement: Settlement::Refund(PaymentMode::Cash), client_key: new_client_key(), late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new() }).unwrap();
    let ok = s.discount_outcomes(t, t).unwrap().remove(1);
    assert_eq!((ok.returned, ok.sold_since, ok.on_hand), (Qty::ONE, Qty::ONE, Qty::units(6)));

    // Sell down to 3 (below the reorder level of 5): the suggestion and the order are kept.
    for _ in 0..3 {
        sell(&mut s, &owner, vid, 0, false);
    }
    let sug = s.reorder_suggestions().unwrap();
    let suggested = sug.iter().find(|l| l.variant_id == vid).unwrap().suggested;
    assert!(suggested.is_positive());
    let draft = s.draft_from_reorder(&owner, metro, &[(vid, suggested + Qty::units(2))]).unwrap();
    let o = s.reorder_outcomes(10).unwrap();
    assert_eq!(o.len(), 1);
    assert_eq!((o[0].suggested, o[0].ordered, o[0].bill_status.as_str(), o[0].on_hand_then, o[0].received), (suggested, suggested + Qty::units(2), "draft", Qty::units(3), Qty::ZERO));
    assert_eq!(o[0].reason, "Running low");
    // The vendor's bill number is needed before it goes into stock.
    assert!(s.post_purchase(&owner, draft, &[]).is_err());
    s.conn().execute("UPDATE purchase_bills SET supplier_bill_no = 'MA-9' WHERE id = ?1", [draft]).unwrap();
    s.post_purchase(&owner, draft, &[]).unwrap();
    sell(&mut s, &owner, vid, 0, false);
    let o = s.reorder_outcomes(10).unwrap().remove(0);
    assert_eq!((o.bill_status.as_str(), o.received, o.sold_since), ("posted", suggested + Qty::units(2), Qty::ONE));
    assert!(s.books_balance().unwrap());
}
