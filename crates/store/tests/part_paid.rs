//! Bills paid in part: what is left on each bill, collecting the rest on the bill itself, and
//! every reader of what a customer owes agreeing with it.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::bank::{BankAccountInput, UpiIdInput};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::{fmt_date, today};
use retail_store::customers::{ListKind, ListQuery};
use retail_store::parties::{CustomerInput, VendorInput};
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, FinalizedSale, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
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
    /// The second UPI ID, not the default, into its own bank account 1011.
    second_upi: i64,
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
    let second_upi = upi(&mut s, second, "demosilks@two");
    let cid = s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = User { id: cid, name: "Ravi".into(), role: "cashier".into() };
    Shop { s, owner, cashier, vid, second_upi }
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

#[test]
fn the_rest_is_collected_on_the_bill_it_is_left_on() {
    let Shop { mut s, owner, cashier, vid, second_upi } = shop();
    let asha = person("Asha", "9876543210");
    let old = part_paid(&mut s, &cashier, vid, 1, rs(600), asha.clone());
    let new = part_paid(&mut s, &cashier, vid, 1, rs(200), asha);
    let cid = id_of(&s, "9876543210");
    days_ago(&s, old.invoice_id, 20);
    agrees(&s, &owner, cid);

    // She pays for the newer bill: the older one still has its ₹400.
    let pid = s.receive_bill_due(&cashier, new.invoice_id, PaymentMode::Upi, rs(300), Some(second_upi)).unwrap();
    assert_eq!((left(&s, old.invoice_id), left(&s, new.invoice_id)), (rs(400), rs(500)));
    assert_eq!(s.account_balance("1011").unwrap(), rs(300), "into the bank of the UPI ID chosen");
    let kept: Option<i64> = s.conn().query_row("SELECT bill_id FROM payments WHERE id = ?1", [pid], |r| r.get(0)).unwrap();
    assert_eq!(kept, Some(new.invoice_id));
    agrees(&s, &owner, cid);
    healthy(&s);

    let doc = s.invoice(new.invoice_id).unwrap();
    assert_eq!((doc.due, doc.left, doc.parts.len(), doc.later.len()), (rs(800), rs(500), 1, 1));
    assert_eq!((doc.later[0].id, doc.later[0].mode, doc.later[0].amount, doc.later[0].to.as_str()), (pid, PaymentMode::Upi, rs(300), "Second bank"));

    // Never more than is left on this bill, though she owes more in all.
    assert!(matches!(s.receive_bill_due(&cashier, new.invoice_id, PaymentMode::Cash, rs(501), None), Err(StoreError::Invalid(m)) if m.contains("₹500.00")));
    assert!(s.receive_bill_due(&cashier, new.invoice_id, PaymentMode::Cash, Paise::ZERO, None).is_err());
    s.receive_bill_due(&cashier, new.invoice_id, PaymentMode::Cash, rs(500), None).unwrap();
    assert!(matches!(s.receive_bill_due(&cashier, new.invoice_id, PaymentMode::Cash, rs(1), None), Err(StoreError::Invalid(m)) if m.contains("Nothing is left")));
    assert_eq!((left(&s, old.invoice_id), left(&s, new.invoice_id)), (rs(400), Paise::ZERO));
    agrees(&s, &owner, cid);

    // Money paid on the account, not on a bill, clears the oldest first.
    s.receive_due(&cashier, cid, PaymentMode::Cash, rs(100), "").unwrap();
    assert_eq!(left(&s, old.invoice_id), rs(300));
    let doc = s.invoice(old.invoice_id).unwrap();
    assert_eq!((doc.left, doc.on_account, doc.later.len()), (rs(300), rs(100), 0));
    agrees(&s, &owner, cid);
    let day = s.today_summary().unwrap();
    assert_eq!(day.due_collected, rs(900), "today's takings count each collection once");
    let paid: Vec<String> = s.customer_history(cid).unwrap().into_iter().filter(|h| h.what.starts_with("Paid ")).map(|h| format!("{} {}", h.what, h.detail)).collect();
    assert!(paid.iter().any(|p| p.contains(&new.number)), "the history names the bill: {paid:?}");
    healthy(&s);
}

#[test]
fn old_dues_and_untied_payments_read_as_they_did() {
    let Shop { mut s, owner, vid, .. } = shop();
    let a = part_paid(&mut s, &owner, vid, 1, Paise::ZERO, person("Meena", "9123456780"));
    let b = part_paid(&mut s, &owner, vid, 2, Paise::ZERO, person("Meena", "9123456780"));
    let cid = id_of(&s, "9123456780");
    days_ago(&s, a.invoice_id, 5);
    // Old dues from before the app are the oldest charge once dated so.
    s.add_opening_balance(&owner, "customer", cid, rs(700), "Old book").unwrap();
    s.conn().execute("UPDATE opening_balances SET date = ?1", [fmt_date(today() - time::Duration::days(90))]).unwrap();
    let list = s.unpaid_charges(cid).unwrap();
    assert_eq!(list.iter().map(|u| (u.invoice_id, u.total, u.left)).collect::<Vec<_>>(), vec![(None, rs(700), rs(700)), (Some(a.invoice_id), rs(1_000), rs(1_000)), (Some(b.invoice_id), rs(2_000), rs(2_000))]);
    assert_eq!((list[0].number.as_str(), list[1].number.as_str()), ("", a.number.as_str()));

    s.receive_due(&owner, cid, PaymentMode::Cash, rs(1_200), "").unwrap();
    let list = s.unpaid_charges(cid).unwrap();
    assert_eq!(list.iter().map(|u| (u.invoice_id, u.left)).collect::<Vec<_>>(), vec![(Some(a.invoice_id), rs(500)), (Some(b.invoice_id), rs(2_000))]);
    // Paid on the newer bill: the untied money stays where it was.
    s.receive_bill_due(&owner, b.invoice_id, PaymentMode::Card, rs(1_500), None).unwrap();
    assert_eq!((left(&s, a.invoice_id), left(&s, b.invoice_id)), (rs(500), rs(500)));
    agrees(&s, &owner, cid);
    // A past day counts only what was there on that day.
    let past = s.dues_ageing(false, today() - time::Duration::days(5)).unwrap();
    assert_eq!(past[0].total, rs(1_700));
    healthy(&s);
}

#[test]
fn only_a_standing_shop_bill_with_money_left_is_collected_on() {
    let Shop { mut s, owner, cashier, vid, .. } = shop();
    let paid = part_paid(&mut s, &owner, vid, 1, rs(1_000), None);
    assert!(matches!(s.receive_bill_due(&owner, paid.invoice_id, PaymentMode::Cash, rs(1), None), Err(StoreError::Invalid(m)) if m.contains("Nothing is left")));
    let gone = part_paid(&mut s, &owner, vid, 1, rs(100), person("Asha", "9876543210"));
    s.cancel_bill(&owner, gone.invoice_id, &why(&owner)).unwrap();
    assert!(matches!(s.receive_bill_due(&owner, gone.invoice_id, PaymentMode::Cash, rs(1), None), Err(StoreError::Invalid(m)) if m.contains("cancelled")));
    // A stitching bill's money is the tailoring business's own, collected on its order.
    let bill = part_paid(&mut s, &owner, vid, 1, rs(100), person("Asha", "9876543210"));
    s.conn().execute("UPDATE sales_invoices SET tailoring_book = 1 WHERE id = ?1", [bill.invoice_id]).unwrap();
    assert!(matches!(s.receive_bill_due(&owner, bill.invoice_id, PaymentMode::Cash, rs(1), None), Err(StoreError::Invalid(m)) if m.contains("stitching")));
    s.conn().execute("UPDATE sales_invoices SET tailoring_book = 0 WHERE id = ?1", [bill.invoice_id]).unwrap();
    assert!(s.receive_bill_due(&owner, 9_999, PaymentMode::Cash, rs(1), None).is_err());
    // Someone the owner does not let collect dues.
    s.set_allowances(&owner, cashier.id, { let mut a = s.allowances(&cashier).unwrap(); a.collect_dues = false; a }).unwrap();
    assert!(s.receive_bill_due(&cashier, bill.invoice_id, PaymentMode::Cash, rs(1), None).is_err());
    healthy(&s);
}

#[test]
fn a_paid_up_bill_gives_money_back_though_another_is_owed() {
    let Shop { mut s, owner, vid, .. } = shop();
    let asha = person("Asha", "9876543210");
    let two = part_paid(&mut s, &owner, vid, 1, Paise::ZERO, asha.clone());
    let one = part_paid(&mut s, &owner, vid, 2, rs(1_500), asha);
    let cid = id_of(&s, "9876543210");
    s.receive_bill_due(&owner, one.invoice_id, PaymentMode::Cash, rs(500), None).unwrap();
    // One shirt back from the bill she has paid in full: the money goes back to her.
    assert_eq!(s.unpaid_on_bill(one.invoice_id).unwrap(), Paise::ZERO);
    let r = returned(&mut s, &owner, one.invoice_id, 1, Settlement::Refund(PaymentMode::Cash));
    assert_eq!((r.amount, r.dues_reduced), (rs(1_000), Paise::ZERO));
    assert_eq!(left(&s, two.invoice_id), rs(1_000));
    agrees(&s, &owner, cid);
    healthy(&s);
}

#[test]
fn a_return_comes_off_its_own_bill_first() {
    let Shop { mut s, owner, vid, .. } = shop();
    let asha = person("Asha", "9876543210");
    let old = part_paid(&mut s, &owner, vid, 1, Paise::ZERO, asha.clone());
    let new = part_paid(&mut s, &owner, vid, 2, rs(400), asha);
    days_ago(&s, old.invoice_id, 9);
    let cid = id_of(&s, "9876543210");
    // ₹1,600 left on the newer bill; a ₹1,000 shirt comes back from it.
    let r = returned(&mut s, &owner, new.invoice_id, 1, Settlement::Refund(PaymentMode::Cash));
    assert_eq!(r.dues_reduced, rs(1_000));
    assert_eq!((left(&s, old.invoice_id), left(&s, new.invoice_id)), (rs(1_000), rs(600)));
    let doc = s.invoice(new.invoice_id).unwrap();
    assert_eq!((doc.left, doc.off_by_returns), (rs(600), rs(1_000)));
    agrees(&s, &owner, cid);
    // ₹500 more is paid on it, then the other shirt comes back, all of it set against her
    // dues: ₹100 clears this bill and the rest goes to the older one.
    s.receive_bill_due(&owner, new.invoice_id, PaymentMode::Cash, rs(500), None).unwrap();
    returned(&mut s, &owner, new.invoice_id, 1, Settlement::ReduceDues);
    assert_eq!((left(&s, old.invoice_id), left(&s, new.invoice_id)), (rs(100), Paise::ZERO));
    agrees(&s, &owner, cid);
    healthy(&s);
}

#[test]
fn a_bill_collected_on_is_not_edited_or_cancelled() {
    let Shop { mut s, owner, vid, .. } = shop();
    let asha = person("Asha", "9876543210");
    let two = part_paid(&mut s, &owner, vid, 1, Paise::ZERO, asha.clone());
    let one = part_paid(&mut s, &owner, vid, 1, rs(400), asha);
    s.receive_bill_due(&owner, one.invoice_id, PaymentMode::Cash, rs(200), None).unwrap();
    // What she owes in all is more than this bill's, and it still says no: the ₹200 is on it.
    for blocked in [s.cancel_preview(one.invoice_id).unwrap().blocked, s.edit_check(one.invoice_id).unwrap().blocked] {
        assert!(blocked.as_deref().is_some_and(|b| b.contains("already been collected")), "{blocked:?}");
    }
    assert!(s.cancel_bill(&owner, one.invoice_id, &why(&owner)).is_err());
    assert!(s.cart_for_edit(one.invoice_id).is_err());
    // Nothing was collected on the other one.
    assert_eq!(s.edit_check(two.invoice_id).unwrap().blocked, None);
    let edit = Cart { bill_discount: rs(100).0, discount_reason: "Customer negotiation".into(), ..s.cart_for_edit(two.invoice_id).unwrap() };
    let r = s.edit_bill(&owner, two.invoice_id, &edit, &checkout(vec![], Paise::ZERO), "").unwrap();
    assert_eq!((r.sale.due, left(&s, r.sale.invoice_id)), (rs(900), rs(900)));
    s.cancel_bill(&owner, r.sale.invoice_id, &why(&owner)).unwrap();
    let cid = id_of(&s, "9876543210");
    assert_eq!(s.customer(cid).unwrap().dues, rs(400));
    agrees(&s, &owner, cid);
    healthy(&s);
}

#[test]
fn a_waiting_qr_and_the_rest_left_are_told_apart() {
    let Shop { mut s, owner, vid, .. } = shop();
    // ₹300 cash, ₹500 by QR, ₹200 later.
    let c = cart(&s, vid, 1, person("Asha", "9876543210"));
    let sale = s.finalize_sale(&owner, &c, &checkout(vec![(PaymentMode::Cash, rs(300))], rs(500))).unwrap();
    let still = s.bill_still_to_pay(sale.invoice_id).unwrap();
    assert_eq!((still.waiting, still.left, still.for_qr()), (rs(500), rs(200), rs(500)));
    assert!(s.receive_bill_due(&owner, sale.invoice_id, PaymentMode::Cash, rs(300), None).is_err(), "the QR's money is not collected as what is left");
    let w = s.upi_waiting().unwrap()[0].id;
    s.upi_received(&owner, w, rs(500), "").unwrap();
    let still = s.bill_still_to_pay(sale.invoice_id).unwrap();
    assert_eq!((still.waiting, still.left, still.for_qr()), (Paise::ZERO, rs(200), rs(200)), "a copy's QR is for what is left");
    healthy(&s);
}

#[test]
fn a_merged_customer_keeps_what_was_paid_on_each_bill() {
    let Shop { mut s, owner, vid, .. } = shop();
    let one = part_paid(&mut s, &owner, vid, 1, Paise::ZERO, person("Asha", "9876543210"));
    let two = part_paid(&mut s, &owner, vid, 1, Paise::ZERO, person("Asha S", "9123456780"));
    s.receive_bill_due(&owner, two.invoice_id, PaymentMode::Cash, rs(300), None).unwrap();
    let (keep, other) = (id_of(&s, "9876543210"), id_of(&s, "9123456780"));
    s.merge_customers(&owner, keep, other).unwrap();
    assert_eq!((left(&s, one.invoice_id), left(&s, two.invoice_id)), (rs(1_000), rs(700)));
    agrees(&s, &owner, keep);
    healthy(&s);
}

#[test]
fn reminders_ask_for_the_oldest_bill_with_money_left() {
    let Shop { mut s, owner, vid, .. } = shop();
    let asha = person("Asha", "9876543210");
    let old = part_paid(&mut s, &owner, vid, 1, rs(600), asha.clone());
    let new = part_paid(&mut s, &owner, vid, 1, rs(200), asha);
    days_ago(&s, old.invoice_id, 40);
    days_ago(&s, new.invoice_id, 20);
    // The oldest bill is paid on the bill itself: the reminder is about the newer one.
    s.receive_bill_due(&owner, old.invoice_id, PaymentMode::Cash, rs(400), None).unwrap();
    let r = s.reminders_today(&owner).unwrap().remove(0);
    assert_eq!((r.amount, r.fields.bill.as_str()), (rs(800), new.number.as_str()));
    healthy(&s);
}

/// A saved customer without a mobile owes on their own account; a mobile typed on the bill is
/// saved for them, unless it is someone else's. Afterwards the list says how the rest was paid.
#[test]
fn a_customer_without_a_mobile_owes_on_their_own_account() {
    let mut shop = shop();
    let (s, owner, vid) = (&mut shop.s, shop.owner.clone(), shop.vid);
    let new = |s: &mut Store, name: &str, phone: &str| s.save_customer(&owner, None, &CustomerInput { name: name.into(), phone: phone.into(), ..Default::default() }).unwrap();
    let (kamala, ravi) = (new(s, "Kamala Bai", ""), new(s, "Ravi Shetty", "9845055555"));
    let on = |id: i64, name: &str, phone: &str| Some(CartCustomer { id: Some(id), name: name.into(), phone: phone.into(), ..Default::default() });
    let sale = part_paid(s, &owner, vid, 1, Paise::ZERO, on(kamala, "Kamala Bai", ""));
    assert_eq!((s.customer(kamala).unwrap().dues, s.customer(kamala).unwrap().phone), (rs(1_000), String::new()));
    let row = |s: &Store| s.invoices(&sale.number, None, None, 1).unwrap().remove(0);
    assert_eq!((row(s).due, row(s).paid_by), (rs(1_000), vec![]));
    s.receive_bill_due(&owner, sale.invoice_id, PaymentMode::Card, rs(1_000), None).unwrap();
    assert_eq!((row(s).due, row(s).paid_by), (Paise::ZERO, vec![PaymentMode::Card]));

    part_paid(s, &owner, vid, 1, rs(400), on(kamala, "Kamala Bai", "9845066666"));
    assert_eq!((s.customer(kamala).unwrap().phone, s.customer(kamala).unwrap().dues), ("9845066666".to_string(), rs(600)));
    let nobody = new(s, "Lata Rai", "");
    part_paid(s, &owner, vid, 1, rs(900), on(nobody, "Lata Rai", "9845055555"));
    assert_eq!((s.customer(nobody).unwrap().phone, s.customer(ravi).unwrap().dues), (String::new(), Paise::ZERO));
    healthy(s);
}

/// Part of a QR's money came, then the bill is changed: what came counts, and only the rest
/// of the new total is waited for or left.
#[test]
fn a_bill_whose_qr_was_paid_in_part_is_edited() {
    let Shop { mut s, owner, vid, .. } = shop();
    // ₹200 cash, ₹500 by QR (₹150 of it came), ₹300 later; then ₹100 comes off.
    let c = cart(&s, vid, 1, person("Asha", "9876543210"));
    let sale = s.finalize_sale(&owner, &c, &checkout(vec![(PaymentMode::Cash, rs(200))], rs(500))).unwrap();
    let w = s.upi_waiting().unwrap()[0].id;
    s.upi_received(&owner, w, rs(150), "").unwrap();
    let check = s.edit_check(sale.invoice_id).unwrap();
    assert_eq!((check.blocked, check.paid_before, check.waiting), (None, rs(350), rs(350)));
    let edit = Cart { bill_discount: rs(100).0, discount_reason: "Customer negotiation".into(), ..s.cart_for_edit(sale.invoice_id).unwrap() };
    let r = s.edit_bill(&owner, sale.invoice_id, &edit, &checkout(vec![], rs(350)), "").unwrap();
    let still = s.bill_still_to_pay(r.sale.invoice_id).unwrap();
    assert_eq!((still.waiting, still.left), (rs(350), rs(200)));
    assert_eq!(s.upi_waiting().unwrap().len(), 1);
    agrees(&s, &owner, id_of(&s, "9876543210"));
    healthy(&s);
}

/// Many steps in no order: bills paid in part, money on a bill, money on the account,
/// goods back, bills changed and cancelled. After each, every reader agrees and the books
/// balance; no money is lost or counted twice.
#[test]
fn whatever_the_order_the_sums_agree() {
    let Shop { mut s, owner, vid, .. } = shop();
    let phones = ["9876543210", "9123456780"];
    let mut seed = 20_261_225u64;
    let mut dice = |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n
    };
    let mut bills: Vec<i64> = Vec::new();
    let mut done = [0; 6];
    for step in 0..160 {
        let phone = phones[dice(2) as usize];
        let pick = if bills.is_empty() { None } else { Some(bills[dice(bills.len() as u64) as usize]) };
        let what = dice(6) as usize;
        // Mostly the newest bill is changed or cancelled: nothing is collected on it yet.
        let pick = if what > 3 && dice(3) > 0 { bills.last().copied() } else { pick };
        let ok = match (what, pick) {
            (0, _) | (_, None) => {
                let qty = 1 + dice(2) as i64;
                let sale = part_paid(&mut s, &owner, vid, qty, rs(100 * dice(10) as i64), person("Asha", phone));
                days_ago(&s, sale.invoice_id, dice(40) as i64);
                bills.push(sale.invoice_id);
                true
            }
            (1, Some(b)) => {
                let most = left(&s, b);
                let part = Paise(most.0 * (1 + dice(4) as i64) / 4);
                s.receive_bill_due(&owner, b, PaymentMode::Cash, part, None).is_ok()
            }
            (2, _) => match s.customer_by_phone(phone).unwrap().filter(|c| c.dues.0 > 0) {
                Some(c) => s.receive_due(&owner, c.id, PaymentMode::Card, Paise(c.dues.0 / (1 + dice(3) as i64)), "").is_ok(),
                None => false,
            },
            (3, Some(b)) => match s.return_info(b).ok().filter(|i| s.invoice(b).unwrap().status == "final" && i.lines[0].remaining().is_positive()) {
                Some(i) => {
                    let how = if dice(2) == 0 { Settlement::Refund(PaymentMode::Bank) } else { Settlement::ReduceDues };
                    s.post_return(&owner, &ReturnRequest {
                        invoice_id: b, lines: vec![(i.lines[0].line_id, Qty::units(1))], reason: "Size does not fit".into(), destination: Destination::Available, settlement: how,
                        client_key: new_client_key(), late_override: Some(why(&owner)), condition: String::new(), responsibility: String::new(), claim: String::new(),
                    }).is_ok()
                }
                None => false,
            },
            (4, Some(b)) => match s.cart_for_edit(b) {
                Ok(c) => {
                    let edit = Cart { bill_discount: rs(10 * dice(9) as i64).0, discount_reason: "Customer negotiation".into(), ..c };
                    let new = s.edit_bill(&owner, b, &edit, &checkout(vec![], Paise::ZERO), "").unwrap().sale.invoice_id;
                    bills.retain(|x| *x != b);
                    bills.push(new);
                    true
                }
                Err(_) => false,
            },
            (_, Some(b)) => s.cancel_bill(&owner, b, &why(&owner)).is_ok(),
        };
        done[what] += ok as i32;
        for phone in phones {
            if let Some(c) = s.customer_by_phone(phone).unwrap() {
                agrees(&s, &owner, c.id);
            }
        }
        for b in &bills {
            let d = s.invoice(*b).unwrap();
            if d.status == "final" {
                let later: Paise = d.later.iter().map(|p| p.amount).sum();
                assert_eq!(d.left + later + d.on_account + d.off_by_returns, d.due, "step {step}, bill {}", d.number);
            }
        }
        healthy(&s);
    }
    assert!(done.iter().all(|n| *n > 3), "every kind of step happened: {done:?}");
}

/// A shop file from before payments could name a bill: opened by this version, every bill has
/// what it had left when payments simply cleared the oldest first.
#[test]
fn a_shop_file_from_before_reads_as_it_did() {
    let dir = std::env::temp_dir().join(format!("part-paid-{}", new_client_key()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("shop.sqlite3");
    let before = {
        let Shop { mut s, owner, vid, .. } = shop();
        let asha = person("Asha", "9876543210");
        let first = part_paid(&mut s, &owner, vid, 1, rs(100), asha.clone());
        part_paid(&mut s, &owner, vid, 2, Paise::ZERO, asha);
        // The older bill was changed, and money came in on the account since.
        let edit = Cart { bill_discount: rs(100).0, discount_reason: "Customer negotiation".into(), ..s.cart_for_edit(first.invoice_id).unwrap() };
        let first = s.edit_bill(&owner, first.invoice_id, &edit, &checkout(vec![], Paise::ZERO), "").unwrap().sale;
        days_ago(&s, first.invoice_id, 30);
        let cid = id_of(&s, "9876543210");
        s.receive_due(&owner, cid, PaymentMode::Cash, rs(1_000), "").unwrap();
        let list = s.unpaid_charges(cid).unwrap();
        // ₹800 of it cleared the older bill, ₹200 came off the newer.
        assert_eq!(list.iter().map(|u| u.left).collect::<Vec<_>>(), vec![rs(1_800)]);
        s.conn().execute_batch("DROP INDEX payments_bill; ALTER TABLE payments DROP COLUMN bill_id; DELETE FROM schema_migrations WHERE name = '072_bill_payments';").unwrap();
        s.conn().execute("VACUUM INTO ?1", [path.to_str().unwrap()]).unwrap();
        list
    };
    let mut s = Store::open(&path).unwrap();
    let owner = s.owner().unwrap();
    let cid = id_of(&s, "9876543210");
    assert_eq!(s.unpaid_charges(cid).unwrap(), before);
    agrees(&s, &owner, cid);
    s.receive_bill_due(&owner, before[0].invoice_id.unwrap(), PaymentMode::Cash, rs(1_800), None).unwrap();
    assert!(s.unpaid_charges(cid).unwrap().is_empty());
    agrees(&s, &owner, cid);
    healthy(&s);
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}
