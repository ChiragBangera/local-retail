//! Sales by month (PRD §19.3 seasonal apparel trends): each calendar month's bills, discount,
//! GST, sales before GST, and cost of goods, the same sums Sales by day gives for the
//! month's days, so a month on Reports → Sales → By month adds up to its days.

use std::collections::BTreeMap;

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::{fmt_date, today};
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::reports::MonthSales;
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

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}

/// Sells `qty` kurtis with `off` rupees off the line and returns the bill's id.
fn sell(s: &mut Store, owner: &User, vid: i64, qty: i64, off: i64) -> i64 {
    let v = s.variant(vid).unwrap();
    let discount = if off == 0 { CartDiscount::None } else { CartDiscount::Amount(rs(off).0) };
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount, rate_override_bps: None }],
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    s.finalize_sale(owner, &cart, &co).unwrap().invoice_id
}

/// Moves a bill, with its payments and journal, to an earlier day. Bills are always made
/// today, so this is how a test puts one in an earlier month.
fn sold_on(s: &Store, invoice_id: i64, day: Date) {
    let d = fmt_date(day);
    let c = s.conn();
    assert_eq!(c.execute("UPDATE sales_invoices SET date = ?1 WHERE id = ?2", rusqlite::params![d, invoice_id]).unwrap(), 1);
    c.execute("UPDATE payments SET date = ?1 WHERE doc_type = 'sale' AND doc_id = ?2", rusqlite::params![d, invoice_id]).unwrap();
    assert!(c.execute("UPDATE journals SET date = ?1 WHERE doc_type = 'sale' AND doc_id = ?2", rusqlite::params![d, invoice_id]).unwrap() > 0);
}

/// Sales by day over `from` to `to`, added up per calendar month.
fn days_by_month(s: &Store, from: Date, to: Date) -> BTreeMap<(i32, u8), MonthSales> {
    let mut out: BTreeMap<(i32, u8), MonthSales> = BTreeMap::new();
    for d in s.sales_by_day(from, to).unwrap() {
        let day = retail_store::clock::parse_date(&d.date).unwrap();
        let m = out.entry((day.year(), day.month() as u8)).or_insert(MonthSales { year: day.year(), month: day.month() as u8, ..Default::default() });
        m.bills += d.bills;
        m.discount += d.discount;
        m.tax += d.tax;
        m.total += d.total;
        m.taxable += d.taxable;
        m.cost += d.cost;
    }
    out
}

#[test]
fn each_month_adds_up_its_days_without_cancelled_bills() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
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
                reorder_level: 0,
                attributes: vec![],
                variants: vec![VariantInput { size: "M".into(), color: "Teal".into(), price: rs(1_050), mrp: rs(1_199), ..Default::default() }],
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "Metro Apparel".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: "MA-1".into(),
        bill_date: days_ago(420),
        received_date: days_ago(420),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(40), rate: rs(500), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
    };
    let bill = s.save_purchase_draft(&owner, None, &draft).unwrap();
    s.post_purchase(&owner, bill, &[]).unwrap();

    // Bills spread over two financial years: two close together 400 days ago, one a year
    // ago, one 30 days ago that a customer brings partly back today, and two today. A bill
    // 200 days ago is cancelled, alone in its month.
    for (n, qty, off, ago) in [(0, 2, 0, 400), (1, 1, 100, 398), (2, 3, 0, 365), (3, 2, 50, 30), (4, 1, 0, 0), (5, 4, 200, 0)] {
        let id = sell(&mut s, &owner, vid, qty, off);
        if ago > 0 {
            sold_on(&s, id, days_ago(ago));
        }
        if n == 3 {
            let line = s.return_info(id).unwrap().lines[0].line_id;
            s.post_return(&owner, &ReturnRequest { invoice_id: id, lines: vec![(line, Qty::ONE)], reason: "Size does not fit".into(), destination: Destination::Available, settlement: Settlement::Refund(PaymentMode::Cash), client_key: new_client_key(), late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new() })
                .unwrap();
        }
    }
    let cancelled = sell(&mut s, &owner, vid, 5, 0);
    // Only today's bills can be cancelled; the bill moves after, its cancellation stays today.
    s.cancel_bill(&owner, cancelled, &OwnerOverride { owner: owner.clone(), reason: "Wrong colour scanned".into() }).unwrap();
    sold_on(&s, cancelled, days_ago(200));
    healthy(&s);

    let (from, to) = (days_ago(420), today());
    let months = s.sales_by_month(from, to).unwrap();
    let expected = days_by_month(&s, from, to);
    assert_eq!(months, expected.values().copied().collect::<Vec<_>>(), "each month is the sum of its days, oldest first, with no empty months");
    let cancelled_month = (days_ago(200).year(), days_ago(200).month() as u8);
    assert!(months.iter().all(|m| (m.year, m.month) != cancelled_month), "a month whose only bill was cancelled is left out");
    assert_eq!(months.iter().map(|m| m.bills).sum::<i64>(), 6, "six bills, the cancelled one left out");
    // ₹350 given; the piece that came back takes its ₹25 share of the ₹50 off (the user,
    // 2026-11-27: a returned piece's discount was not given).
    assert_eq!(months.iter().map(|m| m.discount).sum::<Paise>(), rs(325));
    assert_eq!(months.iter().map(|m| m.cost).sum::<Paise>(), rs(500 * 12), "13 kurtis at ₹500 each, 1 came back");
    assert!(months.iter().all(|m| m.profit() == m.taxable - m.cost && m.total == m.taxable + m.tax));

    // The customer return does not change its bill's month: it is taken off on its own day.
    let thirty = days_ago(30);
    let returned_month = months.iter().find(|m| (m.year, m.month) == (thirty.year(), thirty.month() as u8)).unwrap();
    let day_30 = s.sales_by_day(thirty, thirty).unwrap();
    assert_eq!(day_30.len(), 1);
    assert!(returned_month.taxable >= day_30[0].taxable && returned_month.bills >= 1);

    // Sales before GST over the whole range equals what the Sales account earned in it;
    // the cancelled bill's sale and its cancellation cancel out there too.
    let pl = s.profit_and_loss(from, to).unwrap();
    // Returns are taken off the months as the Sales returns account takes them off the books.
    let line = |code: &str| pl.income.iter().find(|l| l.code == code).map(|l| l.amount).unwrap_or_default();
    assert_eq!(months.iter().map(|m| m.taxable).sum::<Paise>(), line(acct::SALES) + line(acct::SALES_RETURNS));

    // A range that ends part-way through a month counts only its days.
    let part = s.sales_by_month(days_ago(399), days_ago(1)).unwrap();
    assert_eq!(part, days_by_month(&s, days_ago(399), days_ago(1)).values().copied().collect::<Vec<_>>());
    assert_eq!(part.iter().map(|m| m.bills).sum::<i64>(), 3, "the bills 398, 365, and 30 days ago");
    assert!(s.sales_by_month(days_ago(10), days_ago(5)).unwrap().is_empty());
    healthy(&s);
}
