//! UPI QR on bills and bank accounts (UPI QR PRD §11 acceptance): bank accounts as their
//! own books, UPI IDs, a QR for exactly what is still to pay, bills printed with a QR
//! waiting until the money is seen, and every way such a bill is settled.

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::bank::{BankAccountInput, CASHIER_WALKIN_DUES, NotPaid, UpiIdInput};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::closing::CashOut;
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, FinalizedSale, new_client_key};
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
    vid: i64,
    sbi: i64,
    hdfc: i64,
    upi_sbi: i64,
    upi_hdfc: i64,
}

fn shop_without_upi() -> (Store, User, i64) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "Demo Silks".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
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
                variants: vec![VariantInput { size: "M".into(), color: "Teal".into(), price: rs(1_499), mrp: rs(1_799), ..Default::default() }],
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "Metro Apparel".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: "MA-1".into(),
        bill_date: retail_store::clock::today(),
        received_date: retail_store::clock::today(),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(40), rate: rs(700), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
    };
    let bill = s.save_purchase_draft(&owner, None, &draft).unwrap();
    s.post_purchase(&owner, bill, &[]).unwrap();
    (s, owner, vid)
}

fn shop() -> Shop {
    let (mut s, owner, vid) = shop_without_upi();
    // The shop's Bank account is the first bank account; the owner names it.
    let banks = s.bank_accounts().unwrap();
    assert_eq!(banks.len(), 1);
    assert_eq!((banks[0].account_code.as_str(), banks[0].name.as_str(), banks[0].is_default), (acct::BANK, "Bank account", true));
    let sbi = banks[0].id;
    s.edit_bank_account(
        &owner,
        sbi,
        &BankAccountInput { name: "SBI current account".into(), bank: "State Bank of India".into(), account_number: "0000 1234 564321".into(), ifsc: "sbin0001234".into(), ..Default::default() },
    )
    .unwrap();
    let hdfc = s.add_bank_account(&owner, &BankAccountInput { name: "HDFC savings".into(), bank: "HDFC Bank".into(), last4: "7788".into(), ..Default::default() }).unwrap();
    let upi_sbi = s
        .add_upi_id(&owner, &UpiIdInput { bank_account_id: sbi, upi_id: "DemoSilks@SBI".into(), payee_name: "Demo Silks".into(), business: true, direct: true, merchant_code: String::new(), cashier_allowed: false })
        .unwrap();
    let upi_hdfc = s
        .add_upi_id(&owner, &UpiIdInput { bank_account_id: hdfc, upi_id: "demosilks@hdfcbank".into(), payee_name: "Demo Silks".into(), business: true, direct: true, merchant_code: "5651".into(), cashier_allowed: false })
        .unwrap();
    let cid = s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = User { id: cid, name: "Ravi".into(), role: "cashier".into() };
    Shop { s, owner, cashier, vid, sbi, hdfc, upi_sbi, upi_hdfc }
}

fn cart(s: &Store, vid: i64, qty: i64, customer: Option<CartCustomer>) -> Cart {
    let v = s.variant(vid).unwrap();
    Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::None, rate_override_bps: None }],
        customer,
        ..Default::default()
    }
}

fn checkout(payments: Vec<(PaymentMode, Paise)>, upi_id: Option<i64>, upi_waiting: Paise) -> Checkout {
    Checkout { payments, client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO, upi_id, upi_waiting }
}

/// A bill whose UPI part (all of it after `cash`) is printed as a QR and left waiting.
fn print_with_qr(s: &mut Store, user: &User, vid: i64, cash: Paise, upi_id: Option<i64>) -> (FinalizedSale, Paise) {
    let c = cart(s, vid, 1, None);
    let total = s.preview_sale(&c).unwrap().totals.grand_total;
    let pays = if cash.0 > 0 { vec![(PaymentMode::Cash, cash)] } else { vec![] };
    let sale = s.finalize_sale(user, &c, &checkout(pays, upi_id, total - cash)).unwrap();
    (sale, total - cash)
}

fn bal(s: &Store, code: &str) -> Paise {
    s.account_balance(code).unwrap()
}

#[test]
fn bank_accounts_and_upi_ids_are_checked_and_kept_in_the_books() {
    let Shop { mut s, owner, cashier, sbi, hdfc, upi_sbi, upi_hdfc, .. } = shop();
    let banks = s.bank_accounts().unwrap();
    assert_eq!(banks.len(), 2);
    let a = &banks[0];
    assert_eq!((a.name.as_str(), a.last4.as_str(), a.ifsc.as_str(), a.account_number.as_str()), ("SBI current account", "4321", "SBIN0001234", "00001234564321"));
    assert_eq!(a.label(), "SBI current account (State Bank of India ··4321)");
    assert_eq!(banks[1].account_code, "1011");
    // Each bank account is its own account in the books, named as the shop names it.
    let names: Vec<(String, String)> = s.account_balances().unwrap().into_iter().map(|b| (b.code, b.name)).collect();
    assert!(names.contains(&("1010".into(), "SBI current account".into())) && names.contains(&("1011".into(), "HDFC savings".into())));
    assert!(names.iter().any(|(c, n)| c == acct::UPI_WAITING && n == "UPI waiting for confirmation"));

    // The first UPI ID is the counter default; IDs are kept in lower case.
    let ids = s.upi_choices(&owner).unwrap();
    assert_eq!((ids[0].id, ids[0].upi_id.as_str(), ids[0].is_default, ids[0].cashier_allowed), (upi_sbi, "demosilks@sbi", true, true));
    assert_eq!(ids[0].label(), "SBI current account · demosilks@sbi");
    assert_eq!((ids[1].id, ids[1].is_default, ids[1].cashier_allowed), (upi_hdfc, false, false));

    let bad = |s: &mut Store, upi: &str, payee: &str| s.add_upi_id(&owner, &UpiIdInput { bank_account_id: sbi, upi_id: upi.into(), payee_name: payee.into(), business: true, direct: true, merchant_code: String::new(), cashier_allowed: true });
    assert!(matches!(bad(&mut s, "demosilks", "Demo Silks"), Err(StoreError::Invalid(m)) if m.contains("@")));
    assert!(matches!(bad(&mut s, "demosilks@sbi", "Demo Silks"), Err(StoreError::Invalid(m)) if m.contains("already")));
    assert!(matches!(bad(&mut s, "shop@okaxis", " "), Err(StoreError::Invalid(_))));
    assert!(s.add_bank_account(&owner, &BankAccountInput { name: "Axis".into(), ifsc: "UTIB1000123".into(), ..Default::default() }).is_err(), "fifth character of an IFSC is 0");
    assert!(s.add_bank_account(&owner, &BankAccountInput { name: "hdfc SAVINGS".into(), ..Default::default() }).is_err(), "names are not repeated");
    assert!(matches!(s.add_bank_account(&cashier, &BankAccountInput { name: "Axis".into(), ..Default::default() }), Err(StoreError::NeedsApproval(_))));
    assert!(matches!(s.add_upi_id(&cashier, &UpiIdInput { bank_account_id: hdfc, upi_id: "x1@ybl".into(), payee_name: "X".into(), business: true, direct: true, merchant_code: String::new(), cashier_allowed: true }), Err(StoreError::NeedsApproval(_))));

    // The ₹1 test QR, then marked tested by the owner.
    let test = s.upi_test_request(upi_sbi).unwrap();
    assert!(test.link().starts_with("upi://pay?pa=demosilks@sbi&pn=Demo%20Silks&am=1.00&cu=INR"));
    assert_eq!(s.upi_id(upi_sbi).unwrap().tested_on, None);
    s.mark_upi_tested(&owner, upi_sbi).unwrap();
    assert_eq!(s.upi_id(upi_sbi).unwrap().tested_on, Some(retail_store::clock::fmt_date(retail_store::clock::today())));
    // A business ID's merchant code goes in the link with the bill number as reference.
    let hd = s.upi_id(upi_hdfc).unwrap().request(rs(10), "Bill INV/1", "INV/1").link();
    assert!(hd.contains("&mc=5651&tr=INV%2F1&"), "{hd}");
    healthy(&s);
}

#[test]
fn qr_is_for_exactly_what_is_still_to_pay() {
    let Shop { mut s, owner, vid, upi_sbi, .. } = shop();
    // Split: cash ₹1,000 and the rest by UPI on a printed QR.
    let (sale, upi) = print_with_qr(&mut s, &owner, vid, rs(1_000), None);
    assert_eq!(sale.total, rs(1_499));
    assert_eq!((sale.paid, sale.due), (rs(1_000), Paise::ZERO));
    assert_eq!(upi, rs(499));
    let still = s.bill_still_to_pay(sale.invoice_id).unwrap();
    assert_eq!((still.waiting, still.left, still.upi_id), (rs(499), Paise::ZERO, Some(upi_sbi)));
    let (left, id) = (still.for_qr(), still.upi_id);
    let req = s.upi_request_for(id, left, &format!("Bill {}", sale.number), &sale.number).unwrap().unwrap();
    assert_eq!(req.link(), format!("upi://pay?pa=demosilks@sbi&pn=Demo%20Silks&am=499.00&cu=INR&tn=Bill%20{}", sale.number.replace('/', "%2F")));
    let doc = s.invoice(sale.invoice_id).unwrap();
    assert_eq!(doc.upi_waiting, rs(499));

    // A bill paid in full has nothing to pay and so no QR to pay (one paid by UPI prints its
    // QR marked paid, UPI QR PRD §5.4; this one was cash).
    let c = cart(&s, vid, 1, None);
    let paid = s.finalize_sale(&owner, &c, &checkout(vec![(PaymentMode::Cash, rs(1_499))], None, Paise::ZERO)).unwrap();
    assert_eq!(s.bill_still_to_pay(paid.invoice_id).unwrap().for_qr(), Paise::ZERO);
    assert_eq!(s.upi_request_for(None, Paise::ZERO, "", "").unwrap(), None);

    // Dues left on a bill count too, after payments clear the oldest bills first.
    let asha = CartCustomer { name: "Asha".into(), phone: "9876543210".into(), ..Default::default() };
    let b1 = s.finalize_sale(&owner, &cart(&s, vid, 1, Some(asha.clone())), &checkout(vec![(PaymentMode::Cash, rs(999))], None, Paise::ZERO)).unwrap();
    let b2 = s.finalize_sale(&owner, &cart(&s, vid, 1, Some(asha)), &checkout(vec![(PaymentMode::Cash, rs(1_199))], None, Paise::ZERO)).unwrap();
    assert_eq!((s.bill_still_to_pay(b1.invoice_id).unwrap().for_qr(), s.bill_still_to_pay(b2.invoice_id).unwrap().for_qr()), (rs(500), rs(300)));
    let cid = s.customers("Asha", false).unwrap()[0].id;
    s.receive_due(&owner, cid, PaymentMode::Upi, rs(600), "").unwrap();
    assert_eq!((s.bill_still_to_pay(b1.invoice_id).unwrap().for_qr(), s.bill_still_to_pay(b2.invoice_id).unwrap().for_qr()), (Paise::ZERO, rs(200)));
    // Dues collected by UPI go to the default UPI ID's bank account.
    assert_eq!(bal(&s, acct::BANK), rs(600));
    assert_eq!(bal(&s, acct::UPI_CLEARING), Paise::ZERO);

    // A cancelled bill owes nothing and prints no QR.
    s.cancel_bill(&owner, sale.invoice_id, &retail_store::sales::OwnerOverride { owner: owner.clone(), reason: "Wrong item".into() }).unwrap();
    assert_eq!(s.bill_still_to_pay(sale.invoice_id).unwrap().for_qr(), Paise::ZERO);
    healthy(&s);
}

#[test]
fn money_received_moves_waiting_upi_to_the_bank_named_on_the_bill() {
    let Shop { mut s, cashier, vid, upi_sbi, .. } = shop();
    let (sale, upi) = print_with_qr(&mut s, &cashier, vid, Paise::ZERO, None);
    assert_eq!(upi, rs(1_499));
    assert_eq!((bal(&s, acct::UPI_WAITING), bal(&s, acct::BANK)), (rs(1_499), Paise::ZERO));
    let waits = s.upi_waiting().unwrap();
    assert_eq!(waits.len(), 1);
    let w = &waits[0];
    assert_eq!((w.invoice_id, w.left, w.has_customer, w.upi_label.as_str(), w.cashier.as_str()), (sale.invoice_id, rs(1_499), false, "SBI current account · demosilks@sbi", "Ravi"));
    // Nothing waiting counts as cash, UPI, or dues yet.
    let day = s.today_summary().unwrap();
    assert_eq!((day.cash, day.upi, day.due_created), (Paise::ZERO, Paise::ZERO, Paise::ZERO));
    healthy(&s);

    assert!(matches!(s.upi_received(&cashier, w.id, rs(100), "12345"), Err(StoreError::Invalid(m)) if m.contains("12 digits")));
    assert!(matches!(s.upi_received(&cashier, w.id, rs(1_500), ""), Err(StoreError::Invalid(m)) if m.contains("Only ₹1,499.00")));
    // Less arrived: the rest keeps waiting.
    s.upi_received(&cashier, w.id, rs(1_400), "4321 0987 6543").unwrap();
    assert_eq!((bal(&s, acct::BANK), bal(&s, acct::UPI_WAITING)), (rs(1_400), rs(99)));
    assert_eq!(s.upi_waiting().unwrap()[0].left, rs(99));
    assert_eq!(s.bill_still_to_pay(sale.invoice_id).unwrap().for_qr(), rs(99));
    healthy(&s);
    s.upi_received(&cashier, w.id, rs(99), "").unwrap();
    assert!(s.upi_waiting().unwrap().is_empty());
    assert_eq!((bal(&s, acct::BANK), bal(&s, acct::UPI_WAITING)), (rs(1_499), Paise::ZERO));
    assert!(s.upi_received(&cashier, w.id, rs(1), "").is_err(), "nothing is left waiting");
    let doc = s.invoice(sale.invoice_id).unwrap();
    assert_eq!((doc.paid, doc.due, doc.upi_waiting), (rs(1_499), Paise::ZERO, Paise::ZERO));
    assert_eq!(doc.payments, vec![(PaymentMode::Upi, rs(1_400)), (PaymentMode::Upi, rs(99))]);
    assert_eq!(doc.paid_to, vec!["SBI current account".to_string(), "SBI current account".to_string()]);
    assert_eq!(s.bill_still_to_pay(sale.invoice_id).unwrap().for_qr(), Paise::ZERO, "a reprint after it is paid asks for nothing");
    assert!(doc.parts.iter().all(|p| p.upi_id == Some(upi_sbi)), "each UPI part names the UPI ID it went to, for the QR marked paid");
    let utr: String = s.conn().query_row("SELECT utr FROM payments WHERE doc_type = 'sale' AND amount = ?1", [rs(1_400).0], |r| r.get(0)).unwrap();
    assert_eq!(utr, "432109876543");
    // The takings count it on the day it arrived.
    assert_eq!(s.today_summary().unwrap().upi, rs(1_499));
    healthy(&s);
}

#[test]
fn not_paid_settles_by_cash_another_upi_id_or_dues() {
    let Shop { mut s, owner, cashier, vid, upi_hdfc, .. } = shop();
    let (a, _) = print_with_qr(&mut s, &cashier, vid, Paise::ZERO, None);
    let (b, _) = print_with_qr(&mut s, &cashier, vid, rs(499), None);
    let (c, _) = print_with_qr(&mut s, &cashier, vid, Paise::ZERO, None);
    let (d, _) = print_with_qr(&mut s, &cashier, vid, Paise::ZERO, None);
    let wait = |s: &Store, inv: i64| s.upi_waiting().unwrap().into_iter().find(|w| w.invoice_id == inv).unwrap().id;

    s.upi_not_paid(&cashier, wait(&s, a.invoice_id), &NotPaid::Cash).unwrap();
    assert_eq!(bal(&s, acct::CASH), rs(1_499) + rs(499));
    s.upi_not_paid(&cashier, wait(&s, b.invoice_id), &NotPaid::OtherUpi(upi_hdfc)).unwrap();
    assert_eq!(bal(&s, "1011"), rs(1_000));
    assert_eq!(s.invoice(b.invoice_id).unwrap().paid_to, vec![String::new(), "HDFC savings".to_string()]);

    // A walk-in's unpaid UPI kept as dues needs their name and number, and the owner.
    let wc = wait(&s, c.invoice_id);
    let dues = |name: &str, phone: &str, approval: Option<User>| NotPaid::Dues { name: name.into(), phone: phone.into(), approval };
    assert!(matches!(s.upi_not_paid(&cashier, wc, &dues("Meena", "98765", None)), Err(StoreError::Invalid(_))));
    assert!(matches!(s.upi_not_paid(&cashier, wc, &dues("Meena", "9123456780", None)), Err(StoreError::NeedsApproval(_))));
    s.upi_not_paid(&cashier, wc, &dues("Meena", "9123456780", Some(owner.clone()))).unwrap();
    let meena = s.customers("Meena", false).unwrap();
    assert_eq!((meena.len(), meena[0].dues), (1, rs(1_499)));
    let doc = s.invoice(c.invoice_id).unwrap();
    assert_eq!((doc.customer_name.as_str(), doc.customer_phone.as_str(), doc.due), ("Meena", "9123456780", rs(1_499)));
    assert_eq!(bal(&s, acct::RECEIVABLES), rs(1_499));
    assert_eq!(s.bill_still_to_pay(c.invoice_id).unwrap().for_qr(), rs(1_499), "the bill's QR is now for its dues");
    // The owner can let cashiers do it themselves.
    s.set_setting(CASHIER_WALKIN_DUES, "1").unwrap();
    s.upi_not_paid(&cashier, wait(&s, d.invoice_id), &dues("Meena", "9123456780", None)).unwrap();
    assert_eq!(s.customers("Meena", false).unwrap()[0].dues, rs(2_998));

    assert_eq!(bal(&s, acct::UPI_WAITING), Paise::ZERO);
    assert!(s.upi_waiting().unwrap().is_empty());
    // Payments by mode splits UPI by bank account, and each matches the books.
    let modes = s.payments_by_mode(retail_store::clock::today(), retail_store::clock::today()).unwrap();
    let find = |mode: &str, account: &str| modes.iter().find(|m| m.mode == mode && m.account == account).map(|m| m.money_in - m.money_out);
    assert_eq!(find("upi", "HDFC savings"), Some(bal(&s, "1011")));
    assert_eq!(find("cash", ""), Some(bal(&s, acct::CASH)));
    assert_eq!(find("upi", "SBI current account"), None);
    healthy(&s);
}

#[test]
fn closing_waits_for_upi_and_returns_wait_too() {
    let Shop { mut s, owner, vid, .. } = shop();
    let (sale, _) = print_with_qr(&mut s, &owner, vid, Paise::ZERO, None);
    let err = s.close_day(&owner, Paise::ZERO, Paise::ZERO, CashOut::Owner, "").unwrap_err();
    assert!(err.to_string().contains(&sale.number) && err.to_string().contains("1 bill is still waiting for UPI"), "{err}");
    let line = s.return_info(sale.invoice_id).unwrap().lines[0].line_id;
    let ret = ReturnRequest {
        invoice_id: sale.invoice_id,
        lines: vec![(line, Qty::units(1))],
        reason: "Size does not fit".into(),
        destination: Destination::Available,
        settlement: Settlement::Refund(PaymentMode::Cash),
        client_key: new_client_key(),
        late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
    };
    assert!(matches!(s.post_return(&owner, &ret), Err(StoreError::Invalid(m)) if m.contains("still waiting for ₹1,499.00 by UPI")));
    let w = s.upi_waiting().unwrap()[0].id;
    s.upi_received(&owner, w, rs(1_499), "").unwrap();
    s.post_return(&owner, &ReturnRequest { client_key: new_client_key(), ..ret }).unwrap();
    s.close_day(&owner, Paise::ZERO, Paise::ZERO, CashOut::Owner, "").unwrap();
    healthy(&s);
}

#[test]
fn cancelling_a_bill_reverses_waiting_and_received_upi() {
    let Shop { mut s, owner, vid, .. } = shop();
    let approve = || retail_store::sales::OwnerOverride { owner: owner.clone(), reason: "Customer changed mind".into() };
    // Part received, the rest still waiting.
    let (sale, _) = print_with_qr(&mut s, &owner, vid, Paise::ZERO, None);
    let w = s.upi_waiting().unwrap()[0].id;
    s.upi_received(&owner, w, rs(1_000), "").unwrap();
    let p = s.cancel_preview(sale.invoice_id).unwrap();
    assert_eq!((p.blocked, p.refunds.clone()), (None, vec![(PaymentMode::Upi, rs(1_000))]));
    s.cancel_bill(&owner, sale.invoice_id, &approve()).unwrap();
    assert_eq!((bal(&s, acct::UPI_WAITING), bal(&s, acct::BANK)), (Paise::ZERO, Paise::ZERO), "the ₹1,000 is refunded from the bank it arrived in");
    assert!(s.upi_waiting().unwrap().is_empty());
    let status: String = s.conn().query_row("SELECT status FROM upi_waits WHERE id = ?1", [w], |r| r.get(0)).unwrap();
    assert_eq!(status, "cancelled");
    healthy(&s);
    // Kept as dues, then cancelled.
    let (sale, _) = print_with_qr(&mut s, &owner, vid, Paise::ZERO, None);
    let w = s.upi_waiting().unwrap()[0].id;
    s.upi_not_paid(&owner, w, &NotPaid::Dues { name: "Asha".into(), phone: "9876543210".into(), approval: None }).unwrap();
    s.cancel_bill(&owner, sale.invoice_id, &approve()).unwrap();
    assert_eq!((bal(&s, acct::UPI_WAITING), bal(&s, acct::RECEIVABLES)), (Paise::ZERO, Paise::ZERO));
    // Still waiting, then cancelled.
    let (sale, _) = print_with_qr(&mut s, &owner, vid, rs(500), None);
    s.cancel_bill(&owner, sale.invoice_id, &approve()).unwrap();
    assert_eq!((bal(&s, acct::UPI_WAITING), bal(&s, acct::CASH)), (Paise::ZERO, Paise::ZERO));
    healthy(&s);
}

#[test]
fn cashiers_take_upi_only_on_ids_the_owner_allowed() {
    let Shop { mut s, owner, cashier, vid, upi_sbi, upi_hdfc, hdfc, .. } = shop();
    let ids = |s: &Store, u: &User| s.upi_choices(u).unwrap().into_iter().map(|u| u.id).collect::<Vec<_>>();
    assert_eq!(ids(&s, &cashier), vec![upi_sbi]);
    assert_eq!(ids(&s, &owner), vec![upi_sbi, upi_hdfc]);
    assert!(matches!(s.set_upi_cashier_allowed(&owner, upi_sbi, false), Err(StoreError::Invalid(m)) if m.contains("default")));
    assert!(matches!(s.set_upi_cashier_allowed(&cashier, upi_hdfc, true), Err(StoreError::NeedsApproval(_))));
    s.set_upi_cashier_allowed(&owner, upi_hdfc, true).unwrap();
    assert_eq!(ids(&s, &cashier), vec![upi_sbi, upi_hdfc]);
    // A UPI part printed on the HDFC ID lands in HDFC savings once received.
    let (sale, _) = print_with_qr(&mut s, &cashier, vid, Paise::ZERO, Some(upi_hdfc));
    assert_eq!(s.bill_still_to_pay(sale.invoice_id).unwrap().upi_id, Some(upi_hdfc));
    let w = s.upi_waiting().unwrap()[0].id;
    s.upi_received(&cashier, w, rs(1_499), "").unwrap();
    assert_eq!(bal(&s, "1011"), rs(1_499));
    // UPI paid on screen at the counter, on the chosen ID.
    let c = cart(&s, vid, 1, None);
    s.finalize_sale(&cashier, &c, &checkout(vec![(PaymentMode::Upi, rs(1_499))], Some(upi_hdfc), Paise::ZERO)).unwrap();
    assert_eq!(bal(&s, "1011"), rs(2_998));
    // The default moves; a removed ID with bills waiting must wait.
    s.set_default_upi_id(&owner, upi_hdfc).unwrap();
    assert_eq!(s.default_upi_id().unwrap().unwrap().id, upi_hdfc);
    print_with_qr(&mut s, &cashier, vid, Paise::ZERO, None);
    assert!(matches!(s.remove_upi_id(&owner, upi_hdfc), Err(StoreError::Invalid(m)) if m.contains("still waiting")));
    let w = s.upi_waiting().unwrap()[0].id;
    s.upi_not_paid(&cashier, w, &NotPaid::Card).unwrap();
    assert_eq!(bal(&s, acct::CARD_CLEARING), rs(1_499));
    s.remove_upi_id(&owner, upi_hdfc).unwrap();
    assert_eq!(s.default_upi_id().unwrap().unwrap().id, upi_sbi, "the default moves to the next UPI ID");
    // Bank transfers go to the default bank account.
    s.set_default_bank_account(&owner, hdfc).unwrap();
    let c = cart(&s, vid, 1, None);
    s.finalize_sale(&owner, &c, &checkout(vec![(PaymentMode::Bank, rs(1_499))], None, Paise::ZERO)).unwrap();
    assert_eq!(bal(&s, "1011"), rs(4_497));
    healthy(&s);
}

#[test]
fn old_upi_money_moves_to_its_bank_account_once() {
    let (mut s, owner, vid) = shop_without_upi();
    // Before UPI IDs are set up, UPI waits in "UPI received (not yet in bank)", and a bill
    // cannot be printed with a QR.
    let c = cart(&s, vid, 1, None);
    s.finalize_sale(&owner, &c, &checkout(vec![(PaymentMode::Upi, rs(1_499))], None, Paise::ZERO)).unwrap();
    assert_eq!(bal(&s, acct::UPI_CLEARING), rs(1_499));
    let c = cart(&s, vid, 1, None);
    assert!(matches!(s.finalize_sale(&owner, &c, &checkout(vec![], None, rs(1_499))), Err(StoreError::Invalid(m)) if m.contains("Settings")));
    let sbi = s.bank_accounts().unwrap()[0].id;
    s.add_upi_id(&owner, &UpiIdInput { bank_account_id: sbi, upi_id: "demosilks@sbi".into(), payee_name: "Demo Silks".into(), business: true, direct: true, merchant_code: String::new(), cashier_allowed: true }).unwrap();
    let c = cart(&s, vid, 1, None);
    s.finalize_sale(&owner, &c, &checkout(vec![(PaymentMode::Upi, rs(1_499))], None, Paise::ZERO)).unwrap();
    assert_eq!((bal(&s, acct::UPI_CLEARING), bal(&s, acct::BANK)), (rs(1_499), rs(1_499)), "new UPI goes straight to the bank");
    assert_eq!(s.old_upi_clearing().unwrap(), rs(1_499));
    assert_eq!(s.move_old_upi_to_bank(&owner, sbi).unwrap(), rs(1_499));
    assert_eq!((bal(&s, acct::UPI_CLEARING), bal(&s, acct::BANK)), (Paise::ZERO, rs(2_998)));
    assert!(s.move_old_upi_to_bank(&owner, sbi).is_err(), "nothing is left to move");
    let audited: bool = s.conn().query_row("SELECT EXISTS(SELECT 1 FROM audit_events WHERE action = 'upi.move_old')", [], |r| r.get(0)).unwrap();
    assert!(audited);
    healthy(&s);
}

#[test]
fn payment_app_upi_settles_into_the_bank_later() {
    let Shop { mut s, owner, vid, sbi, .. } = shop();
    let app = s
        .add_upi_id(&owner, &UpiIdInput { bank_account_id: sbi, upi_id: "demosilks@paytm".into(), payee_name: "Demo Silks".into(), business: true, direct: false, merchant_code: String::new(), cashier_allowed: true })
        .unwrap();
    let clearing = s.upi_id(app).unwrap().clearing_code.unwrap();
    assert_eq!(clearing, "1021");
    let c = cart(&s, vid, 1, None);
    s.finalize_sale(&owner, &c, &checkout(vec![(PaymentMode::Upi, rs(1_499))], Some(app), Paise::ZERO)).unwrap();
    assert_eq!((bal(&s, &clearing), bal(&s, acct::BANK)), (rs(1_499), Paise::ZERO));
    assert_eq!(s.upi_to_settle(app).unwrap(), rs(1_499));
    s.record_upi_settlement(&owner, app, rs(1_489), rs(10)).unwrap();
    assert_eq!((bal(&s, &clearing), bal(&s, acct::BANK), bal(&s, acct::MISC_EXPENSE)), (Paise::ZERO, rs(1_489), rs(10)));
    assert!(s.record_upi_settlement(&owner, app, rs(1), Paise::ZERO).is_err());
    healthy(&s);
}

#[test]
fn a_bill_still_waiting_for_upi_is_edited_and_waits_again_for_its_new_total() {
    let Shop { mut s, owner, vid, upi_hdfc, .. } = shop();
    // ₹499 cash, ₹1,000 by a QR on the bank not used by default; then ₹100 comes off.
    let (sale, _) = print_with_qr(&mut s, &owner, vid, rs(499), Some(upi_hdfc));
    let check = s.edit_check(sale.invoice_id).unwrap();
    assert_eq!((check.blocked, check.paid_before, check.waiting, check.waiting_upi), (None, rs(499), rs(1_000), Some(upi_hdfc)));
    let old = s.upi_waiting().unwrap()[0].id;
    let edit = Cart { bill_discount: rs(100).0, discount_reason: "Customer negotiation".into(), ..s.cart_for_edit(sale.invoice_id).unwrap() };
    let r = s.edit_bill(&owner, sale.invoice_id, &edit, &checkout(vec![], Some(upi_hdfc), rs(900)), "").unwrap();
    assert_eq!((r.sale.number.as_str(), r.sale.total, r.sale.due), (sale.number.as_str(), rs(1_399), Paise::ZERO));
    // One wait, the new one: the old bill's QR is no longer expected.
    let waits = s.upi_waiting().unwrap();
    assert_eq!(waits.iter().map(|w| (w.invoice_id, w.left, w.upi_id)).collect::<Vec<_>>(), vec![(r.sale.invoice_id, rs(900), Some(upi_hdfc))]);
    assert!(s.upi_received(&owner, old, rs(1_000), "").is_err());
    let still = s.bill_still_to_pay(r.sale.invoice_id).unwrap();
    assert_eq!((still.waiting, still.left, still.upi_id), (rs(900), Paise::ZERO, Some(upi_hdfc)));
    assert_eq!((bal(&s, acct::UPI_WAITING), bal(&s, acct::CASH), bal(&s, "1011")), (rs(900), rs(499), Paise::ZERO));
    healthy(&s);
    s.upi_received(&owner, waits[0].id, rs(900), "").unwrap();
    assert_eq!((bal(&s, acct::UPI_WAITING), bal(&s, "1011")), (Paise::ZERO, rs(900)));
    healthy(&s);
}

#[test]
fn a_qr_bill_is_edited_after_its_upi_is_in() {
    let Shop { mut s, owner, vid, .. } = shop();
    let (sale, _) = print_with_qr(&mut s, &owner, vid, Paise::ZERO, None);
    let w = s.upi_waiting().unwrap()[0].id;
    s.upi_received(&owner, w, rs(1_499), "").unwrap();
    let check = s.edit_check(sale.invoice_id).unwrap();
    assert_eq!((check.blocked, check.paid_before), (None, rs(1_499)));
    let bank = bal(&s, acct::BANK);

    // Two kurtis now: only the second one's ₹1,499 is paid, in cash.
    let mut edit = s.cart_for_edit(sale.invoice_id).unwrap();
    edit.lines[0].qty = Qty::units(2).0;
    let r = s.edit_bill(&owner, sale.invoice_id, &edit, &checkout(vec![(PaymentMode::Cash, rs(1_499))], None, Paise::ZERO), "Took two").unwrap();
    assert_eq!((r.sale.number.as_str(), r.sale.total), (sale.number.as_str(), rs(2_998)));
    assert_eq!((bal(&s, acct::BANK), bal(&s, acct::UPI_WAITING)), (bank, Paise::ZERO), "the UPI that came in stays in the bank");
    healthy(&s);

    // Back to one: ₹1,499 goes back. The UPI is handed back from the bank it came into.
    let mut edit = s.cart_for_edit(r.sale.invoice_id).unwrap();
    edit.lines[0].qty = Qty::ONE.0;
    let r2 = s.edit_bill(&owner, r.sale.invoice_id, &edit, &checkout(vec![], None, Paise::ZERO), "Took one after all").unwrap();
    assert_eq!(r2.sale.total, rs(1_499));
    assert_eq!(r2.given_back.iter().map(|(_, a)| *a).sum::<Paise>(), rs(1_499));
    healthy(&s);
}

#[test]
fn an_edited_bill_remembers_the_upi_it_was_paid_with() {
    let Shop { mut s, owner, vid, upi_sbi, .. } = shop();
    let off = |s: &Store, id: i64, rupees: i64| Cart { bill_discount: rs(rupees).0, discount_reason: "Customer negotiation".into(), ..s.cart_for_edit(id).unwrap() };
    let nothing = || checkout(vec![], None, Paise::ZERO);

    // Paid by UPI, then ₹30 taken off: the copy still knows the UPI and what is left of it.
    let sale = s.finalize_sale(&owner, &cart(&s, vid, 1, None), &checkout(vec![(PaymentMode::Upi, rs(1_499))], None, Paise::ZERO)).unwrap();
    assert!(s.invoice(sale.invoice_id).unwrap().carried.is_empty(), "nothing is carried on a bill never edited");
    let edit = off(&s, sale.invoice_id, 30);
    let r = s.edit_bill(&owner, sale.invoice_id, &edit, &nothing(), "").unwrap();
    let doc = s.invoice(r.sale.invoice_id).unwrap();
    assert_eq!((doc.carried.clone(), doc.parts.len()), (vec![(PaymentMode::Upi, Some(upi_sbi), rs(1_469))], 0));
    let days = |s: &Store, mode| s.days_paid_before(r.sale.invoice_id, mode).unwrap();
    assert_eq!((days(&s, PaymentMode::Upi), days(&s, PaymentMode::Cash)), (vec![retail_store::clock::fmt_date(retail_store::clock::today())], vec![]));
    healthy(&s);

    // Changed again: still the UPI, less what went back both times.
    let edit = off(&s, r.sale.invoice_id, 50);
    let r = s.edit_bill(&owner, r.sale.invoice_id, &edit, &nothing(), "").unwrap();
    assert_eq!(s.invoice(r.sale.invoice_id).unwrap().carried, vec![(PaymentMode::Upi, Some(upi_sbi), rs(1_449))]);
    assert_eq!(bal(&s, acct::BANK), rs(1_449));
    healthy(&s);
}

#[test]
fn money_given_back_on_one_edit_is_not_given_back_again_on_the_next() {
    let Shop { mut s, owner, vid, upi_sbi, .. } = shop();
    // One kurti by UPI, a second added and paid in cash, then the second taken off again.
    let sale = s.finalize_sale(&owner, &cart(&s, vid, 1, None), &checkout(vec![(PaymentMode::Upi, rs(1_499))], None, Paise::ZERO)).unwrap();
    let mut edit = s.cart_for_edit(sale.invoice_id).unwrap();
    edit.lines[0].qty = Qty::units(2).0;
    let r = s.edit_bill(&owner, sale.invoice_id, &edit, &checkout(vec![(PaymentMode::Cash, rs(1_499))], None, Paise::ZERO), "").unwrap();
    let mut edit = s.cart_for_edit(r.sale.invoice_id).unwrap();
    edit.lines[0].qty = Qty::ONE.0;
    let r = s.edit_bill(&owner, r.sale.invoice_id, &edit, &checkout(vec![], None, Paise::ZERO), "").unwrap();
    assert_eq!(r.given_back, vec![(PaymentMode::Cash, rs(1_499))]);
    // The cash went back, so what is left on the bill is the UPI.
    assert_eq!(s.invoice(r.sale.invoice_id).unwrap().carried, vec![(PaymentMode::Upi, Some(upi_sbi), rs(1_499))]);
    // Cancelled now, the UPI goes back from the bank, and the cash drawer is left alone.
    let why = retail_store::sales::OwnerOverride { owner: owner.clone(), reason: "Test".into() };
    s.cancel_bill(&owner, r.sale.invoice_id, &why).unwrap();
    assert_eq!((bal(&s, acct::CASH), bal(&s, acct::BANK)), (Paise::ZERO, Paise::ZERO));
    healthy(&s);
}

#[test]
fn upi_marked_received_by_mistake_waits_again_with_its_qr() {
    let Shop { mut s, owner, cashier, vid, upi_sbi, .. } = shop();
    let why = |reason: &str| retail_store::sales::OwnerOverride { owner: owner.clone(), reason: reason.into() };
    // The cashier pressed "UPI received · Finish bill", but the money never came.
    let c = cart(&s, vid, 1, None);
    let sale = s.finalize_sale(&cashier, &c, &checkout(vec![(PaymentMode::Upi, rs(1_499))], None, Paise::ZERO)).unwrap();
    assert_eq!((bal(&s, acct::BANK), s.bill_still_to_pay(sale.invoice_id).unwrap().for_qr()), (rs(1_499), Paise::ZERO), "paid: a copy asks for nothing");
    let row = s.invoices("", None, None, 10).unwrap().into_iter().find(|b| b.id == sale.invoice_id).unwrap();
    assert_eq!((row.paid_by.clone(), row.upi_waiting), (vec![PaymentMode::Upi], false));
    let doc = s.invoice(sale.invoice_id).unwrap();
    assert_eq!(doc.parts.len(), 1);
    let part = doc.parts[0].clone();
    assert_eq!((part.mode, part.amount, part.to.as_str(), part.utr.as_str(), part.upi_id), (PaymentMode::Upi, rs(1_499), "SBI current account", "", Some(upi_sbi)));

    // Only the owner, with a reason, and only for a UPI payment on a standing shop bill.
    let by_cashier = retail_store::sales::OwnerOverride { owner: cashier.clone(), reason: "It did not come".into() };
    assert!(s.upi_not_arrived(&cashier, &by_cashier, part.id).is_err(), "a cashier cannot approve it");
    assert!(matches!(s.upi_not_arrived(&cashier, &why("  "), part.id), Err(StoreError::Invalid(m)) if m.contains("Write why")));
    let cash_sale = s.finalize_sale(&cashier, &cart(&s, vid, 1, None), &checkout(vec![(PaymentMode::Cash, rs(1_499))], None, Paise::ZERO)).unwrap();
    let cash_part = s.invoice(cash_sale.invoice_id).unwrap().parts[0].id;
    assert!(matches!(s.upi_not_arrived(&owner, &why("x"), cash_part), Err(StoreError::Invalid(m)) if m.contains("Only a UPI payment")));
    healthy(&s);

    let wait = s.upi_not_arrived(&cashier, &why("Customer's app showed failed"), part.id).unwrap();
    assert_eq!((bal(&s, acct::BANK), bal(&s, acct::UPI_WAITING)), (Paise::ZERO, rs(1_499)), "the money leaves the bank book");
    let still = s.bill_still_to_pay(sale.invoice_id).unwrap();
    assert_eq!((still.waiting, still.left, still.upi_id), (rs(1_499), Paise::ZERO, Some(upi_sbi)), "a reprint asks for it by QR again");
    let doc = s.invoice(sale.invoice_id).unwrap();
    assert_eq!((doc.paid, doc.due, doc.upi_waiting, doc.parts.len()), (Paise::ZERO, Paise::ZERO, rs(1_499), 0));
    let w = s.upi_wait(wait).unwrap();
    assert_eq!((w.invoice_id, w.left, w.cashier.as_str()), (sale.invoice_id, rs(1_499), "Ravi"));
    let row = s.invoices("", None, None, 10).unwrap().into_iter().find(|b| b.id == sale.invoice_id).unwrap();
    assert_eq!((row.paid_by.clone(), row.upi_waiting), (vec![], true));
    let audited: String = s.conn().query_row("SELECT detail FROM audit_events WHERE action = 'upi.not_arrived'", [], |r| r.get(0)).unwrap();
    assert!(audited.contains("Customer's app showed failed") && audited.contains(&sale.number), "{audited}");
    assert!(s.upi_not_arrived(&owner, &why("again"), part.id).is_err(), "the payment is gone; it cannot be taken back twice");
    healthy(&s);

    // The customer pays by the printed QR: it is paid again, with its UPI reference.
    s.upi_received(&cashier, wait, rs(1_499), "4321 0987 6543").unwrap();
    let doc = s.invoice(sale.invoice_id).unwrap();
    assert_eq!((doc.paid, doc.upi_waiting, doc.parts[0].utr.as_str()), (rs(1_499), Paise::ZERO, "432109876543"));
    assert_eq!((bal(&s, acct::BANK), bal(&s, acct::UPI_WAITING)), (rs(1_499), Paise::ZERO));
    healthy(&s);
}

#[test]
fn only_the_upi_part_of_a_split_bill_waits_again_and_returned_bills_keep_their_money() {
    let Shop { mut s, owner, vid, .. } = shop();
    let why = || retail_store::sales::OwnerOverride { owner: owner.clone(), reason: "Not on the shop's phone".into() };
    let c = cart(&s, vid, 1, None);
    let sale = s.finalize_sale(&owner, &c, &checkout(vec![(PaymentMode::Cash, rs(499)), (PaymentMode::Upi, rs(1_000))], None, Paise::ZERO)).unwrap();
    let row = s.invoices("", None, None, 10).unwrap().into_iter().find(|b| b.id == sale.invoice_id).unwrap();
    assert_eq!(row.paid_by, vec![PaymentMode::Cash, PaymentMode::Upi]);
    let upi = s.invoice(sale.invoice_id).unwrap().parts.iter().find(|p| p.mode == PaymentMode::Upi).unwrap().id;
    s.upi_not_arrived(&owner, &why(), upi).unwrap();
    let doc = s.invoice(sale.invoice_id).unwrap();
    assert_eq!((doc.paid, doc.upi_waiting, doc.payments.clone()), (rs(499), rs(1_000), vec![(PaymentMode::Cash, rs(499))]));
    assert_eq!(s.bill_still_to_pay(sale.invoice_id).unwrap().for_qr(), rs(1_000));
    assert_eq!(bal(&s, acct::CASH), rs(499), "the cash stays");
    healthy(&s);

    // Items came back: the bill's money stays as it is.
    let sale = s.finalize_sale(&owner, &cart(&s, vid, 2, None), &checkout(vec![(PaymentMode::Upi, rs(2_998))], None, Paise::ZERO)).unwrap();
    let line = s.return_info(sale.invoice_id).unwrap().lines[0].line_id;
    let ret = ReturnRequest {
        invoice_id: sale.invoice_id,
        lines: vec![(line, Qty::units(1))],
        reason: "Size does not fit".into(),
        destination: Destination::Available,
        settlement: Settlement::Refund(PaymentMode::Cash),
        client_key: new_client_key(),
        late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
    };
    s.post_return(&owner, &ret).unwrap();
    let upi = s.invoice(sale.invoice_id).unwrap().parts[0].id;
    assert!(matches!(s.upi_not_arrived(&owner, &why(), upi), Err(StoreError::Invalid(m)) if m.contains("already came back")));
    // A cancelled bill neither.
    let sale = s.finalize_sale(&owner, &cart(&s, vid, 1, None), &checkout(vec![(PaymentMode::Upi, rs(1_499))], None, Paise::ZERO)).unwrap();
    let upi = s.invoice(sale.invoice_id).unwrap().parts[0].id;
    s.cancel_bill(&owner, sale.invoice_id, &why()).unwrap();
    assert!(s.upi_not_arrived(&owner, &why(), upi).is_err());
    healthy(&s);
}
