//! Bought against sold (PRD §19.3 purchase-versus-sale analysis and sell-through): per item,
//! or per size and colour, what came in on vendor bills, went back to vendors, sold, and came
//! back from customers in a period, lowest sell-through first.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::{fmt_date, today};
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft, PurchaseReturnLine};
use retail_store::cuts::ItemCut;
use retail_store::reports::BoughtSold;
use retail_store::returns::{Destination, ReturnRequest, Settlement};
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

/// A product with one variant per (size, colour); returns the variant ids in that order.
fn product(s: &mut Store, owner: &User, name: &str, kind: ProductKind, unit: &str, price: i64, variants: &[(&str, &str)]) -> Vec<i64> {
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
                unit: unit.into(),
                reorder_level: 0,
                attributes: vec![],
                variants: variants.iter().map(|&(size, color)| VariantInput { size: size.into(), color: color.into(), price: rs(price), mrp: rs(price), ..Default::default() }).collect(),
            },
        )
        .unwrap();
    s.product_variants(pid).unwrap().iter().map(|v| v.variant_id).collect()
}

fn draft(vendor: i64, no: &str, dated: Date, lines: &[(i64, Qty, i64)]) -> PurchaseDraft {
    PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: no.into(),
        bill_date: dated,
        received_date: dated,
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: lines.iter().map(|&(vid, qty, rate)| PurchaseLineDraft { variant_id: vid, qty, rate: rs(rate), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }).collect(),
    }
}

fn vendor_bill(s: &mut Store, owner: &User, vendor: i64, no: &str, dated: Date, lines: &[(i64, Qty, i64)]) {
    let bill = s.save_purchase_draft(owner, None, &draft(vendor, no, dated, lines)).unwrap();
    s.post_purchase(owner, bill, &[]).unwrap();
}

/// Sells `qty` and returns the bill's id.
fn sell(s: &mut Store, owner: &User, vid: i64, qty: Qty) -> i64 {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: qty.0, discount: CartDiscount::None, rate_override_bps: None }],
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

fn customer_return(s: &mut Store, owner: &User, invoice_id: i64, qty: Qty) {
    let line = s.return_info(invoice_id).unwrap().lines[0].line_id;
    s.post_return(
        owner,
        &ReturnRequest {
            invoice_id,
            lines: vec![(line, qty)],
            reason: "Size does not fit".into(),
            destination: Destination::Available,
            settlement: Settlement::Refund(PaymentMode::Cash),
            client_key: new_client_key(),
            late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
        },
    )
    .unwrap();
}

fn send_back(s: &mut Store, owner: &User, vendor: i64, vid: i64, qty: Qty, rate: i64) {
    s.post_purchase_return(owner, vendor, &[PurchaseReturnLine { variant_id: vid, qty, rate: rs(rate), gst_rate_bps: 500 }], "Torn seam", None).unwrap();
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, books) = s.stock_reconciles().unwrap();
    assert_eq!(stock, books);
}

fn line(r: &BoughtSold) -> (String, Qty, Qty, Qty, Qty, Qty, Option<i64>) {
    let name = if r.detail.is_empty() { r.name.clone() } else { format!("{} {}", r.name, r.detail) };
    (name, r.bought, r.sent_back, r.sold, r.returned, r.on_hand, r.sell_through_bps())
}

fn u(n: i64) -> Qty {
    Qty::units(n)
}

#[test]
fn bought_against_sold_per_item_and_per_size_lowest_sell_through_first() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "METRO APPAREL".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let kurti = product(&mut s, &owner, "Kurti", ProductKind::Garment, "PCS", 949, &[("M", "Teal"), ("L", "Teal")]);
    let (km, kl) = (kurti[0], kurti[1]);
    let saree = product(&mut s, &owner, "Saree", ProductKind::Saree, "PCS", 4_200, &[("", "Red")])[0];
    let tee = product(&mut s, &owner, "T-Shirt", ProductKind::Garment, "PCS", 799, &[("M", "White")])[0];
    let trouser = product(&mut s, &owner, "Trouser", ProductKind::Garment, "PCS", 1_499, &[("32", "Grey")])[0];
    let scarf = product(&mut s, &owner, "Scarf", ProductKind::Garment, "PCS", 299, &[("", "Blue")])[0];
    let cotton = product(&mut s, &owner, "Cotton Fabric", ProductKind::Fabric, "MTR", 180, &[("", "White")])[0];

    // Before the period (the last 30 days): the trouser and the scarf came in, one trouser
    // went back to the vendor, and one scarf sold.
    vendor_bill(&mut s, &owner, vendor, "MA-0", days_ago(90), &[(trouser, u(10), 780), (scarf, u(4), 120)]);
    send_back(&mut s, &owner, vendor, trouser, u(1), 780);
    s.conn().execute("UPDATE purchase_returns SET date = ?1", [fmt_date(days_ago(80))]).unwrap();
    let old = sell(&mut s, &owner, scarf, u(1));
    sold_on(&s, old, days_ago(60));

    // In the period.
    vendor_bill(&mut s, &owner, vendor, "MA-1", days_ago(20), &[(km, u(10), 520), (kl, u(5), 520), (saree, u(4), 3_100), (tee, u(5), 420), (cotton, Qty(25_500), 90)]);
    // A bill still being typed is not stock yet.
    s.save_purchase_draft(&owner, None, &draft(vendor, "MA-2", days_ago(5), &[(saree, u(3), 3_100)])).unwrap();
    send_back(&mut s, &owner, vendor, km, u(2), 520);
    for _ in 0..3 {
        sell(&mut s, &owner, km, u(2));
    }
    let l = sell(&mut s, &owner, kl, u(1));
    sold_on(&s, l, days_ago(10));
    // A kurti sold before the period came back in it: it counts as returned in the period.
    let early = sell(&mut s, &owner, km, u(1));
    customer_return(&mut s, &owner, early, u(1));
    sold_on(&s, early, days_ago(45));
    sell(&mut s, &owner, tee, u(5));
    sell(&mut s, &owner, trouser, u(3));
    sell(&mut s, &owner, cotton, Qty(10_250));
    // A cancelled bill is not a sale.
    let cancelled = sell(&mut s, &owner, scarf, u(1));
    s.cancel_bill(&owner, cancelled, &OwnerOverride { owner: owner.clone(), reason: "Wrong colour".into() }).unwrap();
    healthy(&s);

    let (from, to) = (days_ago(30), today());
    let rows = s.bought_against_sold(from, to, ItemCut::Item, None).unwrap();
    let got: Vec<_> = rows.iter().map(line).collect();
    assert_eq!(
        got,
        vec![
            // Nothing sold of what came in.
            ("Saree".to_string(), u(4), Qty::ZERO, Qty::ZERO, Qty::ZERO, u(4), Some(0)),
            // 10.25 of 25.5 metres.
            ("Cotton Fabric".to_string(), Qty(25_500), Qty::ZERO, Qty(10_250), Qty::ZERO, Qty(15_250), Some(4_020)),
            // 15 bought, 2 sent back: 13 kept. 7 sold, 1 returned: 6 sold. 6 of 13. On hand 6: one
            // more went out on the bill from before the period.
            ("Kurti".to_string(), u(15), u(2), u(7), u(1), u(6), Some(4_615)),
            ("T-Shirt".to_string(), u(5), Qty::ZERO, u(5), Qty::ZERO, Qty::ZERO, Some(10_000)),
            // Sold from stock bought before the period: no sell-through, listed last.
            ("Trouser".to_string(), Qty::ZERO, Qty::ZERO, u(3), Qty::ZERO, u(6), None),
        ]
    );
    assert!(rows[1].metres && !rows[0].metres);
    assert!(rows.iter().all(|r| r.name != "Scarf"), "the scarf's only sale in the period was cancelled");

    // Each size and colour: the large kurti sold 1 of 5, the medium 5 of 8.
    let by_size = s.bought_against_sold(from, to, ItemCut::Variant, None).unwrap();
    let got: Vec<_> = by_size.iter().map(|r| (line(r).0, r.sell_through_bps())).collect();
    assert_eq!(
        got,
        vec![
            ("Saree RED".to_string(), Some(0)),
            ("Kurti L TEAL".to_string(), Some(2_000)),
            ("Cotton Fabric WHITE".to_string(), Some(4_020)),
            ("Kurti M TEAL".to_string(), Some(6_250)),
            ("T-Shirt M WHITE".to_string(), Some(10_000)),
            ("Trouser 32 GREY".to_string(), None),
        ]
    );
    let m = by_size.iter().find(|r| r.id == km).unwrap();
    assert_eq!((m.bought, m.sent_back, m.sold, m.returned, m.on_hand), (u(10), u(2), u(6), u(1), u(2)));
    // On hand is today's stock, the same as the stock report.
    let on_hand: Qty = by_size.iter().map(|r| r.on_hand).sum();
    let in_stock: i64 = s.conn().query_row("SELECT SUM(qty) FROM stock_balances WHERE variant_id IN (?1, ?2, ?3, ?4, ?5, ?6)", rusqlite::params![km, kl, saree, tee, trouser, cotton], |r| r.get(0)).unwrap();
    assert_eq!(on_hand, Qty(in_stock));

    // What sold here is what Sales by item counts as sold, item by item.
    let sales = s.item_sales(from, to, ItemCut::Item, None).unwrap();
    for r in &rows {
        let item = sales.iter().find(|x| x.id == r.id).map(|x| (x.sold, x.returned)).unwrap_or_default();
        assert_eq!(item, (r.sold, r.returned), "{}", r.name);
    }

    // Only today: the bills and returns made today, nothing from the vendor bill 20 days ago.
    let today_only = s.bought_against_sold(to, to, ItemCut::Item, None).unwrap();
    let kurti_today = today_only.iter().find(|r| r.name == "Kurti").unwrap();
    assert_eq!((kurti_today.bought, kurti_today.sent_back, kurti_today.sold, kurti_today.returned, kurti_today.sell_through_bps()), (Qty::ZERO, u(2), u(6), u(1), None));
    // Before anything happened: nothing to list.
    assert!(s.bought_against_sold(days_ago(400), days_ago(300), ItemCut::Item, None).unwrap().is_empty());
}

#[test]
fn all_time_starts_at_the_first_day_anything_was_recorded() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    assert_eq!(s.first_record_date().unwrap(), None, "a new shop has nothing recorded");
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "METRO APPAREL".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let tee = product(&mut s, &owner, "T-Shirt", ProductKind::Garment, "PCS", 799, &[("M", "White")])[0];
    // A vendor's bill dated before it was entered, as Bought against sold counts it.
    vendor_bill(&mut s, &owner, vendor, "MA-1", days_ago(40), &[(tee, u(3), 400)]);
    s.conn().execute("UPDATE journals SET date = ?1", [fmt_date(today())]).unwrap();
    assert_eq!(s.first_record_date().unwrap(), Some(days_ago(40)));
    // A bill whose entry in the books is earlier still.
    let bill = sell(&mut s, &owner, tee, u(1));
    sold_on(&s, bill, days_ago(50));
    s.conn().execute("UPDATE journals SET date = ?1 WHERE doc_type = 'sale'", [fmt_date(days_ago(50))]).unwrap();
    assert_eq!(s.first_record_date().unwrap(), Some(days_ago(50)));
    // A draft vendor bill is not recorded yet.
    s.save_purchase_draft(&owner, None, &draft(vendor, "MA-2", days_ago(400), &[(tee, u(1), 400)])).unwrap();
    assert_eq!(s.first_record_date().unwrap(), Some(days_ago(50)));
    healthy(&s);
}
