//! End-of-day closing: the drawer is counted against the books, any difference goes to
//! "Cash short or over", and cash taken home or banked leaves the drawer.

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::closing::CashOut;
use retail_store::clock::today;
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::Store;

mod common;
use common::SignInByPin;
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
fn short_cash_is_booked_and_the_rest_goes_home() {
    let (mut s, owner, vid) = setup();
    sell(&mut s, &owner, vid, 2, false); // ₹1,898 cash in
    s.record_expense(&owner, acct::PACKING, PaymentMode::Cash, rs(98), "Bags").unwrap();
    assert_eq!(s.expected_cash().unwrap(), rs(1_800));
    let profit_before = s.profit_and_loss(today(), today()).unwrap().profit;

    // ₹50 short; keep ₹500 for tomorrow, the owner takes ₹1,250 home.
    let c = s.close_day(&owner, rs(1_750), rs(500), CashOut::Owner, "Counted twice").unwrap();
    healthy(&s);
    assert_eq!((c.expected, c.counted, c.kept, c.to_owner, c.to_bank), (rs(1_800), rs(1_750), rs(500), rs(1_250), Paise::ZERO));
    assert_eq!(c.difference(), -rs(50));
    assert_eq!((c.note.as_str(), c.user.as_str(), c.date.clone()), ("Counted twice", "O", retail_store::clock::fmt_date(today())));
    assert_eq!(s.account_balance(acct::CASH).unwrap(), rs(500), "the books now show what is in the drawer");
    assert_eq!(s.account_balance(acct::CASH_SHORT_OVER).unwrap(), rs(50));
    assert_eq!(s.account_balance(acct::OWNER_DRAWINGS).unwrap(), rs(1_250));
    assert_eq!(s.profit_and_loss(today(), today()).unwrap().profit, profit_before - rs(50), "only the shortage is a cost");
    // Takings are what was sold, not what was taken home.
    assert_eq!(s.today_summary().unwrap().cash, rs(1_898));

    // One closing a day.
    let err = s.close_day(&owner, rs(500), rs(500), CashOut::Owner, "").unwrap_err();
    assert!(err.to_string().contains("already closed"), "{err}");
    assert_eq!(s.day_closings(today(), today()).unwrap().len(), 1);
}

#[test]
fn extra_cash_and_bank_deposit() {
    let (mut s, owner, vid) = setup();
    sell(&mut s, &owner, vid, 1, false); // ₹949
    let c = s.close_day(&owner, rs(1_000), rs(0), CashOut::Bank, "").unwrap();
    healthy(&s);
    assert_eq!(c.difference(), rs(51));
    assert_eq!(c.to_bank, rs(1_000));
    assert_eq!(s.account_balance(acct::CASH).unwrap(), Paise::ZERO);
    assert_eq!(s.account_balance(acct::BANK).unwrap(), rs(1_000));
    assert_eq!(s.account_balance(acct::CASH_SHORT_OVER).unwrap(), -rs(51), "extra cash sits on the other side");
    let (_, bank) = s.cash_book(acct::BANK, today(), today()).unwrap();
    assert_eq!(bank.last().map(|l| l.money_in), Some(rs(1_000)));
}

#[test]
fn a_matching_count_kept_in_the_drawer_posts_nothing() {
    let (mut s, owner, vid) = setup();
    sell(&mut s, &owner, vid, 1, false);
    let journals_before = s.day_book(today(), today()).unwrap().len();
    let c = s.close_day(&owner, rs(949), rs(949), CashOut::Owner, "").unwrap();
    healthy(&s);
    assert_eq!(c.difference(), Paise::ZERO);
    assert_eq!(s.day_book(today(), today()).unwrap().len(), journals_before);
    assert!(s.day_closing(today()).unwrap().is_some());
}

#[test]
fn only_the_owner_closes_and_amounts_must_make_sense() {
    let (mut s, owner, vid) = setup();
    sell(&mut s, &owner, vid, 1, false);
    let cid = s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = s.users().unwrap().into_iter().find(|u| u.id == cid).unwrap();
    assert!(s.close_day(&cashier, rs(949), rs(949), CashOut::Owner, "").is_err());
    assert!(s.close_day(&owner, rs(500), rs(600), CashOut::Owner, "").is_err(), "cannot keep more than counted");
    assert!(s.close_day(&owner, -rs(1), Paise::ZERO, CashOut::Owner, "").is_err());
    assert!(s.day_closing(today()).unwrap().is_none(), "nothing saved after a refusal");
    healthy(&s);
}

#[test]
fn a_shop_set_up_before_closings_gets_the_new_account() {
    let dir = std::env::temp_dir().join(format!("retail-closing-migration-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("shop.sqlite");
    {
        let mut s = Store::open(&path).unwrap();
        s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    }
    // Put the database back to how it was before migration 007.
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "DELETE FROM accounts WHERE code = '5950';
             DROP TABLE day_closings;
             DELETE FROM schema_migrations WHERE name = '007_day_closings';",
        )
        .unwrap();
    }
    let mut s = Store::open(&path).unwrap();
    let names: Vec<String> = s.account_balances().unwrap().into_iter().map(|a| a.code).collect();
    assert!(names.iter().any(|c| c == acct::CASH_SHORT_OVER), "the migration adds Cash short or over");
    let owner = s.sign_in_pin("4826").unwrap();
    // ₹10 found in an empty drawer is booked to the new account.
    s.close_day(&owner, rs(10), rs(10), CashOut::Owner, "").unwrap();
    assert!(s.books_balance().unwrap());
    assert_eq!(s.account_balance(acct::CASH_SHORT_OVER).unwrap(), -rs(10));
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}
