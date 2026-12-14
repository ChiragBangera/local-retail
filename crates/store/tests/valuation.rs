//! Financial-year stock valuation (PRD §19.2): stock as of a chosen day, rebuilt from the
//! stock movements, must equal the Inventory account on that day.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::adjust::{AdjustReason, CountLine};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::{fmt_date, today};
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::Store;
use time::{Date, Duration};

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn days_ago(n: i64) -> Date {
    today() - Duration::days(n)
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}

fn product(s: &mut Store, owner: &User, name: &str, department: &str, kind: ProductKind, price: i64) -> i64 {
    if !department.is_empty() {
        let _ = s.add_detail_value(owner, retail_store::details::Detail::Section, department);
    }
    let fabric = kind == ProductKind::Fabric;
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                sub_item: String::new(),
                item: name.into(), model: String::new(),
                brand: String::new(),
                department: department.into(),
                category: String::new(),
                kind,
                hsn: if fabric { "5208".into() } else { "620444".into() },
                unit: if fabric { "MTR".into() } else { "PCS".into() },
                reorder_level: 0,
                attributes: vec![],
                variants: vec![VariantInput { size: if fabric { String::new() } else { "M".into() }, color: "Teal".into(), price: rs(price), mrp: rs(price), ..Default::default() }],
            },
        )
        .unwrap();
    s.product_variants(pid).unwrap()[0].variant_id
}

fn vendor_bill(s: &mut Store, owner: &User, vendor: i64, vid: i64, no: &str, dated: Date, qty: Qty, rate: i64) {
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: no.into(),
        bill_date: dated,
        received_date: dated,
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty, rate: rs(rate), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
    };
    let bill = s.save_purchase_draft(owner, None, &draft).unwrap();
    s.post_purchase(owner, bill, &[]).unwrap();
}

/// Sells and returns (invoice id, line id).
fn sell(s: &mut Store, owner: &User, vid: i64, qty: Qty) -> (i64, i64) {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: qty.0, discount: CartDiscount::None, rate_override_bps: None }],
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    let sale = s.finalize_sale(owner, &cart, &co).unwrap();
    let line = s.return_info(sale.invoice_id).unwrap().lines[0].line_id;
    (sale.invoice_id, line)
}

fn return_request(invoice_id: i64, line: i64) -> ReturnRequest {
    ReturnRequest {
        invoice_id,
        lines: vec![(line, Qty::ONE)],
        reason: "Size does not fit".into(),
        destination: Destination::Available,
        settlement: Settlement::Refund(PaymentMode::Cash),
        client_key: new_client_key(),
        late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
    }
}

fn give_back(s: &mut Store, owner: &User, invoice_id: i64, line: i64) -> i64 {
    s.post_return(owner, &return_request(invoice_id, line)).unwrap().id
}

/// Moves a document's accounting date into the past, as if it had happened on `day`. Bills,
/// returns, and counts are always dated today, so this is how a test puts one before the
/// valuation date. Only the journal date matters to the valuation.
fn happened_on(s: &Store, doc_type: &str, doc_id: i64, day: Date) {
    let n = s.conn().execute("UPDATE journals SET date = ?1 WHERE doc_type = ?2 AND doc_id = ?3", rusqlite::params![fmt_date(day), doc_type, doc_id]).unwrap();
    assert!(n > 0, "no journal for {doc_type} {doc_id}");
}

#[test]
fn stock_on_a_past_day_equals_the_books_on_that_day() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let kurti = product(&mut s, &owner, "Kurti", "Womenswear", ProductKind::Garment, 949);
    let fabric = product(&mut s, &owner, "Cotton fabric", "", ProductKind::Fabric, 320);
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "Metro Apparel".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let year_end = days_ago(3);

    // Before the valuation date.
    vendor_bill(&mut s, &owner, vendor, kurti, "MA-1", days_ago(10), Qty::units(10), 520);
    let (inv, line) = sell(&mut s, &owner, kurti, Qty::units(3));
    happened_on(&s, "sale", inv, days_ago(6));
    let ret = give_back(&mut s, &owner, inv, line);
    happened_on(&s, "sales_return", ret, days_ago(5));
    let count = s.post_stock_adjustment(&owner, &[CountLine { variant_id: kurti, expected: Qty::units(8), counted: Qty::units(7) }], AdjustReason::Count, "").unwrap();
    happened_on(&s, "stock_adjustment", count.id, days_ago(4));
    // Entered late, but the vendor's bill is dated before the year end, so it counts there.
    vendor_bill(&mut s, &owner, vendor, fabric, "MA-2", days_ago(8), Qty(12_500), 200);
    healthy(&s);

    // After it: a dearer vendor bill, a bill, a return, and a count that finds one piece.
    vendor_bill(&mut s, &owner, vendor, kurti, "MA-3", days_ago(2), Qty::units(5), 580);
    let (inv, line) = sell(&mut s, &owner, kurti, Qty::units(2));
    give_back(&mut s, &owner, inv, line);
    s.post_stock_adjustment(&owner, &[CountLine { variant_id: kurti, expected: Qty::units(11), counted: Qty::units(12) }], AdjustReason::Count, "").unwrap();
    sell(&mut s, &owner, fabric, Qty(2_500));
    healthy(&s);

    // At the year end: 10 − 3 sold + 1 returned − 1 short = 7 kurtis at ₹520, and 12.5 m of fabric.
    // By section, biggest value first: the kurtis' Womenswear, then the fabric with no section.
    let v = s.stock_valuation(year_end).unwrap();
    assert_eq!(v.rows.len(), 2);
    let (k, f) = (&v.rows[0], &v.rows[1]);
    assert_eq!((f.variant_id, f.group.as_str(), f.metres, f.qty, f.value, f.average_cost()), (fabric, "No section", true, Qty(12_500), rs(2_500), rs(200)));
    assert_eq!((k.variant_id, k.group.as_str(), k.metres, k.qty, k.value, k.average_cost()), (kurti, "Womenswear", false, Qty::units(7), rs(3_640), rs(520)));
    assert_eq!(v.total, rs(6_140));
    assert_eq!(v.books, rs(6_140));
    assert!(v.matches_books());
    let groups = v.groups();
    assert_eq!(groups.len(), 2);
    assert_eq!((groups[0].name.as_str(), groups[0].items, groups[0].pieces, groups[0].metres, groups[0].value), ("Womenswear", 1, Qty::units(7), Qty::ZERO, rs(3_640)));
    assert_eq!((groups[1].name.as_str(), groups[1].items, groups[1].pieces, groups[1].metres, groups[1].value), ("No section", 1, Qty::ZERO, Qty(12_500), rs(2_500)));
    // The screen's lines are the same two sections with the same totals.
    assert_eq!(v.lines.iter().map(|l| (l.name.as_str(), l.qty, l.value)).collect::<Vec<_>>(), [("Womenswear", Qty::units(7), rs(3_640)), ("No section", Qty(12_500), rs(2_500))]);

    // The day the dearer bill came: 12 kurtis worth ₹6,540 (₹545 each).
    let v = s.stock_valuation(days_ago(2)).unwrap();
    let k = v.rows.iter().find(|r| r.variant_id == kurti).unwrap();
    assert_eq!((k.qty, k.value, k.average_cost()), (Qty::units(12), rs(6_540), rs(545)));
    assert_eq!(v.total, rs(9_040));
    assert!(v.matches_books());

    // Before anything was bought there was nothing.
    let v = s.stock_valuation(days_ago(11)).unwrap();
    assert!(v.rows.is_empty());
    assert_eq!((v.total, v.books), (Paise::ZERO, Paise::ZERO));

    // Every day in between agrees with the books.
    for n in 0..=11 {
        let v = s.stock_valuation(days_ago(n)).unwrap();
        assert!(v.matches_books(), "{} days ago: stock {} but books {}", n, v.total, v.books);
    }

    // Today it is exactly the stock on hand.
    let v = s.stock_valuation(today()).unwrap();
    for r in &v.rows {
        let (qty, value): (i64, i64) = s.conn().query_row("SELECT qty, value FROM stock_balances WHERE variant_id = ?1", [r.variant_id], |x| Ok((x.get(0)?, x.get(1)?))).unwrap();
        assert_eq!((r.qty, r.value), (Qty(qty), Paise(value)));
    }
    let row = |id: i64| v.rows.iter().find(|r| r.variant_id == id).unwrap();
    assert_eq!((row(fabric).qty, row(fabric).value), (Qty(10_000), rs(2_000)), "2.5 m sold");
    assert_eq!((row(kurti).qty, row(kurti).value), (Qty::units(12), rs(6_540)));
    assert_eq!(v.total, s.stock_reconciles().unwrap().1);
}

#[test]
fn sold_out_items_drop_off_and_oversold_items_stay_listed() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: false, state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let saree = product(&mut s, &owner, "Mysore silk saree", "", ProductKind::Saree, 7_900);
    let tee = product(&mut s, &owner, "T-shirt", "", ProductKind::Garment, 799);
    s.post_opening_stock(&owner, saree, Qty::ONE, rs(5_600)).unwrap();
    s.post_opening_stock(&owner, tee, Qty::units(2), rs(420)).unwrap();
    let (inv, line) = sell(&mut s, &owner, saree, Qty::ONE);
    let v = s.stock_valuation(today()).unwrap();
    assert_eq!(v.rows.len(), 1, "the sold saree has nothing left");
    assert_eq!((v.rows[0].group.as_str(), v.rows[0].qty, v.rows[0].value), ("No section", Qty::units(2), rs(882)), "₹420 each and 5% GST, which an unregistered shop cannot claim");
    assert!(v.matches_books());
    assert_eq!(v.held, Paise::ZERO);

    // The saree comes back with a pulled thread and is held for checking: not in stock, but
    // shown apart so the owner knows it is in the shop.
    let req = ReturnRequest { destination: Destination::Inspection, ..return_request(inv, line) };
    s.post_return(&owner, &req).unwrap();
    let v = s.stock_valuation(today()).unwrap();
    assert_eq!((v.rows.len(), v.total, v.held), (1, rs(882), rs(6_608)), "the saree is above ₹2,500: 18%");
    assert!(v.matches_books());

    // Selling one more than is on the shelf (owner allowed) leaves −1 at the old cost.
    let v2 = s.variant(tee).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(tee), description: v2.display_name(), hsn: v2.hsn, is_service: false, unit_price: v2.price.0, qty: Qty::units(3).0, discount: CartDiscount::None, rate_override_bps: None }],
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO,
        payments: vec![(PaymentMode::Cash, total)],
        client_key: new_client_key(),
        stock_override: Some(retail_store::sales::OwnerOverride { owner: owner.clone(), reason: "On the shelf, not entered yet".into() }),
        tailoring_order_id: None,
        advance_applied: Paise::ZERO,
    };
    s.finalize_sale(&owner, &cart, &co).unwrap();
    let v = s.stock_valuation(today()).unwrap();
    assert_eq!(v.rows.len(), 1);
    assert_eq!(v.rows[0].qty, Qty::units(-1));
    assert!(v.rows[0].value.0 < 0);
    assert!(v.matches_books());
    healthy(&s);
}
