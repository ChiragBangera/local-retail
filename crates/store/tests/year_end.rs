//! Year end (PRD §19.4 Annual Business Pack): reports "as of" a past day must show the books
//! on that day, not today. The balance sheet on a past day equals the trial balance on that
//! day, and dues by age on that day equal the customer and vendor dues accounts then.

use retail_domain::accounting::{AccountKind, PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::{fmt_date, today};
use retail_store::parties::{CustomerInput, VendorInput};
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::reports::TrialLine;
use retail_store::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, new_client_key};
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

fn vendor_bill(s: &mut Store, owner: &User, vendor: i64, vid: i64, no: &str, dated: Date, qty: i64, paid: Paise) -> i64 {
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: no.into(),
        bill_date: dated,
        received_date: dated,
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(qty), rate: rs(500), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
    };
    let bill = s.save_purchase_draft(owner, None, &draft).unwrap();
    let pay: Vec<(PaymentMode, Paise)> = if paid.is_zero() { vec![] } else { vec![(PaymentMode::Cash, paid)] };
    s.post_purchase(owner, bill, &pay).unwrap();
    bill
}

/// One kurti to `customer` (or a walk-in), paying `paid` now; the rest becomes dues.
fn sell(s: &mut Store, owner: &User, vid: i64, customer: Option<(i64, &str)>, paid: Option<Paise>) -> i64 {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }],
        customer: customer.map(|(id, name)| CartCustomer { id: Some(id), name: name.into(), phone: "9876543210".into(), ..Default::default() }),
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, paid.unwrap_or(total))], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    s.finalize_sale(owner, &cart, &co).unwrap().invoice_id
}

/// Moves a bill, with its payments and journal, to an earlier day. Bills are always made
/// today, so this is how a test puts one before the year end.
fn sold_on(s: &Store, invoice_id: i64, day: Date) {
    let d = fmt_date(day);
    let c = s.conn();
    assert_eq!(c.execute("UPDATE sales_invoices SET date = ?1 WHERE id = ?2", rusqlite::params![d, invoice_id]).unwrap(), 1);
    c.execute("UPDATE payments SET date = ?1 WHERE doc_type = 'sale' AND doc_id = ?2", rusqlite::params![d, invoice_id]).unwrap();
    assert!(c.execute("UPDATE journals SET date = ?1 WHERE doc_type = 'sale' AND doc_id = ?2", rusqlite::params![d, invoice_id]).unwrap() > 0);
}

fn happened_on(s: &Store, doc_type: &str, doc_id: i64, day: Date) {
    let d = fmt_date(day);
    assert!(s.conn().execute("UPDATE journals SET date = ?1 WHERE doc_type = ?2 AND doc_id = ?3", rusqlite::params![d, doc_type, doc_id]).unwrap() > 0);
    s.conn().execute("UPDATE payments SET date = ?1 WHERE doc_type = ?2 AND doc_id = ?3", rusqlite::params![d, doc_type, doc_id]).unwrap();
}

/// An account's balance on its usual side from the trial balance: debit less credit for
/// what the shop owns and its costs, credit less debit for the rest.
fn usual(tb: &[TrialLine], code: &str) -> Paise {
    tb.iter()
        .find(|l| l.code == code)
        .map(|l| match l.kind {
            AccountKind::Asset | AccountKind::Expense => l.debit - l.credit,
            _ => l.credit - l.debit,
        })
        .unwrap_or_default()
}

/// A shop whose year ended 30 days ago, with a vendor bill, a cash sale, a sale on credit,
/// and rent before it, and a payment to the vendor, dues collected, and another sale after.
fn shop() -> (Store, Date, i64, i64) {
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
                variants: vec![VariantInput { size: "M".into(), color: "Teal".into(), price: rs(949), mrp: rs(1_199), ..Default::default() }],
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "Metro Apparel".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let asha = s.save_customer(&owner, None, &CustomerInput { name: "Asha".into(), phone: "9876543210".into(), ..Default::default() }).unwrap();
    let year_end = days_ago(30);

    // Before the year end: 10 kurtis bought 60 days ago with ₹1,000 paid, a cash sale 45 days
    // ago, a sale to Asha with ₹300 paid 40 days ago, and rent 35 days ago.
    vendor_bill(&mut s, &owner, vendor, vid, "MA-1", days_ago(60), 10, rs(1_000));
    let cash = sell(&mut s, &owner, vid, None, None);
    sold_on(&s, cash, days_ago(45));
    let credit = sell(&mut s, &owner, vid, Some((asha, "Asha")), Some(rs(300)));
    sold_on(&s, credit, days_ago(40));
    let rent = s.record_expense(&owner, acct::RENT, PaymentMode::Cash, rs(2_000), "March rent").unwrap();
    happened_on(&s, "expense", rent, days_ago(35));

    // After it: another vendor bill, ₹2,000 paid to the vendor, ₹200 collected from Asha, and
    // another cash sale, all today.
    vendor_bill(&mut s, &owner, vendor, vid, "MA-2", today(), 4, Paise::ZERO);
    s.pay_vendor(&owner, vendor, PaymentMode::Cash, rs(2_000), "").unwrap();
    s.receive_due(&owner, asha, PaymentMode::Cash, rs(200), "").unwrap();
    sell(&mut s, &owner, vid, None, None);
    healthy(&s);
    (s, year_end, asha, vendor)
}

#[test]
fn balance_sheet_on_a_past_day_equals_the_trial_balance_that_day() {
    let (s, year_end, _, _) = shop();
    let bs = s.balance_sheet(year_end).unwrap();
    let tb = s.trial_balance(year_end).unwrap();
    assert!(bs.balances(), "both sides match on the year end");
    let dr: Paise = tb.iter().map(|l| l.debit).sum();
    let cr: Paise = tb.iter().map(|l| l.credit).sum();
    assert_eq!(dr, cr, "the trial balance on the year end balances");

    // Every balance sheet line is that account's balance in the trial balance on the day.
    for l in bs.assets.iter().chain(&bs.liabilities).chain(&bs.equity) {
        assert_eq!(l.amount, usual(&tb, &l.code), "account {} {}", l.code, l.name);
    }
    let kind_total = |k: AccountKind| -> Paise { tb.iter().filter(|l| l.kind == k).map(|l| usual(&tb, &l.code)).sum() };
    assert_eq!(bs.total_assets, kind_total(AccountKind::Asset));
    assert_eq!(bs.total_liabilities, kind_total(AccountKind::Liability));
    assert_eq!(bs.profit_to_date, kind_total(AccountKind::Income) - kind_total(AccountKind::Expense), "profit to date is income less expenses up to the day");
    assert_eq!(bs.total_equity, kind_total(AccountKind::Equity) + bs.profit_to_date);
    // Every account in the trial balance is on the balance sheet or in profit to date.
    assert!(tb.iter().filter(|l| matches!(l.kind, AccountKind::Asset | AccountKind::Liability | AccountKind::Equity)).all(|l| bs.assets.iter().chain(&bs.liabilities).chain(&bs.equity).any(|b| b.code == l.code)));

    // What happened on the day: 10 kurtis less 2 sold at ₹500 cost, ₹2,000 rent in costs, and
    // the vendor still owed the bill less ₹1,000.
    assert_eq!(usual(&tb, acct::INVENTORY), rs(4_000));
    assert_eq!(usual(&tb, acct::RENT), rs(2_000));
    assert_eq!(usual(&tb, acct::PAYABLES), rs(5_250) - rs(1_000));
    // Today's entries are left out: the books today are different.
    let now = s.balance_sheet(today()).unwrap();
    assert!(now.balances());
    assert_ne!(now.total_assets, bs.total_assets);
    assert_eq!(s.balance_sheet(today()).unwrap().total_assets, s.trial_balance(today()).unwrap().iter().filter(|l| l.kind == AccountKind::Asset).map(|l| l.debit - l.credit).sum());
}

#[test]
fn dues_by_age_on_a_past_day_equal_the_dues_accounts_that_day() {
    let (s, year_end, asha, vendor) = shop();
    let tb = s.trial_balance(year_end).unwrap();

    // Asha owed the bill less the ₹300 paid at the counter; the ₹200 collected today is not
    // counted on the year end. The bill was 10 days old then.
    let customers = s.dues_ageing(false, year_end).unwrap();
    assert_eq!(customers.len(), 1);
    let bill = s.conn().query_row("SELECT due FROM sales_invoices WHERE customer_id = ?1", [asha], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!((customers[0].party_id, customers[0].total, customers[0].oldest_days), (asha, Paise(bill), 10));
    assert_eq!(customers[0].total, usual(&tb, acct::RECEIVABLES), "customer dues by age equal the dues account on the year end");

    // The vendor was owed MA-1 less the ₹1,000 paid with it; today's bill and payment are not
    // counted, and the bill was 30 days old.
    let vendors = s.dues_ageing(true, year_end).unwrap();
    assert_eq!(vendors.len(), 1);
    assert_eq!((vendors[0].party_id, vendors[0].total, vendors[0].oldest_days), (vendor, rs(4_250), 30));
    assert_eq!(vendors[0].total, usual(&tb, acct::PAYABLES), "vendor dues by age equal the vendor dues account on the year end");

    // Today the same reports still equal the accounts today.
    let c_now: Paise = s.dues_ageing(false, today()).unwrap().iter().map(|r| r.total).sum();
    let v_now: Paise = s.dues_ageing(true, today()).unwrap().iter().map(|r| r.total).sum();
    assert_eq!(c_now, s.account_balance(acct::RECEIVABLES).unwrap());
    assert_eq!(c_now, Paise(bill) - rs(200));
    assert_eq!(v_now, -s.account_balance(acct::PAYABLES).unwrap());

    // Before anything happened, nobody owed anything.
    assert!(s.dues_ageing(false, days_ago(90)).unwrap().is_empty() && s.dues_ageing(true, days_ago(90)).unwrap().is_empty());
}
