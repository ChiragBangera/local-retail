//! Customers and vendors from a spreadsheet: checked first, nothing saved while a row is
//! wrong, rows already in the shop left alone (old dues included), and the rest saved with
//! their old dues in the books.

mod common;
use common::SignInByPin;

use retail_domain::Paise;
use retail_domain::accounting::acct;
use retail_store::import_parties::{CUSTOMER_TEMPLATE, PartyKind, VENDOR_TEMPLATE};
use retail_store::parties::{CustomerInput, VendorInput};
use retail_store::setup::{CompanySetup, User};
use retail_store::{Store, StoreError};

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn setup() -> (Store, User) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    (s, owner)
}

fn count(s: &Store, table: &str) -> i64 {
    s.conn().query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap()
}

#[test]
fn customers_are_checked_then_imported_once() {
    let (mut s, owner) = setup();
    let suma = s.save_customer(&owner, None, &CustomerInput { name: "Suma Hegde".into(), phone: "9844400112".into(), ..Default::default() }).unwrap();

    // The template itself imports: Suma is already in the shop, so only Lakshmi is new.
    let check = s.check_party_import(PartyKind::Customers, CUSTOMER_TEMPLATE).unwrap();
    assert!(check.errors.is_empty(), "{:?}", check.errors);
    assert_eq!(check.new_rows, ["Lakshmi Rao, owes ₹1,500.00"]);
    assert_eq!(check.skipped, ["Row 3: Suma Hegde (9844400112) is already in the shop"]);
    assert_eq!((check.dues, check.with_dues), (rs(1_500), 1));
    assert!(!check.imported);
    assert_eq!(count(&s, "customers"), 1, "checking saves nothing");

    // Every mistake is listed by row and nothing is saved.
    let bad = "Name,Mobile No.,Birthday,Old dues,GSTIN
Ravi,98450,,,
Meena,9845011111,31 Feb,,
Asha,+91 98450 22222,,-200,
,9845033333,,,
Kiran,9845044444,,abc,
Bhavya,9845055555,,,29AAAAA0000A1ZX
Deepa,9845066666,,,
Deepa Rao,09845066666,,,
";
    let rep = s.import_parties_csv(&owner, PartyKind::Customers, bad).unwrap();
    assert!(!rep.imported);
    let joined = rep.errors.join("\n");
    for want in [
        "Row 2: Ravi – mobile '98450' is not a 10-digit number",
        "Row 3: Meena – birthday '31 Feb' is not a day and month",
        "Row 4: Asha – old dues '-200' are below zero",
        "Row 5: the name is empty",
        "Row 6: Kiran – old dues 'abc' is not an amount",
        "Row 7: Bhavya – GSTIN '29AAAAA0000A1ZX'",
        "Rows 8 and 9: the same mobile 9845066666 is in the file twice",
    ] {
        assert!(joined.contains(want), "missing {want:?} in:\n{joined}");
    }
    assert_eq!(count(&s, "customers"), 1);

    // A cashier cannot import (old dues go into the books).
    s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = s.sign_in_pin("1357").unwrap();
    assert!(matches!(s.import_parties_csv(&cashier, PartyKind::Customers, CUSTOMER_TEMPLATE), Err(StoreError::NeedsApproval(_))));

    let good = "customer,phone,area,birthday,anniversary,dues,remarks
Lakshmi Rao,98450 12345,Kuvempunagar,12 Mar,05-12-2010,\"1,500\",Khata page 4
Suma H,9844400112,,,,700,
Nandini,,Gokulam,,,250.50,
";
    let rep = s.import_parties_csv(&owner, PartyKind::Customers, good).unwrap();
    assert!(rep.imported, "{:?}", rep.errors);
    assert_eq!(rep.new_rows, ["Lakshmi Rao, owes ₹1,500.00", "Nandini, owes ₹250.50"]);
    assert_eq!(rep.skipped, ["Row 3: Suma H (9844400112) is already in the shop as Suma Hegde; its old dues of ₹700.00 were not added"]);
    assert_eq!(count(&s, "customers"), 3);
    let lakshmi = s.customer_by_phone("9845012345").unwrap().unwrap();
    assert_eq!(lakshmi.dues, rs(1_500));
    let p = s.customer_profile(lakshmi.id).unwrap();
    assert_eq!((p.area.as_str(), p.birthday.as_str(), p.anniversary.as_str()), ("Kuvempunagar", "03-12", "2010-12-05"));
    assert_eq!(s.customer(suma).unwrap().dues, Paise::ZERO, "Suma's dues were left alone");
    assert_eq!(s.account_balance(acct::RECEIVABLES).unwrap(), rs(1_500) + Paise(25_050));
    assert!(s.books_balance().unwrap());

    // The same file again adds nothing: everyone is already in the shop.
    let again = s.import_parties_csv(&owner, PartyKind::Customers, good).unwrap();
    assert!(again.new_rows.is_empty() && !again.imported);
    assert_eq!(again.skipped.len(), 3);
    assert!(again.skipped[2].starts_with("Row 4: Nandini is already in the shop"), "{:?}", again.skipped);
    assert_eq!(s.account_balance(acct::RECEIVABLES).unwrap(), rs(1_500) + Paise(25_050));

    // The accountant's session changes nothing.
    s.set_read_only(true);
    assert!(s.import_parties_csv(&owner, PartyKind::Customers, "name,mobile\nNew one,9845077777\n").is_err());
    s.set_read_only(false);
    assert_eq!(count(&s, "customers"), 3);
}

#[test]
fn vendors_need_a_state_and_bring_their_dues() {
    let (mut s, owner) = setup();
    s.save_vendor(&owner, None, &VendorInput { name: "METRO APPAREL".into(), state_code: "29".into(), ..Default::default() }).unwrap();

    let check = s.check_party_import(PartyKind::Vendors, VENDOR_TEMPLATE).unwrap();
    assert!(check.errors.is_empty(), "{:?}", check.errors);
    assert_eq!(check.new_rows, ["Surat Sarees"]);
    assert_eq!(check.skipped, ["Row 2: Metro Apparel is already in the shop; its old dues of ₹25,000.00 were not added"]);

    let bad = "vendor,state,payment days,old dues
Kanchi Silks,,,
Bombay Dyeing,Atlantis,,
Raymond,Maharashtra,thirty,
Raymond,27,30,
";
    let rep = s.import_parties_csv(&owner, PartyKind::Vendors, bad).unwrap();
    let joined = rep.errors.join("\n");
    for want in [
        "Row 2: Kanchi Silks – needs the vendor's state (or GSTIN)",
        "Row 3: Bombay Dyeing – state 'Atlantis' is not an Indian state",
        "Row 4: Raymond – payment days 'thirty' is not a number of days",
    ] {
        assert!(joined.contains(want), "missing {want:?} in:\n{joined}");
    }
    assert_eq!(count(&s, "vendors"), 1);

    let good = "name,mobile,state,payment days,old dues,note
Kanchi Silks,9443012345,Tamil Nadu,45,\"₹48,000\",Wedding sarees
Surat Sarees,9824012345,24,30,,
metro  apparel,,Karnataka,,5000,
";
    let rep = s.import_parties_csv(&owner, PartyKind::Vendors, good).unwrap();
    assert!(rep.imported, "{:?}", rep.errors);
    assert_eq!(rep.new_rows, ["Kanchi Silks, is owed ₹48,000.00", "Surat Sarees"]);
    assert_eq!(rep.skipped.len(), 1);
    let kanchi = s.vendors("Kanchi").unwrap().into_iter().next().unwrap();
    assert_eq!((kanchi.state_code.as_str(), kanchi.payment_terms_days), ("33", 45));
    assert_eq!(s.account_balance(acct::PAYABLES).unwrap(), rs(-48_000));
    assert_eq!(s.account_balance(acct::OPENING_BALANCE).unwrap(), rs(48_000));
    assert!(s.books_balance().unwrap());
    let audit: String = s.conn().query_row("SELECT detail FROM audit_events WHERE action = 'import.vendors'", [], |r| r.get(0)).unwrap();
    assert_eq!(audit, "2 added, 1 already in the shop, old dues 48000.00");
}
