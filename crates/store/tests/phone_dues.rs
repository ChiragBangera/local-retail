//! Money still to come, on the owner's phone and on the computer's Dues page: who owes, longest first, the words of
//! a reminder, and a reminder recorded from the phone (UI/UX foundation §18.23).

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::bank::UpiIdInput;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::{fmt_date, today};
use retail_store::customers::CustomerDetails;
use retail_store::parties::{CustomerInput, VendorInput};
use retail_store::phones::PairedPhone;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, FinalizedSale, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::tailoring::{JobInput, TailoringOrderInput};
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
    /// A shirt at ₹1,000.
    vid: i64,
}

fn shop(mut s: Store) -> Shop {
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
    let bank = s.bank_accounts().unwrap()[0].id;
    s.add_upi_id(&owner, &UpiIdInput { bank_account_id: bank, upi_id: "demosilks@one".into(), payee_name: "Demo Silks".into(), business: true, direct: true, merchant_code: String::new(), cashier_allowed: true }).unwrap();
    Shop { s, owner, vid }
}

/// `qty` shirts at ₹1,000 bought `days` ago with `cash` paid and the rest left.
fn owes(s: &mut Store, owner: &User, vid: i64, qty: i64, cash: i64, days: i64, name: &str, phone: &str) -> FinalizedSale {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::None, rate_override_bps: None }],
        customer: Some(CartCustomer { name: name.into(), phone: phone.into(), ..Default::default() }),
        ..Default::default()
    };
    let payments = if cash == 0 { vec![] } else { vec![(PaymentMode::Cash, rs(cash))] };
    let sale = s
        .finalize_sale(owner, &cart, &Checkout { payments, client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO, upi_id: None, upi_waiting: Paise::ZERO })
        .unwrap();
    s.conn().execute("UPDATE sales_invoices SET date = ?1 WHERE id = ?2", rusqlite::params![fmt_date(today() - time::Duration::days(days)), sale.invoice_id]).unwrap();
    sale
}

fn id_of(s: &Store, phone: &str) -> i64 {
    s.customer_by_phone(phone).unwrap().unwrap().id
}

fn reminders_go_back(s: &Store, days: i64) {
    s.conn().execute("UPDATE reminders SET date = date(date, ?1)", [format!("-{days} day")]).unwrap();
}

fn count(s: &Store, action: &str) -> i64 {
    s.conn().query_row("SELECT COUNT(*) FROM reminders WHERE action = ?1", [action], |r| r.get(0)).unwrap()
}

const ASHA: &str = "9876543210";
const MEENA: &str = "9123456780";
const GEETA: &str = "9000000002";

#[test]
fn everyone_who_owes_is_listed_the_longest_unpaid_first() {
    let Shop { mut s, owner, vid } = shop(Store::open_in_memory().unwrap());
    assert!(s.customers_owing().unwrap().is_empty());
    owes(&mut s, &owner, vid, 2, 500, 3, "Asha Rao", ASHA);
    let old = owes(&mut s, &owner, vid, 1, 400, 40, "Meena Shetty", MEENA);
    owes(&mut s, &owner, vid, 1, 0, 10, "Meena Shetty", MEENA);
    owes(&mut s, &owner, vid, 1, 1_000, 60, "Paid Up", "9000000001");
    let kamala = s.save_customer(&owner, None, &CustomerInput { name: "Kamala Bai".into(), ..Default::default() }).unwrap();
    s.add_opening_balance(&owner, "customer", kamala, rs(700), "Old book").unwrap();
    s.conn().execute("UPDATE opening_balances SET date = ?1", [fmt_date(today() - time::Duration::days(90))]).unwrap();
    // Stitching money is the tailoring business's own.
    let order = TailoringOrderInput {
        customer: CartCustomer { name: "Lakshmi".into(), phone: "9845012345".into(), ..Default::default() },
        due_on: Some(today()),
        jobs: vec![JobInput { job_type: "Blouse".into(), fabric_source: "customer".into(), charge: rs(600), ..Default::default() }],
        ..Default::default()
    };
    let oid = s.create_tailoring_order(&owner, &order).unwrap().0;
    s.set_tailoring_status(&owner, oid, "ready", "").unwrap();
    s.deliver_tailoring_order(&owner, oid, &[(PaymentMode::Cash, rs(100))], &new_client_key()).unwrap();

    let list = s.customers_owing().unwrap();
    let seen: Vec<_> = list.iter().map(|o| (o.name.as_str(), o.amount, o.days, o.late, o.has_mobile)).collect();
    assert_eq!(seen, [("Kamala Bai", rs(700), 90, true, false), ("Meena Shetty", rs(1_600), 40, true, true), ("Asha Rao", rs(1_500), 3, false, true)]);
    let sum: Paise = list.iter().map(|o| o.amount).sum();
    assert_eq!(sum, s.account_balance(retail_domain::accounting::acct::RECEIVABLES).unwrap(), "the total to come is the books' own figure");

    // Money on the account clears the oldest bill: the newer one says how long now.
    let meena = id_of(&s, MEENA);
    s.receive_due(&owner, meena, PaymentMode::Cash, rs(600), "").unwrap();
    let now = s.customer_owing(meena).unwrap().unwrap();
    assert_eq!((now.amount, now.days, now.late), (rs(1_000), 10, false));
    assert!(s.unpaid_charges(meena).unwrap().iter().all(|u| u.invoice_id != Some(old.invoice_id)));
    s.receive_due(&owner, meena, PaymentMode::Cash, rs(1_000), "").unwrap();
    assert_eq!(s.customer_owing(meena).unwrap(), None);
    assert_eq!(s.customers_owing().unwrap().len(), 2);

    // Money on the newer bill leaves the older one the longest unpaid, and each customer owes
    // here what their own page on the computer says.
    let older = owes(&mut s, &owner, vid, 1, 0, 50, "Geeta Pai", GEETA);
    let newer = owes(&mut s, &owner, vid, 1, 0, 5, "Geeta Pai", GEETA);
    let geeta = id_of(&s, GEETA);
    s.receive_bill_due(&owner, newer.invoice_id, PaymentMode::Cash, rs(300), None).unwrap();
    let now = s.customer_owing(geeta).unwrap().unwrap();
    assert_eq!((now.amount, now.days), (rs(1_700), 50));
    s.receive_bill_due(&owner, older.invoice_id, PaymentMode::Cash, rs(1_000), None).unwrap();
    let now = s.customer_owing(geeta).unwrap().unwrap();
    assert_eq!((now.amount, now.days), (rs(700), 5));
    for o in s.customers_owing().unwrap() {
        assert_eq!(o.amount, s.customer(o.customer_id).unwrap().dues, "{}", o.name);
    }
    healthy(&s);
}

#[test]
fn a_reminder_names_the_bill_only_when_there_is_one() {
    let Shop { mut s, owner, vid } = shop(Store::open_in_memory().unwrap());
    let one = owes(&mut s, &owner, vid, 1, 400, 40, "Asha Rao", ASHA);
    let asha = id_of(&s, ASHA);
    let m = s.dues_message(asha).unwrap().unwrap();
    assert_eq!(m.phone, ASHA);
    assert_eq!(m.words, format!("Namaste Asha, a gentle reminder from Demo Silks: ₹600.00 is pending from your bill {}. You can pay by UPI to demosilks@one. Thank you.", one.number));

    // Two bills: the whole amount, and neither bill is blamed for it.
    owes(&mut s, &owner, vid, 1, 0, 20, "Asha Rao", ASHA);
    let several = "Namaste Asha, a gentle reminder from Demo Silks: ₹1,600.00 is pending. You can pay by UPI to demosilks@one. Thank you.";
    assert_eq!(s.dues_message(asha).unwrap().unwrap().words, several);

    // Old dues have no bill; old dues and a bill are more than the bill.
    s.save_customer(&owner, None, &CustomerInput { name: "Kamala Bai".into(), phone: MEENA.into(), ..Default::default() }).unwrap();
    let kamala = id_of(&s, MEENA);
    s.add_opening_balance(&owner, "customer", kamala, rs(700), "Old book").unwrap();
    assert!(s.dues_message(kamala).unwrap().unwrap().words.contains("Demo Silks: ₹700.00 is pending. You can"));
    owes(&mut s, &owner, vid, 1, 0, 2, "Kamala Bai", MEENA);
    assert!(s.dues_message(kamala).unwrap().unwrap().words.contains("Demo Silks: ₹1,700.00 is pending. You can"));
    healthy(&s);
}

#[test]
fn the_owners_own_words_keep_the_amount_when_no_bill_is_named() {
    let Shop { mut s, owner, vid } = shop(Store::open_in_memory().unwrap());
    let one = owes(&mut s, &owner, vid, 1, 400, 40, "Asha Rao", ASHA);
    let asha = id_of(&s, ASHA);
    let words = |s: &Store| s.dues_message(asha).unwrap().unwrap().words;
    s.set_reminder_message(&owner, "dues", "en", "Dear {name}, {amount} is still to come. It is for bill {bill}. Regards, {shop}").unwrap();
    assert_eq!(words(&s), format!("Dear Asha, ₹600.00 is still to come. It is for bill {}. Regards, Demo Silks", one.number));
    owes(&mut s, &owner, vid, 1, 0, 20, "Asha Rao", ASHA);
    assert_eq!(words(&s), "Dear Asha, ₹1,600.00 is still to come. Regards, Demo Silks", "only the sentence about the bill goes");
    // Amount and bill in one sentence: without it nobody would know what to pay.
    s.set_reminder_message(&owner, "dues", "en", "Dear {name}. Please pay {amount} for bill {bill}. Regards, {shop}").unwrap();
    assert!(words(&s).contains("₹1,600.00 is pending. You can pay by UPI"), "{}", words(&s));
    // The first message with other words round it keeps them.
    s.set_reminder_message(&owner, "dues", "en", "Hello {name}: {amount} is pending from your bill {bill}. See you soon.").unwrap();
    assert_eq!(words(&s), "Hello Asha: ₹1,600.00 is pending. See you soon.");
    // Words that ask by the bill alone would be left with a greeting and nothing asked for.
    s.set_reminder_message(&owner, "dues", "en", "Dear {name}. Your bill {bill} is not paid yet. Thank you.").unwrap();
    assert!(words(&s).contains("₹1,600.00 is pending"), "{}", words(&s));
    // Words with neither are the owner's to choose.
    s.set_reminder_message(&owner, "dues", "en", "Dear {name}, please visit us.").unwrap();
    assert_eq!(words(&s), "Dear Asha, please visit us.");
}

#[test]
fn a_hindi_message_loses_only_the_sentence_about_the_bill() {
    let Shop { mut s, owner, vid } = shop(Store::open_in_memory().unwrap());
    owes(&mut s, &owner, vid, 1, 400, 40, "Asha Rao", ASHA);
    owes(&mut s, &owner, vid, 1, 0, 20, "Asha Rao", ASHA);
    let asha = id_of(&s, ASHA);
    s.save_customer_details(&owner, asha, &CustomerDetails { language: "hi".into(), ..Default::default() }).unwrap();
    // Hindi ends a sentence with a danda.
    s.set_reminder_message(&owner, "dues", "hi", "नमस्ते {name}, {amount} बाकी है। बिल {bill} देखें। धन्यवाद।").unwrap();
    assert_eq!(s.dues_message(asha).unwrap().unwrap().words, "नमस्ते Asha, ₹1,600.00 बाकी है। धन्यवाद।");
}

#[test]
fn nobody_is_messaged_against_their_wish_or_without_a_mobile() {
    let Shop { mut s, owner, vid } = shop(Store::open_in_memory().unwrap());
    owes(&mut s, &owner, vid, 1, 0, 20, "Asha Rao", ASHA);
    let asha = id_of(&s, ASHA);
    s.save_customer_details(&owner, asha, &CustomerDetails { no_messages: true, ..Default::default() }).unwrap();
    assert_eq!(s.dues_message(asha).unwrap(), None);
    assert!(s.customer_owing(asha).unwrap().unwrap().no_messages);
    let kamala = s.save_customer(&owner, None, &CustomerInput { name: "Kamala Bai".into(), ..Default::default() }).unwrap();
    s.add_opening_balance(&owner, "customer", kamala, rs(700), "Old book").unwrap();
    assert_eq!(s.dues_message(kamala).unwrap(), None);
    assert_eq!(s.dues_message(9_999).unwrap(), None);
    // And nothing once it is paid.
    owes(&mut s, &owner, vid, 1, 0, 20, "Meena", MEENA);
    let meena = id_of(&s, MEENA);
    assert!(s.dues_message(meena).unwrap().is_some());
    s.receive_due(&owner, meena, PaymentMode::Cash, rs(1_000), "").unwrap();
    assert_eq!(s.dues_message(meena).unwrap(), None);
}

#[test]
fn a_dues_message_is_recorded_once_a_day() {
    let Shop { mut s, owner, vid } = shop(Store::open_in_memory().unwrap());
    owes(&mut s, &owner, vid, 1, 0, 20, "Asha Rao", ASHA);
    let asha = id_of(&s, ASHA);
    for _ in 0..2 {
        s.record_reminder(&owner, asha, "dues", 0, "sent", "", rs(1_000)).unwrap();
    }
    assert_eq!(count(&s, "sent"), 1, "a retry, or the phone and the computer both");
    // The computer's Sent can carry a note: it is kept on the reminder already there.
    let note = |s: &Store| s.conn().query_row("SELECT note FROM reminders WHERE action = 'sent'", [], |r| r.get::<_, String>(0)).unwrap();
    s.record_reminder(&owner, asha, "dues", 0, "sent", "Will pay Saturday", rs(1_000)).unwrap();
    assert_eq!((count(&s, "sent"), note(&s)), (1, "Will pay Saturday".into()));
    s.record_reminder(&owner, asha, "dues", 0, "sent", "", rs(1_000)).unwrap();
    s.record_reminder(&owner, asha, "dues", 0, "sent", "Will pay Saturday", rs(1_000)).unwrap();
    assert_eq!(note(&s), "Will pay Saturday", "saying it again adds nothing");
    s.record_reminder(&owner, asha, "dues", 0, "sent", "Half now", rs(1_000)).unwrap();
    assert_eq!((count(&s, "sent"), note(&s)), (1, "Will pay Saturday; Half now".into()));
    // A call has its own note, so each is kept.
    for note in ["No answer", "Will pay Saturday"] {
        s.record_reminder(&owner, asha, "dues", 0, "called", note, rs(1_000)).unwrap();
    }
    assert_eq!(count(&s, "called"), 2);
    s.record_reminder(&owner, asha, "dues", 0, "called", " ", rs(1_000)).unwrap();
    assert_eq!(count(&s, "called"), 2, "Called pressed again with nothing to add");
    reminders_go_back(&s, 1);
    s.record_reminder(&owner, asha, "dues", 0, "sent", "", rs(1_000)).unwrap();
    assert_eq!(count(&s, "sent"), 2, "another day is another reminder");
}

#[test]
fn a_reminder_sent_from_the_phone_is_the_paired_owners() {
    let dir = std::env::temp_dir().join(format!("retail-dues-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("demo.sqlite");
    let Shop { mut s, owner, vid } = shop(Store::open(&db).unwrap());
    owes(&mut s, &owner, vid, 1, 0, 100, "Asha Rao", ASHA);
    let asha = id_of(&s, ASHA);
    s.pair_phone(&owner, "A", 3219, &[7; 64], true).unwrap();
    let phone: PairedPhone = s.paired_phones().unwrap().remove(0);
    let seen = |s: &Store| phone.read_snapshot(s.path().unwrap(), |v| Ok((v.customers_owing()?, v.dues_message(asha)?))).unwrap();

    // The phone reads the same through its own read-only view.
    let (list, message) = seen(&s);
    assert_eq!((list.len(), list[0].reminded), (1, None));
    assert_eq!(message, s.dues_message(asha).unwrap());

    for _ in 0..2 {
        s.phone_reminded(&phone, asha).unwrap();
    }
    assert_eq!(count(&s, "sent"), 1);
    let kept: (i64, i64) = s.conn().query_row("SELECT amount, created_by FROM reminders", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(kept, (rs(1_000).0, owner.id), "the amount is worked out here, and it is the owner's");
    assert_eq!(seen(&s).0[0].reminded, Some(today()));
    assert!(!s.customer_owing(asha).unwrap().unwrap().remind, "the computer does not ask again today");
    assert!(s.phone_reminded(&phone, 9_999).is_err());

    // Three reminders end the asking, never the list.
    for _ in 0..3 {
        reminders_go_back(&s, 16);
        s.phone_reminded(&phone, asha).unwrap();
    }
    reminders_go_back(&s, 30);
    assert!(!s.customers_owing().unwrap()[0].remind);
    assert_eq!(s.customers_owing().unwrap().len(), 1);

    // Paid while the owner was in WhatsApp: the message did go, so it is kept.
    s.receive_due(&owner, asha, PaymentMode::Cash, rs(1_000), "").unwrap();
    s.phone_reminded(&phone, asha).unwrap();
    assert_eq!(count(&s, "sent"), 5);

    s.remove_phone(&owner, owner.id).unwrap();
    assert!(matches!(s.phone_reminded(&phone, asha), Err(StoreError::NotFound(_))), "a removed phone records nothing");
    healthy(&s);
    drop(s);
    std::fs::remove_dir_all(dir).unwrap();
}
