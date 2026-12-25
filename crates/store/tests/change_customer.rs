//! Who a bill or a stitching order is for, put right after it was made: a name or mobile typed
//! wrong, a bill made for the wrong person, or a walk-in. No amount changes.

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::bank::{BankAccountInput, NotPaid, UpiIdInput};
use retail_store::change_customer::{Doc, WhoFix};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::{fmt_date, today};
use retail_store::customers::{ListKind, ListQuery};
use retail_store::parties::{CustomerInput, VendorInput};
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, FinalizedSale, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::tailoring::{JobInput, OrderList, TailoringOrderInput};
use retail_store::{Store, StoreError};

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}

struct Shop {
    s: Store,
    owner: User,
    cashier: User,
    /// A shirt at ₹1,000.
    vid: i64,
}

fn shop() -> Shop {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "Demo Silks".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(
            &owner,
            &ProductInput {
                sub_item: String::new(),
                item: "Shirt".into(), model: String::new(),
                brand: String::new(),
                department: String::new(),
                category: String::new(),
                kind: ProductKind::Garment,
                hsn: "620520".into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![],
                variants: vec![VariantInput { size: "M".into(), color: "Blue".into(), price: rs(1_000), mrp: rs(1_000), ..Default::default() }],
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "Metro Apparel".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: "MA-1".into(),
        bill_date: today(),
        received_date: today(),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(60), rate: rs(500), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
    };
    let bill = s.save_purchase_draft(&owner, None, &draft).unwrap();
    s.post_purchase(&owner, bill, &[]).unwrap();
    let first = s.bank_accounts().unwrap()[0].id;
    let second = s.add_bank_account(&owner, &BankAccountInput { name: "Second bank".into(), ..Default::default() }).unwrap();
    let upi = |s: &mut Store, bank: i64, id: &str| s.add_upi_id(&owner, &UpiIdInput { bank_account_id: bank, upi_id: id.into(), payee_name: "Demo Silks".into(), business: true, direct: true, merchant_code: String::new(), cashier_allowed: true }).unwrap();
    upi(&mut s, first, "demosilks@one");
    upi(&mut s, second, "demosilks@two");
    let cid = s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = User { id: cid, name: "Ravi".into(), role: "cashier".into() };
    Shop { s, owner, cashier, vid }
}

fn person(name: &str, phone: &str) -> Option<CartCustomer> {
    Some(CartCustomer { name: name.into(), phone: phone.into(), ..Default::default() })
}

fn cart(s: &Store, vid: i64, qty: i64, customer: Option<CartCustomer>) -> Cart {
    let v = s.variant(vid).unwrap();
    Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::None, rate_override_bps: None }],
        customer,
        ..Default::default()
    }
}

fn checkout(payments: Vec<(PaymentMode, Paise)>, upi_waiting: Paise) -> Checkout {
    Checkout { payments, client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO, upi_id: None, upi_waiting }
}

/// `qty` shirts at ₹1,000 with `cash` paid now and the rest left.
fn part_paid(s: &mut Store, user: &User, vid: i64, qty: i64, cash: Paise, customer: Option<CartCustomer>) -> FinalizedSale {
    let c = cart(s, vid, qty, customer);
    let pays = if cash.is_zero() { vec![] } else { vec![(PaymentMode::Cash, cash)] };
    s.finalize_sale(user, &c, &checkout(pays, Paise::ZERO)).unwrap()
}

fn id_of(s: &Store, phone: &str) -> i64 {
    s.customer_by_phone(phone).unwrap().unwrap().id
}

fn days_ago(s: &Store, invoice: i64, days: i64) {
    s.conn().execute("UPDATE sales_invoices SET date = ?1 WHERE id = ?2", rusqlite::params![fmt_date(today() - time::Duration::days(days)), invoice]).unwrap();
}

fn left(s: &Store, invoice: i64) -> Paise {
    s.bill_still_to_pay(invoice).unwrap().left
}

fn returned(s: &mut Store, user: &User, invoice: i64, qty: i64, settlement: Settlement) -> retail_store::returns::ReturnResult {
    let line = s.return_info(invoice).unwrap().lines[0].line_id;
    s.post_return(
        user,
        &ReturnRequest {
            invoice_id: invoice,
            lines: vec![(line, Qty::units(qty))],
            reason: "Size does not fit".into(),
            destination: Destination::Available,
            settlement,
            client_key: new_client_key(),
            late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
        },
    )
    .unwrap()
}

fn why(owner: &User) -> OwnerOverride {
    OwnerOverride { owner: owner.clone(), reason: "Test".into() }
}

/// Everything that says what a customer owes agrees with the bills listed one by one.
fn agrees(s: &Store, owner: &User, cid: i64) {
    let list = s.unpaid_charges(cid).unwrap();
    let sum: Paise = list.iter().map(|u| u.left).sum();
    assert_eq!(s.customer(cid).unwrap().dues, sum, "the customer's dues");
    let ageing = s.dues_ageing(false, today()).unwrap().into_iter().find(|r| r.party_id == cid);
    assert_eq!(ageing.as_ref().map(|r| r.total).unwrap_or(Paise::ZERO), sum, "dues by age");
    assert_eq!(ageing.map(|r| r.oldest), list.first().map(|u| fmt_date(u.date)), "the oldest day");
    let owes = s.customer_list(owner, &ListQuery { kind: ListKind::Owes, detail: retail_store::details::Detail::Item, value: String::new(), months: 0 }).unwrap().into_iter().find(|c| c.id == cid);
    assert_eq!(owes.map(|c| c.amount).unwrap_or(Paise::ZERO), sum, "the list of who owes");
    assert_eq!(s.customer_profile(cid).unwrap().oldest_due, list.first().map(|u| fmt_date(u.date)));
    for b in s.customer_invoices(cid).unwrap().into_iter().filter(|b| b.status == "final") {
        let on_list = list.iter().find(|u| u.invoice_id == Some(b.id)).map(|u| u.left).unwrap_or(Paise::ZERO);
        assert_eq!((b.due, left(s, b.id), s.invoice(b.id).unwrap().left), (on_list, on_list, on_list), "bill {}", b.number);
    }
}

/// The customer record as the change takes it.
fn to(s: &Store, phone: &str) -> WhoFix {
    WhoFix::Other(CartCustomer { id: Some(id_of(s, phone)), ..Default::default() })
}

fn new_person(s: &mut Store, owner: &User, name: &str, phone: &str) -> i64 {
    s.save_customer(owner, None, &CustomerInput { name: name.into(), phone: phone.into(), ..Default::default() }).unwrap()
}

fn correct(name: &str, phone: &str) -> WhoFix {
    WhoFix::Correct { name: name.into(), phone: phone.into() }
}

/// What must never move when only the customer changes.
fn figures(s: &Store) -> (Paise, i64, Paise, Paise) {
    let journals: i64 = s.conn().query_row("SELECT COUNT(*) FROM journals", [], |r| r.get(0)).unwrap();
    let day = s.today_summary().unwrap();
    (s.account_balance(acct::RECEIVABLES).unwrap(), journals, day.sales_total, s.tailoring_balance(acct::RECEIVABLES).unwrap())
}

fn refused<T: std::fmt::Debug>(r: Result<T, StoreError>, words: &str) {
    match r {
        Err(StoreError::Invalid(m)) => assert!(m.contains(words), "said: {m}"),
        other => panic!("expected to be refused with {words:?}: {other:?}"),
    }
}

/// Asha's bill for ₹1,000 with ₹300 paid; Meena is a customer too.
fn asha_and_meena(sh: &mut Shop) -> (i64, i64, i64) {
    let b = part_paid(&mut sh.s, &sh.cashier, sh.vid, 1, rs(300), person("Asha Rao", "9876543210"));
    let meena = new_person(&mut sh.s, &sh.owner, "Meena Shetty", "9000000001");
    (b.invoice_id, id_of(&sh.s, "9876543210"), meena)
}

#[test]
fn a_name_or_mobile_typed_wrong_is_put_right() {
    let mut sh = shop();
    let (bill, asha, _) = asha_and_meena(&mut sh);
    let Shop { mut s, owner, cashier, vid } = sh;
    let other = part_paid(&mut s, &cashier, vid, 1, rs(1_000), person("Asha Rao", "9876543210"));
    s.conn().execute("UPDATE customers SET gstin = '29BBBBB0000B1ZP', address = '4 Temple Road', notes = 'Likes silk' WHERE id = ?1", [asha]).unwrap();
    let before = figures(&s);

    assert!(matches!(s.change_customer(&cashier, Doc::Bill(bill), &correct("Aasha Rao", "9876543211")), Err(StoreError::NeedsApproval(_))));
    refused(s.change_customer(&owner, Doc::Bill(bill), &correct("", "9876543211")), "name");
    refused(s.change_customer(&owner, Doc::Bill(bill), &correct("Aasha", "98765")), "10-digit");
    // Someone else's mobile names them, and says what to do instead.
    refused(s.change_customer(&owner, Doc::Bill(bill), &correct("Aasha", "9000000001")), "Meena Shetty");
    assert_eq!(s.customer(asha).unwrap().phone, "9876543210", "nothing is half done");

    s.change_customer(&owner, Doc::Bill(bill), &correct("aasha rao", "+91 98765 43211")).unwrap();
    let c = s.customer(asha).unwrap();
    assert_eq!((c.name.as_str(), c.phone.as_str()), ("Aasha Rao", "9876543211"));
    assert_eq!((c.gstin.as_str(), c.address.as_str(), c.notes.as_str()), ("29BBBBB0000B1ZP", "4 Temple Road", "Likes silk"), "the rest of the record stays");
    let d = s.invoice(bill).unwrap();
    assert_eq!((d.customer_name.as_str(), d.customer_phone.as_str(), d.left), ("Aasha Rao", "9876543211", rs(700)));
    assert_eq!(s.invoice(other.invoice_id).unwrap().customer_name, "Asha Rao", "another bill keeps the name it was printed with");
    assert_eq!(figures(&s), before);
    agrees(&s, &owner, asha);

    // The mobile taken off: they are still the customer.
    s.change_customer(&owner, Doc::Bill(bill), &correct("Aasha Rao", "")).unwrap();
    assert_eq!((s.customer(asha).unwrap().phone.as_str(), s.invoice(bill).unwrap().customer_phone.as_str()), ("", ""));
    agrees(&s, &owner, asha);

    // Recorded, with the old and the new; saving with nothing changed records nothing.
    let told = s.customer_changes(Doc::Bill(bill)).unwrap();
    assert_eq!(told.len(), 2);
    assert_eq!((told[1].from.as_str(), told[1].to.as_str(), told[1].who.as_str()), ("Asha Rao 9876543210", "Aasha Rao 9876543211", "O"));
    s.change_customer(&owner, Doc::Bill(bill), &correct("Aasha Rao", "")).unwrap();
    assert_eq!(s.customer_changes(Doc::Bill(bill)).unwrap().len(), 2);
    healthy(&s);
}

#[test]
fn a_bill_catching_up_with_the_customers_own_page_says_what_it_said() {
    let mut sh = shop();
    let (bill, asha, _) = asha_and_meena(&mut sh);
    let Shop { mut s, owner, .. } = sh;
    s.save_customer(&owner, Some(asha), &CustomerInput { name: "Aasha Rao".into(), phone: "9876543211".into(), ..Default::default() }).unwrap();
    s.change_customer(&owner, Doc::Bill(bill), &correct("Aasha Rao", "9876543211")).unwrap();
    assert_eq!(s.invoice(bill).unwrap().customer_name, "Aasha Rao");
    let told = s.customer_changes(Doc::Bill(bill)).unwrap();
    assert_eq!((told[0].from.as_str(), told[0].to.as_str()), ("Asha Rao 9876543210", "Aasha Rao 9876543211"));
}

#[test]
fn a_part_paid_bill_moves_with_what_was_paid_on_it() {
    let mut sh = shop();
    let (bill, asha, meena) = asha_and_meena(&mut sh);
    let Shop { mut s, owner, cashier, vid } = sh;
    let hers = part_paid(&mut s, &cashier, vid, 1, rs(100), person("Asha Rao", "9876543210"));
    days_ago(&s, bill, 10);
    s.receive_bill_due(&cashier, bill, PaymentMode::Cash, rs(200), None).unwrap();
    assert_eq!((left(&s, bill), left(&s, hers.invoice_id)), (rs(500), rs(900)));
    let before = figures(&s);

    let check = s.customer_change_check(Doc::Bill(bill)).unwrap();
    assert_eq!((check.name.as_str(), check.phone.as_str(), check.left, check.blocked), ("Asha Rao", "9876543210", rs(500), None));
    s.change_customer(&owner, Doc::Bill(bill), &WhoFix::Other(CartCustomer { id: Some(meena), ..Default::default() })).unwrap();

    assert_eq!((s.customer(asha).unwrap().dues, s.customer(meena).unwrap().dues), (rs(900), rs(500)));
    assert_eq!((left(&s, bill), left(&s, hers.invoice_id)), (rs(500), rs(900)));
    let d = s.invoice(bill).unwrap();
    assert_eq!((d.customer_name.as_str(), d.customer_phone.as_str(), d.later.len(), d.on_account), ("Meena Shetty", "9000000001", 1, Paise::ZERO));
    assert_eq!(figures(&s), before, "receivables, entries and sales are as they were");
    for c in [asha, meena] {
        agrees(&s, &owner, c);
        let st = s.party_statement(false, c, today() - time::Duration::days(30), today()).unwrap();
        assert_eq!(st.closing, s.customer(c).unwrap().dues, "the statement");
    }
    // Meena pays what is left on it, and it is hers in every list.
    s.receive_bill_due(&cashier, bill, PaymentMode::Cash, rs(500), None).unwrap();
    assert_eq!((s.customer(asha).unwrap().dues, s.customer(meena).unwrap().dues), (rs(900), Paise::ZERO));
    let mine = |id: i64| s.customer_history(id).unwrap().into_iter().map(|h| h.what).collect::<Vec<_>>();
    assert_eq!((mine(asha).len(), mine(meena).len()), (1, 3), "one bill for Asha; the bill and its two payments for Meena");
    agrees(&s, &owner, meena);
    healthy(&s);
}

#[test]
fn money_paid_on_the_account_is_not_split() {
    let mut sh = shop();
    let (bill, asha, meena) = asha_and_meena(&mut sh);
    let Shop { mut s, owner, cashier, vid } = sh;
    s.receive_due(&cashier, asha, PaymentMode::Cash, rs(200), "").unwrap();
    assert_eq!(left(&s, bill), rs(500));
    let check = s.customer_change_check(Doc::Bill(bill)).unwrap();
    assert!(check.move_blocked.as_deref().is_some_and(|w| w.contains("₹200") && w.contains("Asha Rao")), "{check:?}");
    refused(s.change_customer(&owner, Doc::Bill(bill), &WhoFix::Other(CartCustomer { id: Some(meena), ..Default::default() })), "Correct the name");
    assert_eq!(s.customer(meena).unwrap().dues, Paise::ZERO);
    // A spelling can still be put right.
    s.change_customer(&owner, Doc::Bill(bill), &correct("Aasha Rao", "9876543210")).unwrap();
    // A later bill the account money has not reached moves.
    let later = part_paid(&mut s, &cashier, vid, 1, rs(600), person("Aasha Rao", "9876543210"));
    s.change_customer(&owner, Doc::Bill(later.invoice_id), &to(&s, "9000000001")).unwrap();
    assert_eq!((s.customer(asha).unwrap().dues, s.customer(meena).unwrap().dues), (rs(500), rs(400)));
    agrees(&s, &owner, asha);
    agrees(&s, &owner, meena);
    healthy(&s);
}

#[test]
fn collected_on_the_bill_in_full_it_still_moves() {
    let mut sh = shop();
    let (bill, asha, meena) = asha_and_meena(&mut sh);
    let Shop { mut s, owner, cashier, .. } = sh;
    s.receive_bill_due(&cashier, bill, PaymentMode::Cash, rs(700), None).unwrap();
    let before = figures(&s);
    s.change_customer(&owner, Doc::Bill(bill), &to(&s, "9000000001")).unwrap();
    assert_eq!((s.customer(asha).unwrap().dues, s.customer(meena).unwrap().dues, left(&s, bill)), (Paise::ZERO, Paise::ZERO, Paise::ZERO));
    // And on to a walk-in: nothing is left on it.
    s.change_customer(&owner, Doc::Bill(bill), &WhoFix::WalkIn).unwrap();
    let d = s.invoice(bill).unwrap();
    assert_eq!((d.customer_name.as_str(), d.customer_phone.as_str(), d.left, d.later.len()), ("Walk-in customer", "", Paise::ZERO, 1));
    assert_eq!(s.today_summary().unwrap().due_collected, rs(700));
    assert_eq!(figures(&s), before);
    agrees(&s, &owner, meena);
    healthy(&s);
}

#[test]
fn walk_in_to_a_customer_and_back() {
    let mut sh = shop();
    new_person(&mut sh.s, &sh.owner, "Meena Shetty", "9000000001");
    let Shop { mut s, owner, cashier, vid } = sh;
    let b = part_paid(&mut s, &cashier, vid, 1, rs(1_000), None).invoice_id;
    assert_eq!(s.customer_change_check(Doc::Bill(b)).unwrap().name, "");
    refused(s.change_customer(&owner, Doc::Bill(b), &WhoFix::WalkIn), "already");
    // Someone new needs a name and a mobile.
    refused(s.change_customer(&owner, Doc::Bill(b), &WhoFix::Other(person("Suma", "").unwrap())), "10-digit mobile");
    refused(s.change_customer(&owner, Doc::Bill(b), &WhoFix::Other(person("", "9000000002").unwrap())), "name");
    s.change_customer(&owner, Doc::Bill(b), &WhoFix::Other(person("suma k", "9000000002").unwrap())).unwrap();
    let suma = id_of(&s, "9000000002");
    assert_eq!((s.customer(suma).unwrap().name.as_str(), s.customer_bills(suma).unwrap().len()), ("Suma K", 1));
    let party: Vec<(String, Option<i64>)> = {
        let mut st = s.conn().prepare("SELECT party_type, party_id FROM payments WHERE doc_id = ?1 AND doc_type = 'sale'").unwrap();
        st.query_map([b], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(Result::unwrap).collect()
    };
    assert_eq!(party, [("customer".to_string(), Some(suma))]);
    refused(s.change_customer(&owner, Doc::Bill(b), &to(&s, "9000000002")), "already");
    // A mobile a customer has is that customer, whatever name was typed with it.
    s.change_customer(&owner, Doc::Bill(b), &WhoFix::Other(person("Someone", "9000000001").unwrap())).unwrap();
    assert_eq!(s.invoice(b).unwrap().customer_name, "Meena Shetty");
    s.change_customer(&owner, Doc::Bill(b), &WhoFix::WalkIn).unwrap();
    assert!(s.customer_bills(id_of(&s, "9000000001")).unwrap().is_empty());
    assert!(!s.cart_for_edit(b).unwrap().customer.is_some_and(|c| c.id.is_some()), "Edit bill sees a walk-in");

    // Never with money left to pay.
    let due = part_paid(&mut s, &cashier, vid, 1, rs(300), person("Suma K", "9000000002")).invoice_id;
    refused(s.change_customer(&owner, Doc::Bill(due), &WhoFix::WalkIn), "₹700");
    healthy(&s);
}

#[test]
fn a_customer_without_a_mobile_and_a_bill_with_only_a_name() {
    let mut sh = shop();
    let nomobile = new_person(&mut sh.s, &sh.owner, "Kamala", "");
    let (bill, asha, _) = asha_and_meena(&mut sh);
    let Shop { mut s, owner, cashier, vid } = sh;
    s.change_customer(&owner, Doc::Bill(bill), &WhoFix::Other(CartCustomer { id: Some(nomobile), ..Default::default() })).unwrap();
    let d = s.invoice(bill).unwrap();
    assert_eq!((d.customer_name.as_str(), d.customer_phone.as_str()), ("Kamala", ""));
    assert_eq!((s.customer(asha).unwrap().dues, s.customer(nomobile).unwrap().dues), (Paise::ZERO, rs(700)));
    // A bill made with a name and no mobile is on no customer: the name is put right on it.
    let b = part_paid(&mut s, &cashier, vid, 1, rs(1_000), person("Gta", "")).invoice_id;
    s.change_customer(&owner, Doc::Bill(b), &correct("Gita", "")).unwrap();
    assert_eq!(s.invoice(b).unwrap().customer_name, "Gita");
    // With a mobile, she becomes a customer.
    s.change_customer(&owner, Doc::Bill(b), &correct("Gita", "9000000003")).unwrap();
    assert_eq!(s.customer_bills(id_of(&s, "9000000003")).unwrap().len(), 1);
    agrees(&s, &owner, nomobile);
    healthy(&s);
}

#[test]
fn an_edited_bill_moves_with_its_old_versions() {
    let mut sh = shop();
    let (bill, asha, meena) = asha_and_meena(&mut sh);
    let Shop { mut s, owner, .. } = sh;
    let mut c = s.cart_for_edit(bill).unwrap();
    c.lines[0].qty = Qty::units(2).0;
    let now = s.edit_bill(&owner, bill, &c, &checkout(vec![(PaymentMode::Cash, rs(200))], Paise::ZERO), "One more").unwrap().sale.invoice_id;
    assert_eq!(left(&s, now), rs(1_500));
    refused(s.change_customer(&owner, Doc::Bill(bill), &to(&s, "9000000001")), "old version");
    s.change_customer(&owner, Doc::Bill(now), &to(&s, "9000000001")).unwrap();
    let still: i64 = s.conn().query_row("SELECT (SELECT COUNT(*) FROM sales_invoices WHERE customer_id = ?1) + (SELECT COUNT(*) FROM payments WHERE party_type = 'customer' AND party_id = ?1)", [asha], |r| r.get(0)).unwrap();
    assert_eq!(still, 0, "nothing of the bill is left with Asha");
    assert_eq!((s.customer(meena).unwrap().dues, left(&s, now)), (rs(1_500), rs(1_500)));
    // It is still edited and cancelled as any bill, for its new customer.
    let mut c = s.cart_for_edit(now).unwrap();
    assert_eq!(c.customer.as_ref().and_then(|x| x.id), Some(meena));
    c.lines[0].qty = Qty::units(1).0;
    let last = s.edit_bill(&owner, now, &c, &checkout(vec![], Paise::ZERO), "").unwrap().sale.invoice_id;
    assert_eq!(s.customer(meena).unwrap().dues, rs(500));
    // Correcting the name leaves the old versions as they were printed.
    s.change_customer(&owner, Doc::Bill(last), &correct("Mina Shetty", "9000000001")).unwrap();
    let names: Vec<String> = { let mut st = s.conn().prepare("SELECT DISTINCT customer_name FROM sales_invoices WHERE edited_into IS NOT NULL").unwrap(); st.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect() };
    assert_eq!(names, ["Meena Shetty"]);
    s.cancel_bill(&owner, last, &why(&owner)).unwrap();
    refused(s.change_customer(&owner, Doc::Bill(last), &correct("Meena", "9000000001")), "cancelled");
    agrees(&s, &owner, meena);
    healthy(&s);
}

#[test]
fn returns_and_exchange_credit_move_with_their_bill() {
    let mut sh = shop();
    let meena = new_person(&mut sh.s, &sh.owner, "Meena Shetty", "9000000001");
    let Shop { mut s, owner, cashier, vid } = sh;
    // Two shirts, ₹1,500 paid: one comes back, ₹500 off the dues and ₹500 as a credit.
    let b = part_paid(&mut s, &cashier, vid, 2, rs(1_500), person("Asha Rao", "9876543210")).invoice_id;
    let asha = id_of(&s, "9876543210");
    returned(&mut s, &owner, b, 1, Settlement::ExchangeCredit);
    let credit = s.open_credits(Some(asha)).unwrap();
    assert_eq!((credit.len(), credit[0].left(), left(&s, b)), (1, rs(500), Paise::ZERO));
    let before = figures(&s);
    refused(s.change_customer(&owner, Doc::Bill(b), &WhoFix::WalkIn), "came back");
    s.change_customer(&owner, Doc::Bill(b), &to(&s, "9000000001")).unwrap();
    assert!(s.open_credits(Some(asha)).unwrap().is_empty());
    assert_eq!(s.open_credits(Some(meena)).unwrap()[0].left(), rs(500));
    assert_eq!((s.customer(asha).unwrap().dues, s.customer(meena).unwrap().dues), (Paise::ZERO, Paise::ZERO));
    assert_eq!(figures(&s), before);
    agrees(&s, &owner, meena);
    // Undone, what it took off the dues comes back on Meena, not Asha.
    s.undo_exchange(&owner, credit[0].id).unwrap();
    assert_eq!((s.customer(asha).unwrap().dues, s.customer(meena).unwrap().dues, left(&s, b)), (Paise::ZERO, rs(500), rs(500)));
    agrees(&s, &owner, asha);
    agrees(&s, &owner, meena);
    healthy(&s);
}

#[test]
fn a_return_that_paid_the_old_customers_other_bill_stays() {
    let mut sh = shop();
    new_person(&mut sh.s, &sh.owner, "Meena Shetty", "9000000001");
    let Shop { mut s, owner, cashier, vid } = sh;
    let due = part_paid(&mut s, &cashier, vid, 2, rs(300), person("Asha Rao", "9876543210")).invoice_id;
    let asha = id_of(&s, "9876543210");
    // A bill paid in full, whose return came off what Asha owed on the other one.
    let paid = part_paid(&mut s, &cashier, vid, 1, rs(1_000), person("Asha Rao", "9876543210")).invoice_id;
    returned(&mut s, &owner, paid, 1, Settlement::ReduceDues);
    assert_eq!(s.customer(asha).unwrap().dues, rs(700));
    refused(s.change_customer(&owner, Doc::Bill(paid), &to(&s, "9000000001")), "came back");
    refused(s.change_customer(&owner, Doc::Bill(due), &to(&s, "9000000001")), "already paid");
    agrees(&s, &owner, asha);
    healthy(&s);
}

#[test]
fn a_credit_the_bill_used_follows_when_the_bill_named_its_owner() {
    let mut sh = shop();
    let meena = new_person(&mut sh.s, &sh.owner, "Meena Shetty", "9000000001");
    let Shop { mut s, owner, cashier, vid } = sh;
    // A walk-in's three shirts come back; a one-shirt bill for "Asha" uses ₹1,000 of the ₹3,000.
    let walk = part_paid(&mut s, &cashier, vid, 3, rs(3_000), None).invoice_id;
    returned(&mut s, &owner, walk, 3, Settlement::ExchangeCredit);
    let id = s.open_credits(None).unwrap()[0].id;
    let mut c = cart(&s, vid, 1, person("Asha Rao", "9876543210"));
    c.credits = vec![id];
    let b = s.finalize_sale(&cashier, &c, &checkout(vec![], Paise::ZERO)).unwrap().invoice_id;
    let asha = id_of(&s, "9876543210");
    assert_eq!(s.open_credits(Some(asha)).unwrap()[0].left(), rs(2_000));
    refused(s.change_customer(&owner, Doc::Bill(b), &WhoFix::WalkIn), "credit");
    s.change_customer(&owner, Doc::Bill(b), &to(&s, "9000000001")).unwrap();
    assert_eq!((s.open_credits(Some(asha)).unwrap().len(), s.open_credits(Some(meena)).unwrap()[0].left()), (0, rs(2_000)));
    healthy(&s);
}

#[test]
fn a_bill_waiting_for_upi_moves_and_is_settled_for_its_new_customer() {
    let mut sh = shop();
    let meena = new_person(&mut sh.s, &sh.owner, "Meena Shetty", "9000000001");
    let Shop { mut s, owner, cashier, vid } = sh;
    let c = cart(&s, vid, 1, person("Asha Rao", "9876543210"));
    let b = s.finalize_sale(&cashier, &c, &checkout(vec![], rs(1_000))).unwrap().invoice_id;
    let asha = id_of(&s, "9876543210");
    s.change_customer(&owner, Doc::Bill(b), &to(&s, "9000000001")).unwrap();
    let w = s.upi_waiting().unwrap();
    assert_eq!((w.len(), w[0].customer_name.as_str()), (1, "Meena Shetty"));
    s.upi_not_paid(&owner, w[0].id, &NotPaid::Dues { name: String::new(), phone: String::new(), approval: None }).unwrap();
    assert_eq!((s.customer(asha).unwrap().dues, s.customer(meena).unwrap().dues), (Paise::ZERO, rs(1_000)));
    agrees(&s, &owner, meena);
    healthy(&s);
}

#[test]
fn what_would_change_the_gst_is_refused() {
    let mut sh = shop();
    let (bill, _, _) = asha_and_meena(&mut sh);
    let Shop { mut s, owner, .. } = sh;
    let away = s.save_customer(&owner, None, &CustomerInput { name: "Biju".into(), phone: "9000000004".into(), state_code: "32".into(), ..Default::default() }).unwrap();
    refused(s.change_customer(&owner, Doc::Bill(bill), &to(&s, "9000000004")), "Kerala");
    let firm = s.save_customer(&owner, None, &CustomerInput { name: "Demo Uniforms".into(), phone: "9000000005".into(), gstin: "29BBBBB0000B1ZP".into(), ..Default::default() });
    if let Ok(id) = firm {
        refused(s.change_customer(&owner, Doc::Bill(bill), &WhoFix::Other(CartCustomer { id: Some(id), ..Default::default() })), "GSTIN");
    } else {
        panic!("the made-up GSTIN is not valid: {firm:?}");
    }
    // One in the shop's own state is fine.
    s.save_customer(&owner, Some(away), &CustomerInput { name: "Biju".into(), phone: "9000000004".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    s.change_customer(&owner, Doc::Bill(bill), &to(&s, "9000000004")).unwrap();
    assert_eq!(s.invoice(bill).unwrap().customer_state, "29");
    healthy(&s);
}

#[test]
fn a_removed_customer_is_not_changed_or_chosen() {
    let mut sh = shop();
    let meena = new_person(&mut sh.s, &sh.owner, "Meena Shetty", "9000000001");
    let Shop { mut s, owner, cashier, vid } = sh;
    let b = part_paid(&mut s, &cashier, vid, 1, rs(1_000), person("Asha Rao", "9876543210")).invoice_id;
    let hers = part_paid(&mut s, &cashier, vid, 1, rs(1_000), person("Meena Shetty", "9000000001")).invoice_id;
    s.remove_customer(&owner, meena).unwrap();
    refused(s.change_customer(&owner, Doc::Bill(b), &WhoFix::Other(CartCustomer { id: Some(meena), ..Default::default() })), "removed");
    refused(s.change_customer(&owner, Doc::Bill(hers), &correct("Meena", "9000000001")), "removed");
    assert!(s.customer_change_check(Doc::Bill(hers)).unwrap().blocked.is_some_and(|w| w.contains("removed")));
    assert!(s.change_customer(&owner, Doc::Bill(9_999), &WhoFix::WalkIn).is_err());
}

fn order(s: &mut Store, user: &User, customer: CartCustomer, bust: &str, charge: i64, advance: i64) -> i64 {
    s.create_tailoring_order(
        user,
        &TailoringOrderInput {
            customer,
            due_on: Some(today() + time::Duration::days(5)),
            jobs: vec![JobInput { job_type: "Blouse".into(), fabric_source: "customer".into(), charge: rs(charge), measurements: vec![("Bust".into(), bust.into())], ..Default::default() }],
            advance: if advance > 0 { vec![(PaymentMode::Cash, rs(advance))] } else { vec![] },
            ..Default::default()
        },
    )
    .unwrap()
    .0
}

#[test]
fn a_stitching_order_moves_with_its_bill_money_and_measurements() {
    let mut sh = shop();
    let meena = new_person(&mut sh.s, &sh.owner, "Meena Shetty", "9000000001");
    let Shop { mut s, owner, .. } = sh;
    let old = order(&mut s, &owner, person("Asha Rao", "9876543210").unwrap(), "32", 500, 0);
    let asha = id_of(&s, "9876543210");
    s.conn().execute("UPDATE customer_measurements SET taken_on = date(taken_on, '-30 day')", []).unwrap();
    s.conn().execute("UPDATE tailoring_orders SET booked_on = date(booked_on, '-30 day')", []).unwrap();
    let o = order(&mut s, &owner, CartCustomer { id: Some(asha), ..Default::default() }, "36", 600, 200);
    assert_eq!(s.customer(asha).unwrap().advance, rs(200));
    refused(s.change_customer(&owner, Doc::Order(o), &WhoFix::WalkIn), "name");

    // Still being stitched: the advance and what was measured go with it.
    s.change_customer(&owner, Doc::Order(o), &to(&s, "9000000001")).unwrap();
    assert_eq!((s.customer(asha).unwrap().advance, s.customer(meena).unwrap().advance), (Paise::ZERO, rs(200)));
    let bust = |s: &Store, id: i64| s.last_measurements(id, "Blouse").unwrap().map(|(_, m)| m[0].1.clone());
    assert_eq!((bust(&s, asha).as_deref(), bust(&s, meena).as_deref()), (Some("32"), Some("36")), "Asha keeps her own older measuring");
    assert_eq!(s.tailoring_order(o).unwrap().summary.customer_name, "Meena Shetty");
    assert!(s.tailoring_order(o).unwrap().events.iter().any(|(_, n, _)| n.contains("Asha Rao") && n.contains("Meena Shetty")));

    // Handed over with money left, then found to be Asha's after all: from the bill's side.
    let shop_before = (s.account_balance(acct::RECEIVABLES).unwrap(), s.customers("", true).unwrap().len());
    let bill = s.deliver_tailoring_order(&owner, o, &[(PaymentMode::Cash, rs(100))], &new_client_key()).unwrap().unwrap().invoice_id;
    s.collect_stitching_due(&owner, o, PaymentMode::Cash, rs(50), None).unwrap();
    let before = figures(&s);
    let check = s.customer_change_check(Doc::Bill(bill)).unwrap();
    assert_eq!((check.stitching, check.left, check.move_blocked), (true, rs(250), None));
    s.change_customer(&owner, Doc::Bill(bill), &to(&s, "9876543210")).unwrap();
    let d = s.tailoring_order(o).unwrap();
    assert_eq!((d.customer_id, d.summary.customer_phone.as_str(), d.summary.left), (Some(asha), "9876543210", rs(250)));
    assert_eq!(s.invoice(bill).unwrap().customer_name, "Asha Rao");
    let still: i64 = s.conn().query_row("SELECT COUNT(*) FROM payments WHERE party_id = ?1 AND party_type = 'customer'", [meena], |r| r.get(0)).unwrap();
    assert_eq!(still, 0);
    assert_eq!(figures(&s), before);
    s.collect_stitching_due(&owner, o, PaymentMode::Cash, rs(250), None).unwrap();
    assert!(s.tailoring_orders(OrderList::Owed, None, "").unwrap().is_empty());
    assert_eq!((s.account_balance(acct::RECEIVABLES).unwrap(), s.customers("", true).unwrap().len()), shop_before, "the shop's book has none of it");

    // Corrected on the order: the record, the order, its bill, and the other open order.
    s.change_customer(&owner, Doc::Order(o), &correct("Aasha Rao", "9876543211")).unwrap();
    assert_eq!(s.invoice(bill).unwrap().customer_phone, "9876543211");
    assert_eq!(s.tailoring_order(old).unwrap().summary.customer_phone, "9876543211");
    healthy(&s);
}

#[test]
fn a_measuring_moves_with_its_order_whatever_it_is_called_now() {
    use retail_store::tailoring::JobField;
    let mut sh = shop();
    let meena = new_person(&mut sh.s, &sh.owner, "Meena Shetty", "9000000001");
    let Shop { mut s, owner, .. } = sh;
    let o = order(&mut s, &owner, person("Asha Rao", "9876543210").unwrap(), "32", 500, 0);
    let asha = id_of(&s, "9876543210");
    let job = s.job_types().unwrap().into_iter().find(|j| j.name == "Blouse").unwrap();
    s.save_job_type(&owner, Some(job.id), "Blouse", rs(500), &[JobField { was: "Bust".into(), name: "Chest".into() }]).unwrap();
    s.change_customer(&owner, Doc::Order(o), &to(&s, "9000000001")).unwrap();
    assert_eq!(s.last_measurements(asha, "Blouse").unwrap(), None);
    assert_eq!(s.last_measurements(meena, "Blouse").unwrap().map(|(_, m)| m), Some(vec![("Chest".to_string(), "32".to_string())]));
}

#[test]
fn an_old_stitching_bill_among_the_shops_dues_is_guarded_like_a_bill() {
    let mut sh = shop();
    let meena = new_person(&mut sh.s, &sh.owner, "Meena Shetty", "9000000001");
    let Shop { mut s, owner, cashier, vid } = sh;
    let o = order(&mut s, &owner, person("Asha Rao", "9876543210").unwrap(), "32", 500, 0);
    let asha = id_of(&s, "9876543210");
    // From before the tailoring book: its bill is among the shop's dues.
    let b = part_paid(&mut s, &cashier, vid, 1, rs(600), person("Asha Rao", "9876543210")).invoice_id;
    s.conn().execute("UPDATE sales_invoices SET tailoring_order_id = ?1 WHERE id = ?2", [o, b]).unwrap();
    s.conn().execute("UPDATE tailoring_orders SET invoice_id = ?1, status = 'delivered', delivered_on = booked_on WHERE id = ?2", [b, o]).unwrap();
    s.receive_due(&cashier, asha, PaymentMode::Cash, rs(100), "").unwrap();
    refused(s.change_customer(&owner, Doc::Order(o), &to(&s, "9000000001")), "already paid");
    let later = part_paid(&mut s, &cashier, vid, 1, rs(1_000), None).invoice_id;
    assert!(later > b);
    s.conn().execute("DELETE FROM payments WHERE doc_type = 'due_receipt'", []).unwrap();
    s.change_customer(&owner, Doc::Order(o), &to(&s, "9000000001")).unwrap();
    assert_eq!((s.customer(asha).unwrap().dues, s.customer(meena).unwrap().dues), (Paise::ZERO, rs(400)));
}

#[test]
fn an_own_use_or_cancelled_order_has_no_customer_to_change() {
    let mut sh = shop();
    let meena = new_person(&mut sh.s, &sh.owner, "Meena Shetty", "9000000001");
    let Shop { mut s, owner, .. } = sh;
    let input = TailoringOrderInput { own_use: true, due_on: Some(today()), jobs: vec![JobInput { job_type: "Blouse".into(), fabric_source: "customer".into(), ..Default::default() }], ..Default::default() };
    let own = s.create_tailoring_order(&owner, &input).unwrap().0;
    refused(s.change_customer(&owner, Doc::Order(own), &to(&s, "9000000001")), "own use");
    let o = order(&mut s, &owner, CartCustomer { id: Some(meena), ..Default::default() }, "32", 500, 100);
    s.cancel_tailoring_order(&owner, o, "Changed her mind", PaymentMode::Cash).unwrap();
    refused(s.change_customer(&owner, Doc::Order(o), &correct("Mina", "9000000001")), "cancelled");
    healthy(&s);
}

#[test]
fn a_new_mobile_on_the_customers_page_reaches_their_open_orders() {
    let Shop { mut s, owner, .. } = shop();
    let open = order(&mut s, &owner, person("Asha Rao", "9876543210").unwrap(), "32", 500, 0);
    let done = order(&mut s, &owner, person("Asha Rao", "9876543210").unwrap(), "32", 500, 0);
    s.deliver_tailoring_order(&owner, done, &[(PaymentMode::Cash, rs(500))], &new_client_key()).unwrap();
    let asha = id_of(&s, "9876543210");
    s.save_customer(&owner, Some(asha), &CustomerInput { name: "Asha Rai".into(), phone: "9876543219".into(), ..Default::default() }).unwrap();
    let who = |id: i64| { let o = s.tailoring_order(id).unwrap().summary; (o.customer_name, o.customer_phone) };
    assert_eq!(who(open), ("Asha Rai".to_string(), "9876543219".to_string()));
    assert_eq!(who(done), ("Asha Rao".to_string(), "9876543210".to_string()), "a finished one keeps what was printed");
}

#[test]
fn a_move_past_the_limit_is_said_not_stopped() {
    let mut sh = shop();
    let (bill, _, meena) = asha_and_meena(&mut sh);
    let Shop { mut s, owner, .. } = sh;
    s.set_credit_limit(&owner, meena, Some(rs(500))).unwrap();
    let who = CartCustomer { id: Some(meena), ..Default::default() };
    assert!(s.over_credit_limit(&who, rs(700)).unwrap().is_some_and(|o| o.words().contains("₹500")));
    s.change_customer(&owner, Doc::Bill(bill), &WhoFix::Other(who)).unwrap();
    assert_eq!(s.customer(meena).unwrap().dues, rs(700));
}
