//! Opening balances: cash, banks, deposits, and loans on the day the shop started with the
//! app, saved as vouchers that move only what changed against the Opening balance account.

use retail_domain::accounting::acct;
use retail_domain::{Paise, Qty};
use retail_store::bank::BankAccountInput;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::closing::CashOut;
use retail_store::clock::today;
use retail_store::parties::{CustomerInput, VendorInput};
use retail_store::setup::{CompanySetup, User};
use retail_store::{Store, StoreError};
use time::Duration;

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

fn setup() -> (Store, User) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    (s, owner)
}

fn amounts(list: &[(&str, i64)]) -> Vec<(String, Paise)> {
    list.iter().map(|(c, a)| (c.to_string(), rs(*a))).collect()
}

#[test]
fn opening_balances_post_only_what_changed() {
    let (mut s, owner) = setup();
    let hdfc = s.add_bank_account(&owner, &BankAccountInput { name: "HDFC savings".into(), last4: "1234".into(), ..Default::default() }).unwrap();
    let hdfc_code = s.bank_accounts().unwrap().into_iter().find(|b| b.id == hdfc).unwrap().account_code;

    // A new shop: every line is empty and the start day is the day it was set up.
    let ob = s.opening_balances().unwrap();
    assert_eq!(ob.date, today());
    assert!(!ob.date_fixed);
    let names: Vec<&str> = ob.lines.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(names, ["Cash in the drawer", "Bank account", "HDFC savings", "Deposits paid (rent deposit and others)", "Loans the shop owes"]);
    assert!(ob.lines.iter().all(|l| l.amount.is_zero()));

    // Opening stock and old dues are summed up here too.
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
                variants: vec![VariantInput { size: "M".into(), price: rs(900), mrp: rs(1_000), ..Default::default() }],
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    s.post_opening_stock(&owner, vid, Qty::units(10), rs(400)).unwrap();
    let cust = s.save_customer(&owner, None, &CustomerInput { name: "Suma".into(), phone: "9876543210".into(), ..Default::default() }).unwrap();
    s.add_opening_balance(&owner, "customer", cust, rs(1_500), "Khata page 4").unwrap();
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "Metro".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    s.add_opening_balance(&owner, "vendor", vendor, rs(2_500), "").unwrap();

    // Not after today, and only the owner.
    let start = today() - Duration::days(3);
    let first = amounts(&[(acct::CASH, 5_000), (acct::BANK, 20_000), (&hdfc_code, -1_200), (acct::DEPOSITS, 50_000), (acct::LOANS, 1_00_000)]);
    assert!(matches!(s.save_opening_balances(&owner, today() + Duration::days(1), &first, ""), Err(StoreError::Invalid(_))));
    let cashier_id = s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = s.sign_in_pin("1357").unwrap();
    assert_eq!(cashier.id, cashier_id);
    assert!(matches!(s.save_opening_balances(&cashier, start, &first, ""), Err(StoreError::NeedsApproval(_))));
    // Cash, deposits, and loans cannot be below zero; a bank can be overdrawn.
    assert!(matches!(s.save_opening_balances(&owner, start, &amounts(&[(acct::CASH, -1)]), ""), Err(StoreError::Invalid(_))));
    assert!(matches!(s.save_opening_balances(&owner, start, &amounts(&[(acct::RECEIVABLES, 1)]), ""), Err(StoreError::Invalid(_))));

    let changes = s.opening_changes(&first).unwrap();
    assert_eq!(changes.len(), 5);
    let n1 = s.save_opening_balances(&owner, start, &first, "From the cash book").unwrap();
    assert!(n1.starts_with("OB/"), "{n1}");
    healthy(&s);
    assert_eq!(s.account_balance(acct::CASH).unwrap(), rs(5_000));
    assert_eq!(s.account_balance(&hdfc_code).unwrap(), rs(-1_200));
    assert_eq!(s.account_balance(acct::LOANS).unwrap(), rs(-1_00_000));
    let ob = s.opening_balances().unwrap();
    assert!(ob.date_fixed);
    assert_eq!(ob.date, start);
    assert_eq!(ob.stock, rs(4_000));
    assert_eq!(ob.customer_dues, rs(1_500));
    assert_eq!(ob.vendor_dues, rs(2_500));
    // What the shop had less what it owed: 5,000 + 20,000 − 1,200 + 50,000 + 4,000 + 1,500
    // − 1,00,000 − 2,500.
    assert_eq!(ob.owner_share, rs(-23_200));
    assert_eq!(ob.vouchers, 1);

    // The day stays once saved; nothing changed is refused.
    assert!(matches!(s.save_opening_balances(&owner, today(), &amounts(&[(acct::CASH, 6_000)]), ""), Err(StoreError::Invalid(_))));
    assert!(matches!(s.save_opening_balances(&owner, start, &first, ""), Err(StoreError::Invalid(_))));

    // A correction moves only the difference, in a second voucher dated on the start day.
    let fix = amounts(&[(acct::CASH, 6_000), (acct::BANK, 20_000), (acct::LOANS, 80_000)]);
    let changes = s.opening_changes(&fix).unwrap();
    assert_eq!(changes.len(), 2);
    assert_eq!((changes[0].from, changes[0].to), (rs(5_000), rs(6_000)));
    assert!(changes[1].owed);
    let n2 = s.save_opening_balances(&owner, start, &fix, "").unwrap();
    assert_ne!(n1, n2);
    healthy(&s);
    let ob = s.opening_balances().unwrap();
    assert_eq!(ob.lines[0].amount, rs(6_000));
    assert_eq!(ob.lines[4].amount, rs(80_000));
    assert_eq!(ob.owner_share, rs(-2_200));
    let lines: i64 = s
        .conn()
        .query_row(
            "SELECT COUNT(*) FROM journal_lines l JOIN journals j ON j.id = l.journal_id WHERE j.doc_type = 'opening_voucher' AND j.doc_id = (SELECT id FROM opening_vouchers WHERE number = ?1)",
            [&n2],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(lines, 4, "only cash and loans moved");
    let dated: String = s.conn().query_row("SELECT date FROM journals WHERE doc_type = 'opening_voucher' ORDER BY id DESC LIMIT 1", [], |r| r.get(0)).unwrap();
    assert_eq!(dated, retail_store::clock::fmt_date(start));

    // The day's closing expects the opening cash in the drawer.
    assert_eq!(s.expected_cash().unwrap(), rs(6_000));
    s.close_day(&owner, rs(6_000), rs(6_000), CashOut::Owner, "").unwrap();
    assert_eq!(s.opening_balances().unwrap().first_closing, Some(today()));

    // The accountant's session changes nothing.
    s.set_read_only(true);
    assert!(s.save_opening_balances(&owner, start, &amounts(&[(acct::CASH, 7_000)]), "").is_err());
    s.set_read_only(false);
    healthy(&s);
    let audit: i64 = s.conn().query_row("SELECT COUNT(*) FROM audit_events WHERE action = 'books.opening_balances'", [], |r| r.get(0)).unwrap();
    assert_eq!(audit, 2);
}
