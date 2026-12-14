//! Oversight, 4b (Users and Access PRD §11): the activity log by period, person, and kind, lines
//! removed before finishing, and By person with a note on whoever stands out.

mod common;
use common::SignInByPin;

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::oversight::ActivityKind;
use retail_store::people::Allowances;
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, SERVICE_HSN, new_client_key};
use retail_store::setup::CompanySetup;
use retail_store::{Store, StoreError};

fn stitching(rupees: i64, discount: CartDiscount) -> Cart {
    Cart {
        lines: vec![CartLine { variant_id: None, description: "Blouse stitching".into(), hsn: SERVICE_HSN.into(), is_service: true, unit_price: rupees * 100, qty: 1_000, discount, rate_override_bps: None }],
        discount_reason: "Regular customer".into(),
        ..Default::default()
    }
}

fn sell(s: &mut Store, who: &retail_store::setup::User, cart: &Cart) {
    let total = s.preview_sale(cart).unwrap().totals.grand_total;
    let co = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    s.finalize_sale(who, cart, &co).unwrap();
}

#[test]
fn by_person_and_the_activity_log() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "Ramesh".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    let ravi_id = s.add_cashier(&owner, "Ravi", "5173").unwrap();
    s.set_allowances(&owner, ravi_id, Allowances { discount_bps: 1_000, ..Allowances::SENIOR_STAFF }).unwrap();
    let ravi = s.sign_in_pin("5173").unwrap();
    s.note_sign_in(&ravi).unwrap();

    sell(&mut s, &ravi, &stitching(1_000, CartDiscount::Percent(1_000)));
    sell(&mut s, &ravi, &stitching(500, CartDiscount::Amount(5_000)));
    sell(&mut s, &ravi, &stitching(500, CartDiscount::None));
    sell(&mut s, &owner, &stitching(2_000, CartDiscount::None));
    let line = stitching(300, CartDiscount::None).lines[0].clone();
    for _ in 0..4 {
        s.note_line_removed(&ravi, &line, Qty::units(1)).unwrap();
    }
    s.note_line_removed(&ravi, &line, Qty::ZERO).unwrap();

    let t = retail_store::clock::today();
    let people = s.by_person(t, t).unwrap();
    assert_eq!(people.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Ramesh", "Ravi"]);
    let r = people.iter().find(|p| p.name == "Ravi").unwrap();
    assert_eq!((r.bills, r.removed, r.removed_value), (3, 4, Paise::from_rupees(1_200)));
    assert_eq!((r.discount, r.gross), (Paise::from_rupees(150), Paise::from_rupees(2_000)));
    assert_eq!(r.discount_bps(), 750);
    assert!(r.note.contains("Gives 7.5% off against 0% by the others") && r.note.contains("Takes 4 lines off bills"), "{}", r.note);
    let o = people.iter().find(|p| p.name == "Ramesh").unwrap();
    assert!(o.bills == 1 && o.note.is_empty());

    let bills = s.activity_between(t, t, Some(ravi_id), Some(ActivityKind::Bills), 100).unwrap();
    assert_eq!(bills.len(), 7, "three bills and four removals");
    assert!(bills.iter().all(|a| a.who == "Ravi"));
    assert_eq!(s.activity_between(t, t, Some(ravi_id), Some(ActivityKind::SignIns), 100).unwrap().len(), 1);
    assert_eq!(s.activity_between(t, t, None, None, 2).unwrap().len(), 2, "up to the limit");
    assert_eq!(ActivityKind::of("sale.below_floor_override"), ActivityKind::Approvals);
    assert_eq!(ActivityKind::of("user.allowances"), ActivityKind::People);
    assert_eq!(ActivityKind::of("payment.receive_due"), ActivityKind::Money);

    // Never in an employee's session.
    s.set_counter_only(true);
    assert!(matches!(s.by_person(t, t), Err(StoreError::NeedsApproval(_))));
    assert!(s.activity_between(t, t, None, None, 10).is_err());
}

/// Users and Access PRD §6.1: a blind drawer count keeps what the app expected for the owner,
/// and small expenses from the drawer stay within the person's daily limit.
#[test]
fn drawer_counts_and_small_expenses() {
    use retail_domain::accounting::acct;
    let mut s = Store::open_in_memory().unwrap();
    let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "Ramesh".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    let ravi_id = s.add_cashier(&owner, "Ravi", "5173").unwrap();
    let ravi = s.sign_in_pin("5173").unwrap();
    sell(&mut s, &owner, &stitching(1_000, CartDiscount::None));

    assert!(matches!(s.count_drawer(&ravi, Paise::from_rupees(900), ""), Err(StoreError::NeedsApproval(_))));
    assert!(matches!(s.record_small_expense(&ravi, acct::MISC_EXPENSE, Paise::from_rupees(20), "Tea"), Err(StoreError::NeedsApproval(_))));
    s.set_allowances(&owner, ravi_id, Allowances { count_drawer: true, expense_limit: Paise::from_rupees(100), ..Allowances::COUNTER_STAFF }).unwrap();
    assert_eq!(s.allowances(&ravi).unwrap().preset_name(), "Own choice");
    assert!(s.set_allowances(&owner, ravi_id, Allowances { expense_limit: Paise::from_rupees(20_000), ..Allowances::COUNTER_STAFF }).is_err());

    s.set_counter_only(true);
    s.count_drawer(&ravi, Paise::from_rupees(990), "after the last bill").unwrap();
    assert!(s.drawer_counts(retail_store::clock::today()).is_err(), "Ravi never sees what was expected");
    assert!(s.record_small_expense(&ravi, acct::MISC_EXPENSE, Paise::from_rupees(20), " ").is_err(), "a note is needed");
    assert!(s.record_small_expense(&ravi, acct::RENT, Paise::from_rupees(20), "Rent").is_err(), "small heads only");
    s.record_small_expense(&ravi, acct::MISC_EXPENSE, Paise::from_rupees(60), "Tea for a wedding party").unwrap();
    assert!(matches!(s.record_small_expense(&ravi, acct::TRANSPORT, Paise::from_rupees(50), "Auto"), Err(StoreError::Invalid(m)) if m.contains("₹40.00 is left today")));
    s.record_small_expense(&ravi, acct::TRANSPORT, Paise::from_rupees(40), "Courier to Mysuru").unwrap();
    assert_eq!(s.small_expenses_today(&ravi).unwrap(), (Paise::from_rupees(100), Paise::from_rupees(100)));
    s.set_counter_only(false);

    let t = retail_store::clock::today();
    let counts = s.drawer_counts(t).unwrap();
    assert_eq!(counts.len(), 1);
    assert_eq!((counts[0].user.as_str(), counts[0].counted, counts[0].expected), ("Ravi", Paise::from_rupees(990), Paise::from_rupees(1_000)));
    assert_eq!(counts[0].difference(), Paise::from_rupees(-10));
    let r = s.by_person(t, t).unwrap().into_iter().find(|p| p.name == "Ravi").unwrap();
    assert_eq!((r.drawer_counts, r.drawer_difference, r.small_expenses), (1, Paise::from_rupees(-10), Paise::from_rupees(100)));
    assert!(s.books_balance().unwrap());
    assert_eq!(s.expected_cash().unwrap(), Paise::from_rupees(900));
}
