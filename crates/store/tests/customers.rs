//! Customers and reminders (Customers PRD §11 acceptance): details and consent, what a
//! customer buys, the counter card, reminders for dues and stitching, merging, and removing.

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::bank::UpiIdInput;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::{fmt_date, today};
use retail_store::customers::CustomerDetails;
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, new_client_key};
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
    cashier: User,
    kurti_m: i64,
    kurti_l: i64,
    trouser: i64,
    saree: i64,
}

fn product(s: &mut Store, owner: &User, name: &str, brand: &str, section: &str, category: &str, sizes: &[&str], price: i64) -> Vec<i64> {
    for (d, v) in [(retail_store::details::Detail::Brand, brand), (retail_store::details::Detail::Section, section), (retail_store::details::Detail::Category, category)] {
        if !v.is_empty() && s.listed_value(d.clone(), v).unwrap().is_none() {
            s.add_detail_value(owner, d, v).unwrap();
        }
    }
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                sub_item: String::new(),
                item: name.into(), model: String::new(),
                brand: brand.into(),
                department: section.into(),
                category: category.into(),
                kind: ProductKind::Garment,
                hsn: "620444".into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![],
                variants: sizes.iter().map(|z| VariantInput { size: z.to_string(), color: "Teal".into(), price: rs(price), mrp: rs(price), ..Default::default() }).collect(),
            },
        )
        .unwrap();
    s.product_variants(pid).unwrap().into_iter().map(|v| v.variant_id).collect()
}

fn shop() -> Shop {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "Demo Silks".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let k = product(&mut s, &owner, "Cotton Kurti", "Biba", "Womenswear", "Kurtis", &["M", "L"], 1_000);
    let t = product(&mut s, &owner, "Classic Trouser", "Peter England", "Menswear", "Trousers", &["32"], 1_500);
    let sa = product(&mut s, &owner, "Mysore Silk Saree", "", "Sarees", "Silk Sarees", &[""], 8_000);
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "Metro".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let lines = [k[0], k[1], t[0], sa[0]].iter().map(|v| PurchaseLineDraft { variant_id: *v, qty: Qty::units(20), rate: rs(500), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }).collect();
    let draft = PurchaseDraft { vendor_id: vendor, supplier_bill_no: "M-1".into(), bill_date: today(), received_date: today(), bill_discount: Default::default(), round_off: Paise::ZERO, notes: String::new(), lines };
    let bill = s.save_purchase_draft(&owner, None, &draft).unwrap();
    s.post_purchase(&owner, bill, &[]).unwrap();
    let sbi = s.bank_accounts().unwrap()[0].id;
    s.add_upi_id(&owner, &UpiIdInput { bank_account_id: sbi, upi_id: "demosilks@sbi".into(), payee_name: "Demo Silks".into(), business: true, direct: true, merchant_code: String::new(), cashier_allowed: true }).unwrap();
    let cid = s.add_cashier(&owner, "Ravi", "1357").unwrap();
    // Ravi takes stitching orders (Users and Access PRD §6).
    s.set_allowances(&owner, cid, retail_store::people::Allowances::SENIOR_STAFF).unwrap();
    Shop { s, owner, cashier: User { id: cid, name: "Ravi".into(), role: "cashier".into() }, kurti_m: k[0], kurti_l: k[1], trouser: t[0], saree: sa[0] }
}

fn customer(name: &str, phone: &str) -> Option<CartCustomer> {
    Some(CartCustomer { name: name.into(), phone: phone.into(), ..Default::default() })
}

/// A bill for `items` (variant, quantity), paying `paid` in cash and leaving the rest due.
fn bill(s: &mut Store, user: &User, who: Option<CartCustomer>, items: &[(i64, i64)], paid: Option<Paise>) -> (i64, Paise) {
    let lines = items
        .iter()
        .map(|(vid, q)| {
            let v = s.variant(*vid).unwrap();
            CartLine { variant_id: Some(*vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(*q).0, discount: CartDiscount::None, rate_override_bps: None }
        })
        .collect();
    let cart = Cart { lines, customer: who, ..Default::default() };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let pay = paid.unwrap_or(total);
    let co = Checkout { payments: if pay.0 > 0 { vec![(PaymentMode::Cash, pay)] } else { vec![] }, client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO, upi_id: None, upi_waiting: Paise::ZERO };
    let sale = s.finalize_sale(user, &cart, &co).unwrap();
    (sale.invoice_id, total)
}

fn id_of(s: &Store, phone: &str) -> i64 {
    s.customer_by_phone(phone).unwrap().unwrap().id
}

/// Moves a bill, and everything dated with it, `days` into the past.
fn age_bill(s: &Store, invoice: i64, days: i64) {
    s.conn().execute("UPDATE sales_invoices SET date = date(date, ?1) WHERE id = ?2", (format!("-{days} day"), invoice)).unwrap();
}

/// As if `days` went by: bills, payments, and reminders all move that far into the past.
fn age_reminders(s: &Store, days: i64) {
    let by = format!("-{days} day");
    s.conn().execute("UPDATE reminders SET date = date(date, ?1), skip_until = date(skip_until, ?1)", [&by]).unwrap();
    s.conn().execute("UPDATE sales_invoices SET date = date(date, ?1)", [&by]).unwrap();
    s.conn().execute("UPDATE payments SET date = date(date, ?1)", [&by]).unwrap();
}

#[test]
fn details_consent_and_what_a_customer_buys() {
    let Shop { mut s, owner, cashier, kurti_m, kurti_l, trouser, saree } = shop();
    let asha = customer("Asha Rao", "9876543210");
    bill(&mut s, &cashier, asha.clone(), &[(kurti_m, 2), (trouser, 1)], None);
    bill(&mut s, &cashier, asha.clone(), &[(kurti_m, 1), (kurti_l, 1), (saree, 1)], None);
    let id = id_of(&s, "9876543210");
    // A return of the L kurti: it does not count as a size she wears.
    let (inv, _) = bill(&mut s, &cashier, asha, &[(kurti_l, 1)], None);
    let line = s.return_info(inv).unwrap().lines[0].line_id;
    s.post_return(
        &owner,
        &retail_store::returns::ReturnRequest {
            invoice_id: inv,
            lines: vec![(line, Qty::units(1))],
            reason: "Size does not fit".into(),
            destination: retail_store::returns::Destination::Available,
            settlement: retail_store::returns::Settlement::Refund(PaymentMode::Cash),
            client_key: new_client_key(),
            late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
        },
    )
    .unwrap();

    let details = |b: &str| CustomerDetails { email: "asha@example.com".into(), phone2: "98450 12345".into(), area: "Kuvempunagar".into(), birthday: b.into(), anniversary: "5 Dec".into(), language: "kn".into(), no_messages: false };
    assert!(matches!(s.save_customer_details(&cashier, id, &details("31 Feb")), Err(StoreError::Invalid(m)) if m.contains("birthday")));
    assert!(s.save_customer_details(&cashier, id, &CustomerDetails { phone2: "123".into(), ..details("") }).is_err());
    s.save_customer_details(&cashier, id, &details("12-03-1985")).unwrap();
    let p = s.customer_profile(id).unwrap();
    assert_eq!((p.phone2.as_str(), p.area.as_str(), p.birthday.as_str(), p.anniversary.as_str(), p.language.as_str()), ("9845012345", "Kuvempunagar", "1985-03-12", "12-05", "kn"));
    assert_eq!(p.offers, "", "not asked yet");
    // She is found by her second number too.
    assert_eq!(s.customers("98450").unwrap().len(), 1);

    // The third bill came back in full: it is not a sale, so it is not counted (the user,
    // 2026-11-27).
    assert_eq!(p.bills, 2);
    assert_eq!(p.visits, 1);
    assert_eq!(p.first_visit.as_deref(), Some(fmt_date(today()).as_str()));
    // ₹2,000 + ₹1,500, ₹1,000 + ₹1,000 + ₹8,000, and ₹1,000 returned.
    assert_eq!((p.spent_all, p.spent_year), (rs(13_500), rs(13_500)));
    assert_eq!(p.average_bill, rs(6_750));
    assert_eq!(p.usual_sizes, vec![("Cotton Kurti".to_string(), "M".to_string()), ("Classic Trouser".to_string(), "32".to_string())]);
    assert_eq!(p.items[0], ("Mysore Silk Saree".to_string(), rs(8_000)));
    assert_eq!(p.items.len(), 3);
    assert_eq!(p.brands, vec![("Biba".to_string(), rs(4_000)), ("Peter England".to_string(), rs(1_500))]);

    s.set_offers(&cashier, id, true).unwrap();
    let p = s.customer_profile(id).unwrap();
    assert_eq!((p.offers.as_str(), p.offers_on.as_deref(), p.offers_by.as_str()), ("yes", Some(fmt_date(today()).as_str()), "Ravi"));
    let card = s.counter_card(id).unwrap();
    assert!(!card.ask_offers);
    assert!(card.lines.iter().any(|l| l.text == "Usual sizes: Cotton Kurti M · Classic Trouser 32"));
    let history = s.customer_history(id).unwrap();
    assert_eq!(history.iter().filter(|h| h.what.starts_with("Bill ")).count(), 3);
    assert!(history.iter().any(|h| h.what.starts_with("Return ")));
    healthy(&s);
}

#[test]
fn a_dues_reminder_is_due_again_until_the_limit() {
    let Shop { mut s, owner, cashier, kurti_m, .. } = shop();
    let (inv, total) = bill(&mut s, &cashier, customer("Meena Shetty", "9123456780"), &[(kurti_m, 1)], Some(rs(0)));
    let id = id_of(&s, "9123456780");
    let due = |s: &Store| s.customer_owing(id).unwrap().unwrap().remind;
    assert!(!due(&s), "too new to remind");
    age_bill(&s, inv, 14);
    assert!(!due(&s));
    age_bill(&s, inv, 1);
    assert!(due(&s), "15 days after the bill");
    assert!(s.reminders_today(&owner).unwrap().is_empty(), "dues have their own page");

    // Sent: not today, again after 15 days, at most three times.
    s.record_reminder(&cashier, id, "dues", 0, "sent", "", total).unwrap();
    assert!(!due(&s));
    age_reminders(&s, 14);
    assert!(!due(&s), "14 days later is too soon");
    age_reminders(&s, 1);
    assert!(due(&s));
    // A message and a call on one day are one reminder.
    s.record_reminder(&cashier, id, "dues", 0, "sent", "", total).unwrap();
    s.record_reminder(&cashier, id, "dues", 0, "called", "Will pay Saturday", total).unwrap();
    age_reminders(&s, 15);
    assert!(due(&s), "reminded twice");
    s.record_reminder(&cashier, id, "dues", 0, "sent", "", total).unwrap();
    age_reminders(&s, 30);
    assert!(!due(&s), "three reminders is the most");
    assert!(s.customer_owing(id).unwrap().unwrap().late, "still on the list, and late");
    // A part payment moves the oldest unpaid bill on: the count starts again for newer bills.
    let (newer, _) = bill(&mut s, &cashier, customer("Meena Shetty", "9123456780"), &[(kurti_m, 1)], Some(rs(0)));
    age_bill(&s, newer, 20);
    s.receive_due(&owner, id, PaymentMode::Cash, total, "").unwrap();
    assert!(due(&s));

    // A skip from before dues had their own page still holds until its day.
    s.skip_reminder(&cashier, id, "dues", 0, today() + time::Duration::days(3), "Away this week").unwrap();
    assert!(!due(&s));
    age_reminders(&s, 3);
    assert!(due(&s));

    // Do not message: due a call, and Sent is refused.
    s.save_customer_details(&owner, id, &CustomerDetails { no_messages: true, ..Default::default() }).unwrap();
    assert!(due(&s));
    assert!(matches!(s.record_reminder(&cashier, id, "dues", 0, "sent", "", total), Err(StoreError::Invalid(m)) if m.contains("no messages")));
    s.record_reminder(&cashier, id, "dues", 0, "called", "", total).unwrap();
    assert!(!due(&s));
    let h = s.customer_history(id).unwrap();
    assert!(h.iter().any(|e| e.what == "Called: dues reminder" && e.detail.contains("Will pay Saturday") && e.detail.contains("by Ravi")));
    assert!(h.iter().any(|e| e.what == "Skipped: dues reminder" && e.detail.starts_with("until ")));
    healthy(&s);
}

/// Someone who owes and whose stitching is ready is on both lists, and gets one message a day.
#[test]
fn dues_do_not_hide_stitching() {
    let Shop { mut s, owner, cashier, kurti_m, .. } = shop();
    let (inv, _) = bill(&mut s, &cashier, customer("Lakshmi Rao", "9845012345"), &[(kurti_m, 1)], Some(rs(0)));
    age_bill(&s, inv, 20);
    let id = id_of(&s, "9845012345");
    let job = JobInput { job_type: "Blouse".into(), fabric_source: "customer".into(), charge: rs(650), ..Default::default() };
    let (order, _) = s.create_tailoring_order(&cashier, &TailoringOrderInput { customer: CartCustomer { id: Some(id), ..Default::default() }, due_on: Some(today() + time::Duration::days(5)), jobs: vec![job], ..Default::default() }).unwrap();
    s.set_tailoring_status(&owner, order, "ready", "").unwrap();
    let list = s.reminders_today(&owner).unwrap();
    assert_eq!(list.iter().map(|r| (r.kind.as_str(), r.also.len())).collect::<Vec<_>>(), [("ready", 0)]);
    let owing = s.customer_owing(id).unwrap().unwrap();
    assert!(owing.remind && owing.amount == rs(1_000), "stitching money is not in it");
    s.record_reminder(&owner, id, "ready", order, "sent", "", rs(650)).unwrap();
    let after = s.customer_owing(id).unwrap().unwrap();
    assert!(!after.remind && after.reminded.is_none(), "messaged about the blouse today: dues wait for tomorrow");
    healthy(&s);
}

#[test]
fn stitching_birthdays_and_offers() {
    let Shop { mut s, owner, cashier, kurti_m, .. } = shop();
    let lakshmi = customer("Lakshmi Rao", "9845012345").unwrap();
    let job = |t: &str| JobInput { job_type: t.into(), fabric_source: "customer".into(), charge: rs(650), measurements: vec![("Bust".into(), "34".into())], ..Default::default() };
    let (o1, n1) = s
        .create_tailoring_order(&cashier, &TailoringOrderInput { customer: lakshmi.clone(), due_on: Some(today() + time::Duration::days(5)), jobs: vec![job("Blouse")], advance: vec![(PaymentMode::Cash, rs(300))], ..Default::default() })
        .unwrap();
    let id = id_of(&s, "9845012345");
    let (_, n2) = s
        .create_tailoring_order(&cashier, &TailoringOrderInput { customer: CartCustomer { id: Some(id), ..Default::default() }, due_on: Some(today() + time::Duration::days(1)), jobs: vec![job("Salwar")], ..Default::default() })
        .unwrap();
    // Due tomorrow.
    let r = s.reminders_today(&cashier).unwrap().remove(0);
    assert_eq!((r.kind.as_str(), r.fields.what.as_str()), ("tomorrow", "delivery"));
    assert!(r.reason.starts_with(&format!("{n2}: delivery tomorrow")), "{}", r.reason);
    // Ready: under Stitching ready that day, ahead of the other.
    s.set_tailoring_status(&owner, o1, "ready", "").unwrap();
    let r = s.reminders_today(&cashier).unwrap().remove(0);
    assert_eq!((r.kind.as_str(), r.ref_id, r.amount), ("ready", o1, rs(350)));
    assert!(r.message.contains(&n1) && r.message.contains("Balance to pay: ₹350.00"), "{}", r.message);
    assert_eq!(r.also.len(), 1, "one reminder a day; the other is named");
    let card = s.counter_card(id).unwrap();
    assert!(card.lines.iter().any(|l| l.text.starts_with("Blouse ready to collect since")));
    assert!(card.ask_offers);
    s.record_reminder(&cashier, id, "ready", o1, "sent", "", rs(350)).unwrap();
    assert!(s.reminders_today(&cashier).unwrap().is_empty());
    // Not collected a week later.
    s.conn().execute("UPDATE tailoring_events SET at = datetime(at, '-7 day') WHERE status = 'ready'", []).unwrap();
    age_reminders(&s, 7);
    let r = s.reminders_today(&cashier).unwrap();
    assert!(r.iter().any(|x| x.kind == "uncollected" && x.ref_id == o1), "{r:?}");

    // Birthdays and offers need consent, and are the owner's.
    let (_, _) = bill(&mut s, &cashier, customer("Kavya", "9900011122"), &[(kurti_m, 1)], None);
    let kavya = id_of(&s, "9900011122");
    let t = today();
    let bday = format!("{:02}-{:02}", t.day(), t.month() as u8);
    s.save_customer_details(&owner, kavya, &CustomerDetails { birthday: bday, ..Default::default() }).unwrap();
    let has = |s: &Store, u: &User, kind: &str| s.reminders_today(u).unwrap().iter().any(|r| r.customer_id == kavya && r.kind == kind);
    assert!(!has(&s, &owner, "birthday"), "no consent, no wishes");
    s.set_offers(&cashier, kavya, true).unwrap();
    assert!(has(&s, &owner, "birthday"));
    assert!(!has(&s, &cashier, "birthday"), "a cashier sees stitching only");
    assert!(matches!(s.record_reminder(&cashier, kavya, "birthday", 0, "sent", "", Paise::ZERO), Err(StoreError::NeedsApproval(_))));
    let wish = s.reminders_today(&owner).unwrap().into_iter().find(|r| r.customer_id == kavya).unwrap();
    assert_eq!(wish.message, "Happy birthday, Kavya! Warm wishes from all of us at Demo Silks.");
    s.record_reminder(&owner, kavya, "birthday", 0, "sent", "", Paise::ZERO).unwrap();
    // Turning offers off is one step, and stops them.
    s.set_offers(&owner, kavya, false).unwrap();
    s.conn().execute("DELETE FROM reminders WHERE customer_id = ?1", [kavya]).unwrap();
    assert!(!has(&s, &owner, "birthday"));
    // Messages: the owner's own, per language; Kannada starts from English.
    s.set_reminder_message(&owner, "ready", "kn", "Namaskara {name}, {order} ready.").unwrap();
    assert_eq!(s.reminder_message("ready", "kn"), "Namaskara {name}, {order} ready.");
    assert_eq!(s.reminder_message("dues", "kn"), retail_store::reminders::default_message("dues"));
    assert!(s.set_reminder_message(&owner, "ready", "en", "Pay {pay_link}").is_err());
    assert!(matches!(s.set_reminder_message(&cashier, "dues", "en", "x"), Err(StoreError::NeedsApproval(_))));
    healthy(&s);
}

#[test]
fn merging_two_records_keeps_the_dues_total() {
    let Shop { mut s, owner, cashier, kurti_m, trouser, .. } = shop();
    let (_, t1) = bill(&mut s, &cashier, customer("Asha Rao", "9876543210"), &[(kurti_m, 1)], Some(rs(500)));
    // Something she paid for in full comes back for an exchange, and the credit still waits.
    let (paid, t2) = bill(&mut s, &cashier, customer("Asha R", "9000000001"), &[(kurti_m, 1)], None);
    let line = s.return_info(paid).unwrap().lines[0].line_id;
    s.post_return(
        &owner,
        &ReturnRequest {
            invoice_id: paid,
            lines: vec![(line, Qty::ONE)],
            reason: "Size does not fit".into(),
            destination: Destination::Available,
            settlement: Settlement::ExchangeCredit,
            client_key: new_client_key(),
            late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
        },
    )
    .unwrap();
    let (_, _) = bill(&mut s, &cashier, customer("Asha R", "9000000001"), &[(trouser, 1)], Some(rs(1_000)));
    let keep = id_of(&s, "9876543210");
    let other = id_of(&s, "9000000001");
    s.create_tailoring_order(
        &cashier,
        &TailoringOrderInput {
            customer: CartCustomer { id: Some(other), ..Default::default() },
            due_on: Some(today() + time::Duration::days(5)),
            jobs: vec![JobInput { job_type: "Blouse".into(), fabric_source: "customer".into(), charge: rs(650), measurements: vec![("Bust".into(), "34".into())], ..Default::default() }],
            ..Default::default()
        },
    )
    .unwrap();
    s.add_opening_balance(&owner, "customer", other, rs(200), "khata").unwrap();
    s.receive_due(&owner, other, PaymentMode::Cash, rs(100), "").unwrap();
    s.save_customer_details(&owner, other, &CustomerDetails { area: "Gokulam".into(), birthday: "3 Jan".into(), ..Default::default() }).unwrap();
    let before = s.account_balance(acct::RECEIVABLES).unwrap();
    let dues_before = s.customer(keep).unwrap().dues + s.customer(other).unwrap().dues;
    assert_eq!(dues_before, before);
    assert!(matches!(s.merge_customers(&cashier, keep, other), Err(StoreError::NeedsApproval(_))));
    s.merge_customers(&owner, keep, other).unwrap();
    assert!(s.customer(other).is_err(), "the other record is gone");
    let k = s.customer(keep).unwrap();
    assert_eq!(k.dues, dues_before);
    assert_eq!(s.account_balance(acct::RECEIVABLES).unwrap(), before);
    assert_eq!(s.open_credits(Some(keep)).unwrap().iter().map(|c| c.left()).collect::<Vec<_>>(), [t2], "the exchange credit comes along");
    assert_eq!(s.customer_tailoring_orders(keep).unwrap()[0].customer_phone, "9876543210", "the open order has the kept mobile");
    assert_eq!(k.dues, (t1 - rs(500)) + rs(500) + rs(200) - rs(100));
    let p = s.customer_profile(keep).unwrap();
    assert_eq!((p.phone2.as_str(), p.area.as_str(), p.birthday.as_str(), p.bills, p.stitching_orders), ("9000000001", "Gokulam", "01-03", 2, 1));
    assert_eq!(s.customer_measurements(keep).unwrap().len(), 1);
    assert_eq!(s.customer_by_phone("9000000001").unwrap(), None, "the second number finds no other record");
    let merged: bool = s.conn().query_row("SELECT EXISTS(SELECT 1 FROM audit_events WHERE action = 'customer.merge')", [], |r| r.get(0)).unwrap();
    assert!(merged);
    assert!(s.merge_customers(&owner, keep, keep).is_err());
    healthy(&s);
}

#[test]
fn removing_a_customer_who_only_has_a_credit() {
    let Shop { mut s, owner, .. } = shop();
    let id = s.save_customer(&owner, None, &retail_store::parties::CustomerInput { name: "Suma".into(), phone: "9000000003".into(), ..Default::default() }).unwrap();
    s.conn()
        .execute("INSERT INTO store_credits(source, source_id, number, date, amount, customer_id, status, created_at) VALUES ('no_bill', 1, 'NB/1', '2026-12-01', 50000, ?1, 'open', '2026-12-01T10:00:00')", [id])
        .unwrap();
    assert!(s.remove_customer(&owner, id).unwrap(), "their details are cleared; the credit note stays");
    assert!(s.customer_profile(id).unwrap().removed);
}

#[test]
fn removing_a_customer_keeps_their_bills() {
    let Shop { mut s, owner, cashier, kurti_m, .. } = shop();
    let (inv, _) = bill(&mut s, &cashier, customer("Asha Rao", "9876543210"), &[(kurti_m, 1)], Some(rs(500)));
    let asha = id_of(&s, "9876543210");
    s.save_customer(&cashier, None, &retail_store::parties::CustomerInput { name: "Walk-in Ravi".into(), phone: "9000000002".into(), ..Default::default() }).unwrap();
    let ravi = id_of(&s, "9000000002");
    let gst_before = s.gst_summary(today(), today()).unwrap();
    assert!(matches!(s.remove_customer(&cashier, ravi), Err(StoreError::NeedsApproval(_))));
    assert!(!s.remove_customer(&owner, ravi).unwrap(), "no bills: deleted");
    assert!(s.customer(ravi).is_err());
    assert!(matches!(s.remove_customer(&owner, asha), Err(StoreError::Invalid(m)) if m.contains("owes")));
    s.receive_due(&owner, asha, PaymentMode::Cash, rs(500), "").unwrap();
    s.save_customer_details(&owner, asha, &CustomerDetails { area: "Gokulam".into(), birthday: "3 Jan".into(), ..Default::default() }).unwrap();
    assert!(s.remove_customer(&owner, asha).unwrap(), "with bills: anonymized");
    let c = s.customer(asha).unwrap();
    let p = s.customer_profile(asha).unwrap();
    assert_eq!((c.name.as_str(), c.phone.as_str(), p.area.as_str(), p.birthday.as_str(), p.removed, p.no_messages), ("Customer removed", "", "", "", true, true));
    assert!(s.customers("").unwrap().iter().all(|x| x.id != asha), "removed customers leave the list");
    assert_eq!(s.invoice(inv).unwrap().number.is_empty(), false, "the bill is kept");
    assert_eq!(s.gst_summary(today(), today()).unwrap(), gst_before, "GST is unchanged");
    healthy(&s);
}

#[test]
fn customer_lists_and_offer_reminders() {
    use retail_store::customers::{ListKind, ListQuery};
    use retail_store::details::Detail;
    let Shop { mut s, owner, cashier, kurti_m, trouser, saree, .. } = shop();
    let q = |kind: ListKind| ListQuery { kind, detail: Detail::Section, value: String::new(), months: 12 };
    let names = |s: &Store, query: &ListQuery| s.customer_list(&owner, query).unwrap().into_iter().map(|c| c.name).collect::<Vec<_>>();
    let (a, _) = bill(&mut s, &cashier, customer("Asha", "9000000011"), &[(saree, 1)], Some(rs(4_000)));
    bill(&mut s, &cashier, customer("Bina", "9000000012"), &[(kurti_m, 2)], None);
    let (old, _) = bill(&mut s, &cashier, customer("Chitra", "9000000013"), &[(trouser, 1)], Some(rs(1_000)));
    age_bill(&s, a, 10);
    age_bill(&s, old, 400);
    assert!(matches!(s.customer_list(&cashier, &q(ListKind::Top)), Err(StoreError::NeedsApproval(_))), "lists are the owner's");
    assert_eq!(names(&s, &q(ListKind::NotVisited)), vec!["Chitra"]);
    assert_eq!(names(&s, &q(ListKind::Top)), vec!["Asha", "Bina"], "Chitra's bill is in an earlier year");
    // New this month: Bina, and Asha unless 10 days ago was last month (the 1st to the 10th).
    assert_eq!(names(&s, &q(ListKind::New)).len(), if today().day() > 10 { 2 } else { 1 });
    // Bought from a section, whatever the capitals.
    let sarees = ListQuery { kind: ListKind::BoughtFrom, detail: Detail::Section, value: " SAREES".into(), months: 12 };
    let list = s.customer_list(&owner, &sarees).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].name.as_str(), list[0].amount), ("Asha", rs(8_000)));
    assert!(list[0].detail.contains("on SAREES in the last 12 months"));
    let biba = ListQuery { kind: ListKind::BoughtFrom, detail: Detail::Brand, value: "biba".into(), months: 3 };
    assert_eq!(names(&s, &biba), vec!["Bina"]);
    // Birthdays this week.
    let asha = id_of(&s, "9000000011");
    let soon = today() + time::Duration::days(2);
    s.save_customer_details(&owner, asha, &CustomerDetails { birthday: format!("{:02}-{:02}", soon.day(), soon.month() as u8), ..Default::default() }).unwrap();
    let b = s.customer_list(&owner, &q(ListKind::Birthdays)).unwrap();
    assert_eq!((b.len(), b[0].detail.starts_with("Birthday on ")), (1, true));
    // Stitching to collect.
    let bina = id_of(&s, "9000000012");
    let (o, _) = s
        .create_tailoring_order(&cashier, &TailoringOrderInput { customer: CartCustomer { id: Some(bina), ..Default::default() }, due_on: Some(today()), jobs: vec![JobInput { job_type: "Blouse".into(), fabric_source: "customer".into(), charge: rs(650), ..Default::default() }], ..Default::default() })
        .unwrap();
    s.set_tailoring_status(&owner, o, "ready", "").unwrap();
    let ready = s.customer_list(&owner, &q(ListKind::ToCollect)).unwrap();
    assert_eq!((ready.len(), ready[0].amount), (1, rs(650)));

    // An offer goes only to those who agreed, as owner reminders.
    s.set_offers(&owner, asha, true).unwrap();
    s.set_offers(&owner, bina, false).unwrap();
    let everyone = s.customer_list(&owner, &q(ListKind::Top)).unwrap();
    assert!(s.make_offer_list(&owner, "Diwali", "Hi {name}, pay {pay_link}", &everyone).is_err());
    assert!(matches!(s.make_offer_list(&cashier, "Diwali", "Hi", &everyone), Err(StoreError::NeedsApproval(_))));
    let (list_id, added, left) = s.make_offer_list(&owner, "Diwali sarees", "Namaste {name}, new Diwali sarees are in at {shop}.", &everyone).unwrap();
    assert_eq!((added, left), (1, 1));
    let offers: Vec<_> = s.reminders_today(&owner).unwrap().into_iter().filter(|r| r.kind == "offer").collect();
    assert_eq!(offers.len(), 1);
    assert_eq!((offers[0].customer_id, offers[0].ref_id, offers[0].message.as_str()), (asha, list_id, "Namaste Asha, new Diwali sarees are in at Demo Silks."));
    assert!(s.reminders_today(&cashier).unwrap().iter().all(|r| r.kind != "offer"));
    s.record_reminder(&owner, asha, "offer", list_id, "sent", "", Paise::ZERO).unwrap();
    s.conn().execute("UPDATE reminders SET date = date(date, '-1 day')", []).unwrap();
    assert!(s.reminders_today(&owner).unwrap().iter().all(|r| r.kind != "offer"), "an offer goes once");
    healthy(&s);
}

#[test]
fn customer_reports_add_up() {
    let Shop { mut s, owner, cashier, kurti_m, trouser, saree, .. } = shop();
    let t = today();
    // Asha came last month and again this month; Bina is new this month; one walk-in bill.
    let (first, a1) = bill(&mut s, &cashier, customer("Asha", "9000000021"), &[(kurti_m, 1)], None);
    s.conn().execute("UPDATE sales_invoices SET date = ?1 WHERE id = ?2", (fmt_date(t - time::Duration::days(t.day() as i64 + 3)), first)).unwrap();
    let (_, a2) = bill(&mut s, &cashier, customer("Asha", "9000000021"), &[(saree, 1)], None);
    let (_, b1) = bill(&mut s, &cashier, customer("Bina", "9000000022"), &[(trouser, 1)], Some(rs(0)));
    let (_, w) = bill(&mut s, &cashier, None, &[(kurti_m, 2)], None);
    let month_start = time::Date::from_calendar_date(t.year(), t.month(), 1).unwrap();
    let months = s.customers_by_month(month_start, t).unwrap();
    assert_eq!(months.len(), 1);
    let m = &months[0];
    assert_eq!((m.new, m.returning), (1, 1));
    assert_eq!((m.new_sales, m.returning_sales, m.walkin_sales), (b1, a2, w));
    assert_eq!(m.returning_share_bps(), Some(retail_domain::money::div_round(a2.0 as i128 * 10_000, (a2 + b1 + w).0 as i128)));
    let both = s.customers_by_month(month_start - time::Duration::days(40), t).unwrap();
    assert_eq!(both.len(), 2);
    assert_eq!((both[0].new, both[0].returning), (1, 0), "Asha was new last month");

    let top = s.top_customers(month_start, t, 10).unwrap();
    assert_eq!(top.iter().map(|x| (x.name.as_str(), x.spent, x.bills, x.visits)).collect::<Vec<_>>(), vec![("Asha", a2, 1, 1), ("Bina", b1, 1, 1)]);
    assert_eq!(s.top_customers(month_start, t, 1).unwrap().len(), 1);
    // What each named customer spent over any days, as Top customers counts it; walk-ins
    // have no name.
    let spent = s.spent_by_customer(month_start - time::Duration::days(40), t).unwrap();
    assert_eq!(spent, vec![(id_of(&s, "9000000021"), a1 + a2), (id_of(&s, "9000000022"), b1)]);
    assert_eq!(s.spent_by_customer(month_start, t).unwrap()[0].1, a2);

    // A dues reminder, then Bina pays within the week: counted once.
    let bina = id_of(&s, "9000000022");
    s.record_reminder(&cashier, bina, "dues", 0, "sent", "", b1).unwrap();
    s.receive_due(&owner, bina, PaymentMode::Cash, rs(500), "").unwrap();
    s.record_reminder(&owner, bina, "dues", 0, "called", "", b1 - rs(500)).unwrap();
    let asha = id_of(&s, "9000000021");
    s.skip_reminder(&cashier, asha, "dues", 0, t + time::Duration::days(3), "").unwrap();
    let stats = s.reminders_sent(t, t).unwrap();
    assert_eq!(stats.len(), 1);
    let d = &stats[0];
    assert_eq!((d.kind.as_str(), d.sent, d.called, d.skipped, d.customers, d.collected), ("dues", 1, 1, 1, 2, rs(500)));
    healthy(&s);
}

/// One kurti on a bill, paying `paid` in cash, with the owner's approval when given.
fn kurti_bill(s: &mut Store, user: &User, who: Option<CartCustomer>, vid: i64, paid: Paise, approve: Option<&User>) -> Result<(i64, Paise), StoreError> {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(1).0, discount: CartDiscount::None, rate_override_bps: None }],
        customer: who,
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let co = Checkout {
        payments: if paid.0 > 0 { vec![(PaymentMode::Cash, paid)] } else { vec![] },
        client_key: new_client_key(),
        stock_override: approve.map(|o| retail_store::sales::OwnerOverride { owner: o.clone(), reason: "Regular customer, pays monthly".into() }),
        tailoring_order_id: None,
        advance_applied: Paise::ZERO,
        upi_id: None,
        upi_waiting: Paise::ZERO,
    };
    s.finalize_sale(user, &cart, &co).map(|sale| (sale.invoice_id, total))
}

#[test]
fn credit_limits_ask_the_owner_before_a_customer_owes_more() {
    let Shop { mut s, owner, cashier, kurti_m, .. } = shop();
    let asha = || customer("Asha", "9000000031");
    // No limit yet: money can be left due as before.
    let (_, one) = kurti_bill(&mut s, &cashier, asha(), kurti_m, Paise::ZERO, None).unwrap();
    let id = id_of(&s, "9000000031");
    assert_eq!(s.customer_credit_limit(id).unwrap().applies(), None);

    // Only the owner sets limits, never below zero.
    assert!(s.set_usual_credit_limit(&cashier, Some(rs(1_500))).is_err());
    assert!(s.set_credit_limit(&cashier, id, Some(rs(5_000))).is_err());
    assert!(s.set_usual_credit_limit(&owner, Some(Paise(-1))).is_err());
    s.set_usual_credit_limit(&owner, Some(one + rs(500))).unwrap();
    let limit = s.customer_credit_limit(id).unwrap();
    assert_eq!((limit.own, limit.applies()), (None, Some(one + rs(500))));
    assert!(limit.applies().is_some_and(|l| one <= l));

    // A second kurti left due takes Asha past the usual limit: the owner is asked.
    match kurti_bill(&mut s, &cashier, asha(), kurti_m, Paise::ZERO, None) {
        Err(StoreError::NeedsApproval(m)) => assert_eq!(m, format!("Asha would owe {}, over the {} they may owe", (one + one).format_inr(), (one + rs(500)).format_inr())),
        other => panic!("expected the owner to be asked, got {other:?}"),
    }
    // Paying enough to stay within it needs no one.
    kurti_bill(&mut s, &cashier, asha(), kurti_m, one - rs(500), None).unwrap();
    assert_eq!(s.customer(id).unwrap().dues, one + rs(500));
    // A bill paid in full is never limited, even at the limit.
    kurti_bill(&mut s, &cashier, asha(), kurti_m, one, None).unwrap();
    // A new customer has the usual limit too, found by mobile number or not at all.
    assert!(matches!(kurti_bill(&mut s, &cashier, customer("Bina", "9000000032"), kurti_m, Paise::ZERO, None), Ok(_)), "one kurti is within the usual limit");
    s.set_usual_credit_limit(&owner, Some(rs(100))).unwrap();
    match kurti_bill(&mut s, &cashier, customer("Chitra", "9000000033"), kurti_m, Paise::ZERO, None) {
        Err(StoreError::NeedsApproval(m)) => assert!(m.starts_with("Chitra would owe "), "{m}"),
        other => panic!("expected the owner to be asked, got {other:?}"),
    }
    assert!(s.customer_by_phone("9000000033").unwrap().is_none(), "nothing is saved while the owner is asked");

    // The counter card says how close a customer is to the limit.
    let card = |s: &Store, id: i64| s.counter_card(id).unwrap().lines.into_iter().map(|l| l.text).find(|t| t.contains("owe")).unwrap_or_default();
    assert!(card(&s, id).ends_with(&format!(", over the {} they may owe", rs(100).format_inr())), "{}", card(&s, id));
    // Asha's own limit replaces the usual one.
    s.set_credit_limit(&owner, id, Some(rs(5_000))).unwrap();
    assert!(card(&s, id).ends_with(&format!(", may owe up to {}", rs(5_000).format_inr())), "{}", card(&s, id));
    kurti_bill(&mut s, &cashier, asha(), kurti_m, Paise::ZERO, None).unwrap();
    // A limit of nothing: any money left due needs the owner.
    s.set_credit_limit(&owner, id, Some(Paise::ZERO)).unwrap();
    match kurti_bill(&mut s, &cashier, asha(), kurti_m, Paise::ZERO, None) {
        Err(StoreError::NeedsApproval(m)) => assert!(m.starts_with("Asha may not owe anything without the owner, and would owe "), "{m}"),
        other => panic!("expected the owner to be asked, got {other:?}"),
    }
    // The owner approves with a reason: the bill is made and the reason kept.
    let owes = s.customer(id).unwrap().dues;
    let (bill, total) = kurti_bill(&mut s, &cashier, asha(), kurti_m, Paise::ZERO, Some(&owner)).unwrap();
    assert_eq!(s.customer(id).unwrap().dues, owes + total);
    let reason: String = s.conn().query_row("SELECT override_reason FROM sales_invoices WHERE id = ?1", [bill], |r| r.get(0)).unwrap();
    assert_eq!(reason, "Regular customer, pays monthly");
    let logged: i64 = s.conn().query_row("SELECT COUNT(*) FROM audit_events WHERE action = 'sale.credit_limit_override' AND entity_id = ?1", [bill], |r| r.get(0)).unwrap();
    assert_eq!(logged, 1);
    // Someone who owes nothing but has a limit of their own.
    let bina = id_of(&s, "9000000032");
    s.receive_due(&owner, bina, PaymentMode::Cash, s.customer(bina).unwrap().dues, "").unwrap();
    assert_eq!(card(&s, bina), "", "the usual limit is not said on every card");
    s.set_credit_limit(&owner, bina, Some(Paise::ZERO)).unwrap();
    assert_eq!(card(&s, bina), "May not owe anything without the owner");
    // Back to the usual limit, and no usual limit at all.
    s.set_credit_limit(&owner, id, None).unwrap();
    assert_eq!(s.customer_credit_limit(id).unwrap().applies(), Some(rs(100)));
    s.set_usual_credit_limit(&owner, None).unwrap();
    assert_eq!(s.usual_credit_limit().unwrap(), None);
    kurti_bill(&mut s, &cashier, asha(), kurti_m, Paise::ZERO, None).unwrap();
    healthy(&s);
}

/// Customers lists every customer, not the first 300 by name (2026-11-28).
#[test]
fn every_customer_is_listed() {
    let Shop { mut s, cashier, .. } = shop();
    let before = s.customers("").unwrap().len();
    for i in 0..310 {
        s.save_customer(&cashier, None, &retail_store::parties::CustomerInput { name: format!("Customer {i:03}"), phone: format!("90000{i:05}"), ..Default::default() }).unwrap();
    }
    let all = s.customers("").unwrap();
    assert_eq!(all.len(), before + 310);
    assert!(all.iter().any(|c| c.name.ends_with("309")), "the last by name is there too");
}
