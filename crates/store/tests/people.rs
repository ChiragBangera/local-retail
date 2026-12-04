//! People who use the app, 4a (Users and Access PRD §8, §10): PINs of 4 to 6 digits that are
//! not too easy, a temporary PIN replaced at the next sign-in, changing one's own PIN, the
//! owner resetting one, switching a person off without deleting them, and sign-ins logged.

use retail_store::Store;
use retail_store::people::weak_pin;
use retail_store::setup::CompanySetup;

#[test]
fn pins_are_each_persons_own_and_not_too_easy() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), phone: "0821 240 5739".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    assert_eq!(weak_pin("7777", ""), Some("one digit repeated is easy to guess"));
    assert!(weak_pin("3456", "").is_some() && weak_pin("6543", "").is_some());
    assert!(weak_pin("5739", "0821 240 5739").is_some());
    assert!(weak_pin("5173", "0821 240 5739").is_none());
    for bad in ["1111", "2345", "5739", "12", "1234567", "48a1", "4826"] {
        assert!(s.add_cashier(&owner, "Ravi", bad).is_err(), "{bad}");
    }
    let ravi = s.add_cashier(&owner, "Ravi", "5173").unwrap();
    let r = s.sign_in("5173").unwrap();
    assert!(s.must_change_pin(ravi).unwrap(), "the owner's PIN is temporary");
    s.note_sign_in(&r).unwrap();
    assert!(s.people().unwrap().iter().any(|p| p.user.id == ravi && p.last_sign_in.is_some()));

    // Ravi chooses his own; the current one is asked first.
    assert!(s.change_own_pin(&r, "0000", "6082").is_err());
    assert!(s.change_own_pin(&r, "5173", "5173").is_err());
    assert!(s.change_own_pin(&r, "5173", "4826").is_err(), "the owner's");
    s.change_own_pin(&r, "5173", "6082").unwrap();
    assert!(!s.must_change_pin(ravi).unwrap());
    assert!(s.sign_in("5173").is_err() && s.sign_in("6082").is_ok());

    // Forgotten: the owner gives a new temporary PIN.
    assert!(s.reset_pin(&r, ravi, "7419").is_err(), "owner only");
    assert!(s.reset_pin(&owner, owner.id, "7419").is_err(), "not the owner's own");
    s.reset_pin(&owner, ravi, "7419").unwrap();
    assert!(s.must_change_pin(ravi).unwrap() && s.sign_in("7419").is_ok());

    // Switched off: the PIN stops working; the person stays.
    assert!(s.set_person_active(&owner, owner.id, false).is_err());
    s.set_person_active(&owner, ravi, false).unwrap();
    assert!(s.sign_in("7419").is_err());
    let p = s.people().unwrap().into_iter().find(|p| p.user.id == ravi).unwrap();
    assert!(!p.active && p.user.name == "Ravi");
    s.set_person_active(&owner, ravi, true).unwrap();
    assert!(s.sign_in("7419").is_ok());

    // Wrong PINs are counted for the owner.
    s.note_wrong_pin().unwrap();
    assert_eq!(s.wrong_pins_since("2000-01-01").unwrap(), 1);
    let actions: i64 = s.conn().query_row("SELECT COUNT(*) FROM audit_events WHERE action IN ('user.sign_in', 'user.change_pin', 'user.reset_pin', 'user.switch_off', 'user.switch_on')", [], |r| r.get(0)).unwrap();
    assert_eq!(actions, 5);
}

/// Users and Access PRD §5.2, §12: in an employee's session the store refuses reports and the
/// books, while the counts the counter needs (tailoring due, drafts) stay readable.
#[test]
fn an_employees_session_reads_no_reports() {
    let mut s = Store::open_in_memory().unwrap();
    s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    let t = retail_store::clock::today();
    s.set_counter_only(true);
    assert!(matches!(s.item_sales(t, t, retail_store::cuts::ItemCut::Name, None), Err(retail_store::StoreError::NeedsApproval(_))));
    assert!(s.profit_and_loss(t, t).is_err() && s.trial_balance(t).is_err() && s.day_summary(t).is_err() && s.gst_return(t, t).is_err());
    assert!(s.today_summary().is_ok());
    s.set_counter_only(false);
    assert!(s.item_sales(t, t, retail_store::cuts::ItemCut::Name, None).is_ok());
}

/// Users and Access PRD §8, §10: auto-lock times (5 and 30 minutes until the owner changes
/// them), a bill held when the app locks keeps whose it is, and a switched-off person's held
/// bills move to the owner.
#[test]
fn locking_holds_the_bill_under_the_persons_name() {
    use retail_store::people::LockTimes;
    use retail_store::sales::{Cart, CartDiscount, CartLine};
    let mut s = Store::open_in_memory().unwrap();
    let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    let ravi_id = s.add_cashier(&owner, "Ravi", "5173").unwrap();
    let ravi = s.sign_in("5173").unwrap();

    let t = s.lock_times().unwrap();
    assert_eq!(t, LockTimes { owner: 5, counter: 30 });
    assert_eq!((t.for_user(&owner), t.for_user(&ravi)), (5, 30));
    assert!(s.set_lock_times(&ravi, LockTimes { owner: 60, counter: 60 }).is_err(), "owner only");
    assert!(s.set_lock_times(&owner, LockTimes { owner: 7, counter: 30 }).is_err(), "from the list");
    s.set_lock_times(&owner, LockTimes { owner: 10, counter: 45 }).unwrap();
    assert_eq!(s.lock_times().unwrap(), LockTimes { owner: 10, counter: 45 });

    let cart = Cart { lines: vec![CartLine { variant_id: None, description: "Stitching".into(), hsn: "998821".into(), is_service: true, unit_price: 25_000, qty: 1_000, discount: CartDiscount::None, rate_override_bps: None }], ..Default::default() };
    assert!(s.hold_bill_at_lock(&ravi, &Cart::default()).is_err(), "nothing to hold");
    let id = s.hold_bill_at_lock(&ravi, &cart).unwrap();
    assert_eq!(s.bill_held_at_lock(ravi_id).unwrap(), Some(id));
    assert_eq!(s.bill_held_at_lock(owner.id).unwrap(), None);
    let h = &s.held_bills().unwrap()[0];
    assert!(h.by == "Ravi" && h.at_lock);

    // Ravi leaves: his held bill becomes the owner's, and is no longer waiting for him.
    s.set_person_active(&owner, ravi_id, false).unwrap();
    assert_eq!(s.bill_held_at_lock(ravi_id).unwrap(), None);
    assert_eq!(s.held_bills().unwrap()[0].by, "O");
    assert_eq!(s.resume_bill(id).unwrap(), cart);
    let logged: i64 = s.conn().query_row("SELECT COUNT(*) FROM audit_events WHERE action IN ('settings.auto_lock', 'bill.held_at_lock')", [], |r| r.get(0)).unwrap();
    assert_eq!(logged, 2);
}

/// Users and Access PRD §6: allowances start at Counter staff, the owner sets them (in the
/// activity log), and the commands they open refuse an employee without them.
#[test]
fn allowances_open_exactly_their_work() {
    use retail_domain::Paise;
    use retail_domain::accounting::PaymentMode;
    use retail_store::people::{Allow, Allowances};
    let mut s = Store::open_in_memory().unwrap();
    let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    let ravi_id = s.add_cashier(&owner, "Ravi", "5173").unwrap();
    let ravi = s.sign_in("5173").unwrap();
    let a = s.allowances(&ravi).unwrap();
    assert_eq!(a, Allowances::COUNTER_STAFF);
    assert_eq!((a.preset_name(), Allowances::SENIOR_STAFF.preset_name()), ("Counter staff", "Senior staff"));
    assert!(s.allowed(&ravi, Allow::CollectDues) && !s.allowed(&ravi, Allow::Stitching) && s.allowed(&owner, Allow::Stitching));
    assert_eq!(s.allowances(&owner).unwrap().discount_bps, 10_000);

    // Stitching and adding products are refused until switched on.
    let order = retail_store::tailoring::TailoringOrderInput::default();
    assert!(matches!(s.create_tailoring_order(&ravi, &order), Err(retail_store::StoreError::NeedsApproval(m)) if m.starts_with("Stitching orders is not switched on for Ravi")));
    let product = retail_store::catalog::ProductInput::default();
    assert!(matches!(s.create_product(&ravi, &product), Err(retail_store::StoreError::NeedsApproval(_))));

    assert!(s.set_allowances(&ravi, ravi_id, Allowances::SENIOR_STAFF).is_err(), "owner only");
    assert!(s.set_allowances(&owner, owner.id, Allowances::SENIOR_STAFF).is_err(), "counter staff only");
    let own = Allowances { stitching: true, collect_dues: false, ..Allowances::COUNTER_STAFF };
    s.set_allowances(&owner, ravi_id, own).unwrap();
    assert_eq!(s.allowances(&ravi).unwrap().preset_name(), "Own choice");
    // Past the allowance check, the order's own checks speak.
    assert!(matches!(s.create_tailoring_order(&ravi, &order), Err(retail_store::StoreError::Invalid(_))));
    let cust = s.save_customer(&owner, None, &retail_store::parties::CustomerInput { name: "Asha".into(), phone: "9845012345".into(), ..Default::default() }).unwrap();
    assert!(matches!(s.receive_due(&ravi, cust, PaymentMode::Cash, Paise::from_rupees(10), ""), Err(retail_store::StoreError::NeedsApproval(m)) if m.contains("Collecting dues")));
    let logged: String = s.conn().query_row("SELECT detail FROM audit_events WHERE action = 'user.allowances'", [], |r| r.get(0)).unwrap();
    assert_eq!(logged, "Own choice: discount 0%, stitching orders, their own sales total");
}

/// Looking for updates by itself is on until the owner switches it off; both that and an
/// update the owner starts are in the activity log (PRD §24 Updates).
#[test]
fn update_checks_are_the_owners_and_recorded() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    s.add_cashier(&owner, "Ravi", "5173").unwrap();
    let ravi = s.sign_in("5173").unwrap();
    assert!(s.update_checks_on(), "on at first");
    assert!(s.set_update_checks(&ravi, false).is_err(), "owner only");
    s.set_update_checks(&owner, false).unwrap();
    assert!(!s.update_checks_on());
    s.set_update_checks(&owner, true).unwrap();
    assert!(s.update_checks_on());
    assert!(s.record_update(&ravi, "1.0.0", "1.0.1", "").is_err(), "owner only");
    s.record_update(&owner, "1.0.0", "1.0.1", "Faster bills").unwrap();
    let log = s.activity(10).unwrap();
    assert!(log.iter().any(|(_, _, action, detail)| action == "app.update" && detail == "1.0.0 to 1.0.1"), "{log:?}");
    assert_eq!(log.iter().filter(|(_, _, action, _)| action == "settings.update_checks").count(), 2);
}

/// The first start after an update says whether it went in (the user, 2026-11-27: "see if
/// updates are installed safely"); asked once.
#[test]
fn the_next_start_says_whether_the_update_went_in() {
    use retail_store::people::version_at_least;
    let mut s = Store::open_in_memory().unwrap();
    let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    assert_eq!(s.take_update_result("1.0.13").unwrap(), None, "no update was begun");
    s.record_update(&owner, "1.0.13", "1.0.14", "Exchanges with dues").unwrap();
    let r = s.take_update_result("1.0.14").unwrap().expect("an update was begun");
    assert!(r.installed && r.from == "1.0.13" && r.to == "1.0.14" && r.notes == "Exchanges with dues");
    assert_eq!(s.take_update_result("1.0.14").unwrap(), None, "said once");
    assert!(s.activity(10).unwrap().iter().any(|(_, _, a, d)| a == "app.updated" && d == "1.0.13 to 1.0.14"));
    // The installer did not finish: the old version opens again.
    s.record_update(&owner, "1.0.13", "1.0.14", "").unwrap();
    assert!(!s.take_update_result("1.0.13").unwrap().unwrap().installed);
    assert!(version_at_least("1.0.14", "1.0.9") && version_at_least("1.1.0", "1.0.14") && !version_at_least("1.0.9", "1.0.14"));
}

/// Removing a person (the user, 2026-11-26: switched-off people stayed on the list): someone
/// who never did anything is deleted; someone in the history is kept only for it, off the
/// list and never able to sign in; never yourself or the owner who set up the shop.
#[test]
fn a_person_comes_off_the_list() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    // Added by mistake, never used.
    let typo = s.add_cashier(&owner, "Arjnu", "5173").unwrap();
    // Used the app: changed their own PIN, which is in the activity log.
    let meena = s.add_cashier(&owner, "Meena", "6082").unwrap();
    let m = s.sign_in("6082").unwrap();
    s.change_own_pin(&m, "6082", "7391").unwrap();

    assert!(s.remove_person(&owner, typo).unwrap(), "never used: deleted");
    let rows: i64 = s.conn().query_row("SELECT COUNT(*) FROM users WHERE id = ?1", [typo], |r| r.get(0)).unwrap();
    assert_eq!(rows, 0);
    let allow: i64 = s.conn().query_row("SELECT COUNT(*) FROM user_allowances WHERE user_id = ?1", [typo], |r| r.get(0)).unwrap();
    assert_eq!(allow, 0, "their settings go with them");

    assert!(!s.remove_person(&owner, meena).unwrap(), "in the history: kept for it");
    assert!(!s.people().unwrap().iter().any(|p| p.user.id == meena), "off the list");
    assert!(s.sign_in("7391").is_err(), "and cannot sign in");
    let name: String = s.conn().query_row("SELECT name FROM users WHERE id = ?1", [meena], |r| r.get(0)).unwrap();
    assert_eq!(name, "Meena", "their name stays on what they did");
    assert!(s.remove_person(&owner, meena).is_err(), "already removed");

    // Never yourself, never the first owner, and only an owner removes anyone.
    assert!(s.remove_person(&owner, owner.id).unwrap_err().to_string().contains("yourself"));
    let ravi = s.add_cashier(&owner, "Ravi", "2958").unwrap();
    let r = s.sign_in("2958").unwrap();
    assert!(s.remove_person(&r, owner.id).is_err());
    assert!(s.people().unwrap().iter().any(|p| p.user.id == ravi));
    let removed: i64 = s.conn().query_row("SELECT COUNT(*) FROM audit_events WHERE action = 'user.remove'", [], |r| r.get(0)).unwrap();
    assert_eq!(removed, 2);
}
