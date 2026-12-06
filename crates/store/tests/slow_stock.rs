//! Slow stock (PRD §19.3, §19.4): items in the shop with no sale for a while, biggest value
//! first, leaving out new arrivals.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::{fmt_date, today};
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use time::{Date, Duration};

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn days_ago(n: i64) -> Date {
    today() - Duration::days(n)
}

fn product(s: &mut Store, owner: &User, name: &str, price: i64) -> i64 {
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                sub_item: String::new(),
                item: name.into(), model: String::new(),
                brand: String::new(),
                department: String::new(),
                category: String::new(),
                kind: ProductKind::Garment,
                hsn: "620444".into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![],
                variants: vec![VariantInput { size: "M".into(), color: "Teal".into(), price: rs(price), mrp: rs(price), ..Default::default() }],
            },
        )
        .unwrap();
    s.product_variants(pid).unwrap()[0].variant_id
}

fn vendor_bill(s: &mut Store, owner: &User, vendor: i64, no: &str, dated: Date, lines: &[(i64, i64, i64)]) {
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: no.into(),
        bill_date: dated,
        received_date: dated,
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: lines.iter().map(|&(vid, qty, rate)| PurchaseLineDraft { variant_id: vid, qty: Qty::units(qty), rate: rs(rate), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }).collect(),
    };
    let bill = s.save_purchase_draft(owner, None, &draft).unwrap();
    s.post_purchase(owner, bill, &[]).unwrap();
}

/// Sells `qty` and returns the bill's id.
fn sell(s: &mut Store, owner: &User, vid: i64, qty: i64) -> i64 {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::None, rate_override_bps: None }],
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    s.finalize_sale(owner, &cart, &co).unwrap().invoice_id
}

/// Bills are always dated the day they are made; this puts one on an earlier day.
fn sold_on(s: &Store, invoice_id: i64, day: Date) {
    s.conn().execute("UPDATE sales_invoices SET date = ?1 WHERE id = ?2", rusqlite::params![fmt_date(day), invoice_id]).unwrap();
}

fn names(list: &[retail_store::reports::SlowItem]) -> Vec<&str> {
    list.iter().map(|i| i.name.as_str()).collect()
}

#[test]
fn items_unsold_for_the_period_are_listed_biggest_value_first() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "METRO APPAREL".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let kurti = product(&mut s, &owner, "Kurti", 949);
    let tee = product(&mut s, &owner, "T-Shirt", 799);
    let trouser = product(&mut s, &owner, "Trouser", 1_499);
    let saree = product(&mut s, &owner, "Kanjeevaram Saree", 16_900);
    let dress = product(&mut s, &owner, "Festive dress", 2_799);
    let scarf = product(&mut s, &owner, "Scarf", 299);

    vendor_bill(&mut s, &owner, vendor, "MA-1", days_ago(200), &[(kurti, 10, 520), (tee, 10, 420), (trouser, 4, 780), (scarf, 2, 120)]);
    vendor_bill(&mut s, &owner, vendor, "KSW-1", days_ago(100), &[(saree, 1, 12_400)]);
    vendor_bill(&mut s, &owner, vendor, "MA-2", days_ago(30), &[(dress, 5, 1_650)]);
    let k = sell(&mut s, &owner, kurti, 1);
    sold_on(&s, k, days_ago(150));
    let t = sell(&mut s, &owner, tee, 2);
    sold_on(&s, t, days_ago(20));
    // Both scarves sold: nothing left, so not slow whatever the dates.
    let sc = sell(&mut s, &owner, scarf, 2);
    sold_on(&s, sc, days_ago(190));
    // The saree was billed today but the bill was cancelled: still never sold.
    let sb = sell(&mut s, &owner, saree, 1);
    s.cancel_bill(&owner, sb, &OwnerOverride { owner: owner.clone(), reason: "Customer changed her mind".into() }).unwrap();

    // 90 days: the saree (never sold, bought 100 days ago), the kurti (last sold 150 days
    // ago), and the trouser (never sold in 200 days). The tee sold 20 days ago and the dress
    // came in 30 days ago.
    let slow = s.slow_stock(today(), 90).unwrap();
    assert_eq!(names(&slow), ["Kanjeevaram Saree", "Kurti", "Trouser"]);
    let (sa, ku, tr) = (&slow[0], &slow[1], &slow[2]);
    assert_eq!((sa.qty, sa.value, sa.last_sold.as_deref(), sa.days_unsold), (Qty::ONE, rs(12_400), None, 100));
    assert_eq!((ku.qty, ku.value, ku.days_unsold), (Qty::units(9), rs(4_680), 150));
    assert_eq!(ku.last_sold.as_deref(), Some(fmt_date(days_ago(150)).as_str()));
    assert_eq!((ku.first_in.clone(), ku.last_in.clone()), (Some(fmt_date(days_ago(200))), Some(fmt_date(days_ago(200)))));
    assert_eq!((tr.qty, tr.value, tr.days_unsold, tr.on_sale), (Qty::units(4), rs(3_120), 200, true));

    // 180 days: only the trouser. The saree has been in the shop only 100 days and the
    // kurti sold 150 days ago.
    assert_eq!(names(&s.slow_stock(today(), 180).unwrap()), ["Trouser"]);
    // 60 days: the same three as 90; the dress is still too new.
    assert_eq!(names(&s.slow_stock(today(), 60).unwrap()), ["Kanjeevaram Saree", "Kurti", "Trouser"]);

    // A more recent vendor bill does not make old stock new: the kurti first came in 200
    // days ago. It does show when it was last bought.
    vendor_bill(&mut s, &owner, vendor, "MA-3", days_ago(10), &[(kurti, 2, 540)]);
    let slow = s.slow_stock(today(), 90).unwrap();
    let ku = slow.iter().find(|i| i.id == kurti).unwrap();
    assert_eq!((ku.qty, ku.last_in.clone()), (Qty::units(11), Some(fmt_date(days_ago(10)))));

    // Stopping an item does not hide it; the screen says it is not on sale.
    s.set_variant_active(&owner, trouser, false).unwrap();
    assert!(!s.slow_stock(today(), 90).unwrap().iter().find(|i| i.id == trouser).unwrap().on_sale);
}

#[test]
fn a_sale_exactly_the_period_ago_counts_as_slow() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: false, state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "METRO APPAREL".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let tee = product(&mut s, &owner, "T-Shirt", 799);
    let new = product(&mut s, &owner, "New Shirt", 899);
    vendor_bill(&mut s, &owner, vendor, "MA-1", days_ago(90), &[(tee, 5, 420), (new, 3, 450)]);
    let bill = sell(&mut s, &owner, tee, 1);
    // "No sale in 90 days" looks at the last 90 days including today: day 89 is inside it.
    sold_on(&s, bill, days_ago(89));
    assert!(names(&s.slow_stock(today(), 90).unwrap()).contains(&"New Shirt"), "in the shop exactly 90 days, never sold");
    assert!(!names(&s.slow_stock(today(), 90).unwrap()).contains(&"T-Shirt"));
    sold_on(&s, bill, days_ago(90));
    assert_eq!(names(&s.slow_stock(today(), 90).unwrap()), ["T-Shirt", "New Shirt"], "T-Shirt is worth more: 4 × ₹420 against 3 × ₹450");
    // Opening stock counts from the day it was entered.
    let fresh = product(&mut s, &owner, "Opening Shirt", 599);
    s.post_opening_stock(&owner, fresh, Qty::units(2), rs(300)).unwrap();
    assert!(!names(&s.slow_stock(today(), 60).unwrap()).contains(&"Opening Shirt"));
    s.conn().execute("UPDATE journals SET date = ?1 WHERE doc_type = 'opening_stock'", [fmt_date(days_ago(61))]).unwrap();
    assert!(names(&s.slow_stock(today(), 60).unwrap()).contains(&"Opening Shirt"));
}
