//! Stock corrections: shelf counts, lost or stolen goods, and damaged goods thrown away.
//! Every correction moves stock at average cost and keeps the books and stock reconciled.

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::adjust::{AdjustReason, CountLine};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::{Store, StoreError};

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

fn product(s: &mut Store, owner: &User, name: &str, kind: ProductKind) -> i64 {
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
                hsn: "620444".into(),
                unit: if kind == ProductKind::Fabric { "MTR".into() } else { "PCS".into() },
                reorder_level: 0,
                attributes: vec![],
                variants: vec![VariantInput { size: "M".into(), color: "Teal".into(), price: rs(949), mrp: rs(1_199), ..Default::default() }],
            },
        )
        .unwrap();
    s.product_variants(pid).unwrap()[0].variant_id
}

/// A shop with 10 kurtis bought on a vendor bill at ₹520 + 5% GST.
fn setup() -> (Store, User, i64) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let vid = product(&mut s, &owner, "Kurti", ProductKind::Garment);
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "Metro Apparel".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: "MA-1".into(),
        bill_date: retail_store::clock::today(),
        received_date: retail_store::clock::today(),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(10), rate: rs(520), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
    };
    let bill = s.save_purchase_draft(&owner, None, &draft).unwrap();
    s.post_purchase(&owner, bill, &[]).unwrap();
    (s, owner, vid)
}

fn line(vid: i64, expected: i64, counted: i64) -> CountLine {
    CountLine { variant_id: vid, expected: Qty::units(expected), counted: Qty::units(counted) }
}

fn sell(s: &mut Store, owner: &User, vid: i64, qty: i64, allow_short: bool) {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::None, rate_override_bps: None }],
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let stock_override = allow_short.then(|| OwnerOverride { owner: owner.clone(), reason: "Stock on the shelf, not counted yet".into() });
    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override, tailoring_order_id: None, advance_applied: Paise::ZERO };
    s.finalize_sale(owner, &cart, &co).unwrap();
}

#[test]
fn shelf_count_short_and_found_move_stock_at_cost() {
    let (mut s, owner, vid) = setup();
    assert_eq!(s.account_balance(acct::INVENTORY).unwrap(), rs(5_200));

    // Two missing on the shelf.
    let r = s.post_stock_adjustment(&owner, &[line(vid, 10, 8)], AdjustReason::Count, "Monthly count").unwrap();
    assert!(r.number.starts_with("ADJ/"));
    assert_eq!((r.changed, r.qty_down, r.value_down, r.qty_up, r.value_up), (1, Qty::units(2), rs(1_040), Qty::ZERO, Paise::ZERO));
    assert_eq!(r.itc_to_reverse, rs(52), "5% purchase GST on ₹1,040");
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(8));
    assert_eq!(s.account_balance(acct::INVENTORY).unwrap(), rs(4_160));
    assert_eq!(s.account_balance(acct::STOCK_ADJUSTMENT).unwrap(), rs(1_040));
    healthy(&s);

    // One turns up later: back in at the same average cost, and the loss goes down.
    let r = s.post_stock_adjustment(&owner, &[line(vid, 8, 9)], AdjustReason::Count, "").unwrap();
    assert_eq!((r.qty_up, r.value_up, r.itc_to_reverse), (Qty::units(1), rs(520), Paise::ZERO));
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(9));
    assert_eq!(s.variant(vid).unwrap().unit_cost, rs(520));
    assert_eq!(s.account_balance(acct::STOCK_ADJUSTMENT).unwrap(), rs(520));
    healthy(&s);

    // The owner's activity log says what happened.
    let log = s.activity(5).unwrap();
    assert_eq!(log[0].2, "stock.adjust");
    assert!(log[0].3.contains("Shelf count"));
}

#[test]
fn lost_and_damaged_only_go_down() {
    let (mut s, owner, vid) = setup();
    let err = s.post_stock_adjustment(&owner, &[line(vid, 10, 11)], AdjustReason::Lost, "").unwrap_err();
    assert!(err.to_string().contains("can only go down"), "{err}");
    let err = s.post_stock_adjustment(&owner, &[line(vid, 10, 11)], AdjustReason::Damaged, "").unwrap_err();
    assert!(err.to_string().contains("can only go down"), "{err}");

    let r = s.post_stock_adjustment(&owner, &[line(vid, 10, 9)], AdjustReason::Damaged, "Torn while folding").unwrap();
    assert_eq!((r.qty_down, r.value_down), (Qty::units(1), rs(520)));
    let r = s.post_stock_adjustment(&owner, &[line(vid, 9, 7)], AdjustReason::Lost, "Missing after Diwali rush").unwrap();
    assert_eq!((r.qty_down, r.value_down), (Qty::units(2), rs(1_040)));
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(7));
    assert_eq!(s.account_balance(acct::STOCK_ADJUSTMENT).unwrap(), rs(1_560));
    healthy(&s);
}

#[test]
fn a_bill_made_while_counting_is_never_overwritten() {
    let (mut s, owner, vid) = setup();
    // Counted 8 while the app said 10, but a bill for 1 was made before saving.
    sell(&mut s, &owner, vid, 1, false);
    let before = s.account_balance(acct::STOCK_ADJUSTMENT).unwrap();
    let err = s.post_stock_adjustment(&owner, &[line(vid, 10, 8)], AdjustReason::Count, "").unwrap_err();
    assert!(err.to_string().contains("changed from 10 to 9"), "{err}");
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(9), "nothing changed");
    assert_eq!(s.account_balance(acct::STOCK_ADJUSTMENT).unwrap(), before);
    healthy(&s);
}

#[test]
fn checks_before_anything_is_written() {
    let (mut s, owner, vid) = setup();
    let fabric = product(&mut s, &owner, "Cotton fabric", ProductKind::Fabric);

    let err = s.post_stock_adjustment(&owner, &[], AdjustReason::Count, "").unwrap_err();
    assert!(err.to_string().contains("Add the items"), "{err}");
    let err = s.post_stock_adjustment(&owner, &[line(vid, 10, 10)], AdjustReason::Count, "").unwrap_err();
    assert!(err.to_string().contains("nothing needs changing"), "{err}");
    let err = s.post_stock_adjustment(&owner, &[line(vid, 10, 9), line(vid, 10, 8)], AdjustReason::Count, "").unwrap_err();
    assert!(err.to_string().contains("twice"), "{err}");
    let half = CountLine { variant_id: vid, expected: Qty::units(10), counted: Qty(9_500) };
    let err = s.post_stock_adjustment(&owner, &[half], AdjustReason::Count, "").unwrap_err();
    assert!(err.to_string().contains("whole pieces"), "{err}");
    let below = CountLine { variant_id: vid, expected: Qty::units(10), counted: Qty::units(-1) };
    assert!(s.post_stock_adjustment(&owner, &[below], AdjustReason::Count, "").is_err());
    // Found fabric that was never bought has no cost to value it at.
    let err = s.post_stock_adjustment(&owner, &[line(fabric, 0, 3)], AdjustReason::Count, "").unwrap_err();
    assert!(err.to_string().contains("no cost price"), "{err}");

    // A cashier cannot correct stock.
    let cashier_id = s.add_cashier(&owner, "Ravi", "7391").unwrap();
    let cashier = User { id: cashier_id, name: "Ravi".into(), role: "cashier".into() };
    assert!(matches!(s.post_stock_adjustment(&cashier, &[line(vid, 10, 9)], AdjustReason::Count, ""), Err(StoreError::NeedsApproval(_))));

    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(10));
    assert_eq!(s.account_balance(acct::STOCK_ADJUSTMENT).unwrap(), Paise::ZERO);
    healthy(&s);
}

#[test]
fn counts_mixing_items_and_metres() {
    let (mut s, owner, vid) = setup();
    let fabric = product(&mut s, &owner, "Cotton fabric", ProductKind::Fabric);
    s.post_opening_stock(&owner, fabric, Qty(12_500), rs(120)).unwrap(); // 12.5 m at ₹120 a metre
    let short = CountLine { variant_id: fabric, expected: Qty(12_500), counted: Qty(11_750) };
    let r = s.post_stock_adjustment(&owner, &[line(vid, 10, 11), short], AdjustReason::Count, "").unwrap();
    assert_eq!(r.changed, 2);
    assert_eq!((r.value_up, r.value_down), (rs(520), rs(90)), "1 kurti found; 0.75 m short at ₹120");
    assert_eq!(r.itc_to_reverse, Paise::ZERO, "opening stock had no vendor bill");
    assert_eq!(s.variant(fabric).unwrap().on_hand, Qty(11_750));
    healthy(&s);
}

#[test]
fn counting_an_oversold_item_back_to_zero_clears_its_value() {
    let (mut s, owner, vid) = setup();
    // Sold 11 with only 10 recorded (owner allowed it): the app now says -1.
    sell(&mut s, &owner, vid, 11, true);
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(-1));
    // The shelf is empty: the missing piece was really there, so stock goes up to 0.
    let r = s.post_stock_adjustment(&owner, &[line(vid, -1, 0)], AdjustReason::Count, "").unwrap();
    assert_eq!(r.qty_up, Qty::units(1));
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::ZERO);
    assert_eq!(s.account_balance(acct::INVENTORY).unwrap(), Paise::ZERO);
    healthy(&s);
}
