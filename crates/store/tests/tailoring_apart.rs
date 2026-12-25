//! The tailoring business kept apart from the shop (Tailoring module §9): its own book, its
//! own bills (own series, own name, no GST), its own cash, its own dues; nothing of it in the
//! shop's sales, takings, profit, books, dues or GST. UPI paid into the shop's account is held
//! for tailoring, one matching line in each book.

use retail_domain::Paise;
use retail_domain::accounting::{PaymentMode, acct};
use retail_store::Store;
use retail_store::clock::today;
use retail_store::sales::{CartCustomer, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::tailoring::{JobField, JobInput, OrderCounts, OrderList, TailoringOrderInput};
use retail_store::tailoring_money::{CashMove, PaidFor, TailoringBusiness};

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap(), "each book balances");
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}

fn shop() -> (Store, User) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.save_tailoring_business(&owner, &TailoringBusiness { name: "Demo Tailors".into(), ..Default::default() }).unwrap();
    (s, owner)
}

fn order(s: &mut Store, owner: &User, charge: i64, advance: (PaymentMode, i64)) -> i64 {
    s.create_tailoring_order(
        owner,
        &TailoringOrderInput {
            customer: CartCustomer { name: "Lakshmi".into(), phone: "9845012345".into(), ..Default::default() },
            due_on: Some(today() + time::Duration::days(5)),
            jobs: vec![JobInput { job_type: "Blouse".into(), fabric_source: "customer".into(), charge: rs(charge), ..Default::default() }],
            advance: if advance.1 > 0 { vec![(advance.0, rs(advance.1))] } else { vec![] },
            ..Default::default()
        },
    )
    .unwrap()
    .0
}

#[test]
fn tailoring_keeps_its_own_book() {
    let (mut s, owner) = shop();
    assert_eq!(s.tailoring_business().unwrap().name, "Demo Tailors");
    let karigar = s.save_worker(&owner, None, "Salim", "", "tailor").unwrap();
    let oid = order(&mut s, &owner, 600, (PaymentMode::Cash, 200));
    let job = s.tailoring_order(oid).unwrap().jobs[0].id;
    s.assign_workers(&owner, job, None, Some((karigar, rs(250)))).unwrap();
    s.set_tailoring_status(&owner, oid, "ready", "").unwrap();
    assert_eq!(s.tailoring_cash().unwrap(), rs(200));

    // Handed over with ₹100 in cash, ₹200 by UPI to the shop's account, ₹100 left due.
    let sale = s
        .deliver_tailoring_order(&owner, oid, &[(PaymentMode::Cash, rs(100)), (PaymentMode::Upi, rs(200))], &new_client_key())
        .unwrap()
        .unwrap();
    assert!(sale.number.starts_with("TL/"), "own series: {}", sale.number);
    let inv = s.invoice(sale.invoice_id).unwrap();
    assert_eq!(inv.cgst + inv.sgst + inv.igst, Paise::ZERO, "no GST");
    assert_eq!(inv.total, rs(600));
    let doc = s.stitching_doc(sale.invoice_id).unwrap().unwrap();
    assert_eq!((doc.business.name.as_str(), doc.due_left), ("Demo Tailors", rs(100)));
    healthy(&s);

    // The shop sees none of it: sales, takings, bills, profit, dues, GST.
    let day = s.today_summary().unwrap();
    assert_eq!((day.bills, day.sales_total, day.cash, day.upi, day.customer_dues), (0, Paise::ZERO, Paise::ZERO, Paise::ZERO, Paise::ZERO));
    assert!(s.invoices("", None, None, 100).unwrap().is_empty());
    assert!(s.payments_by_mode(today(), today()).unwrap().is_empty());
    let pl = s.profit_and_loss(today(), today()).unwrap();
    assert!(pl.income.is_empty() && pl.expenses.is_empty(), "nothing of tailoring in the shop's profit: {pl:?}");
    assert!(s.gst_summary(today(), today()).unwrap().is_empty());
    assert!(s.hsn_summary(today(), today()).unwrap().is_empty());
    assert!(s.documents_issued(today(), today()).unwrap().is_empty());
    assert!(s.customers("", true).unwrap().is_empty(), "no shop dues");
    assert_eq!(s.account_balance(acct::CASH).unwrap(), Paise::ZERO, "the shop drawer never expects stitching cash");
    // The UPI landed in the shop's account: held there for tailoring, one line in each book.
    assert_eq!(s.account_balance(acct::HELD_FOR_TAILORING).unwrap(), rs(-200));
    assert_eq!(s.tailoring_balance(acct::HELD_BY_SHOP).unwrap(), rs(200));

    // Tailoring's own book has it all.
    assert_eq!((s.tailoring_balance(acct::TAILORING_INCOME).unwrap(), s.tailoring_balance(acct::STITCHING_COST).unwrap()), (rs(-600), rs(250)));
    let m = s.tailoring_money(today(), today()).unwrap();
    assert_eq!((m.received, m.cash, m.upi, m.bills, m.billed), (rs(500), rs(300), rs(200), 1, rs(600)));
    assert_eq!((m.cash_in_hand, m.in_shop_account, m.workers_owed, m.customers_owe), (rs(300), rs(200), rs(250), rs(100)));
    assert!(!s.tailoring_book(today(), today()).unwrap().is_empty());
    let bills = s.stitching_bills(today(), today()).unwrap();
    assert_eq!((bills[0].bill.number.as_str(), bills[0].order_id, bills[0].due_left), (sale.number.as_str(), oid, rs(100)));

    // Its dues are its own, collected on the order.
    let owed = s.tailoring_orders(OrderList::Owed, None, "").unwrap();
    assert_eq!((owed.len(), owed[0].left), (1, rs(100)));
    assert!(s.collect_stitching_due(&owner, oid, PaymentMode::Cash, rs(150), None).is_err(), "more than is owed");
    s.collect_stitching_due(&owner, oid, PaymentMode::Cash, rs(100), None).unwrap();
    assert!(s.tailoring_orders(OrderList::Owed, None, "").unwrap().is_empty());
    assert!(s.collect_stitching_due(&owner, oid, PaymentMode::Cash, rs(1), None).is_err(), "nothing is owed any more");
    assert_eq!(s.tailoring_cash().unwrap(), rs(400));
    assert_eq!(s.bill_still_to_pay(sale.invoice_id).unwrap().for_qr(), Paise::ZERO);

    // The karigar is paid from the tailoring money, never more cash than is there.
    assert!(s.pay_worker(&owner, karigar, PaymentMode::Cash, rs(250), "").is_ok());
    assert_eq!(s.tailoring_cash().unwrap(), rs(150));
    assert_eq!(s.tailoring_money(today(), today()).unwrap().paid_workers, rs(250));
    assert!(s.profit_and_loss(today(), today()).unwrap().expenses.is_empty());
    healthy(&s);
}

#[test]
fn tailoring_cash_moves_where_the_owner_says() {
    let (mut s, owner) = shop();
    let karigar = s.save_worker(&owner, None, "Salim", "", "tailor").unwrap();
    let oid = order(&mut s, &owner, 900, (PaymentMode::Cash, 500));
    let job = s.tailoring_order(oid).unwrap().jobs[0].id;
    s.assign_workers(&owner, job, None, Some((karigar, rs(400)))).unwrap();
    s.set_tailoring_status(&owner, oid, "ready", "").unwrap();

    // More than is there is refused.
    assert!(s.move_tailoring_cash(&owner, CashMove::ToOwner, rs(600), "").is_err());
    // Into the shop drawer: the shop holds it for tailoring.
    s.move_tailoring_cash(&owner, CashMove::ToShop, rs(200), "").unwrap();
    assert_eq!((s.tailoring_cash().unwrap(), s.account_balance(acct::CASH).unwrap()), (rs(300), rs(200)));
    assert_eq!(s.tailoring_balance(acct::HELD_BY_SHOP).unwrap(), rs(200));
    s.move_tailoring_cash(&owner, CashMove::ToOwner, rs(300), "").unwrap();
    assert_eq!(s.tailoring_cash().unwrap(), Paise::ZERO);

    // Nothing left to pay the karigar in cash: refused until cash comes back from the drawer.
    let e = s.pay_worker(&owner, karigar, PaymentMode::Cash, rs(100), "").unwrap_err().to_string();
    assert!(e.contains("Tailoring cash has"), "{e}");
    assert!(s.move_tailoring_cash(&owner, CashMove::FromShop, rs(300), "").is_err(), "the drawer has only 200");
    s.move_tailoring_cash(&owner, CashMove::FromShop, rs(100), "").unwrap();
    s.pay_worker(&owner, karigar, PaymentMode::Cash, rs(100), "").unwrap();
    assert_eq!((s.tailoring_cash().unwrap(), s.account_balance(acct::CASH).unwrap()), (Paise::ZERO, rs(100)));
    // Paid by UPI from the shop's account against what it holds for tailoring.
    s.pay_worker(&owner, karigar, PaymentMode::Upi, rs(100), "").unwrap();
    assert_eq!(s.tailoring_balance(acct::HELD_BY_SHOP).unwrap(), Paise::ZERO);
    assert_eq!(s.account_balance(acct::HELD_FOR_TAILORING).unwrap(), Paise::ZERO);

    // An order cancelled hands the advance back from the tailoring cash.
    let other = order(&mut s, &owner, 500, (PaymentMode::Cash, 150));
    s.cancel_tailoring_order(&owner, other, "Changed mind", PaymentMode::Cash).unwrap();
    assert_eq!(s.tailoring_cash().unwrap(), Paise::ZERO);
    assert!(s.today_summary().unwrap().cash.is_zero(), "nothing of tailoring in the shop's takings");
    assert!(s.profit_and_loss(today(), today()).unwrap().expenses.is_empty(), "the tailors' pay is not the shop's cost");
    healthy(&s);
}

/// An advance taken by UPI and handed back in cash when the order is cancelled, with no
/// tailoring cash in the box: the cash comes from the shop drawer against the UPI money the
/// shop holds for tailoring, so nothing goes below zero (the user, 1.0.8 on the shop PC).
#[test]
fn a_upi_advance_handed_back_in_cash_comes_from_the_drawer() {
    let (mut s, owner) = shop();
    let oid = order(&mut s, &owner, 600, (PaymentMode::Upi, 300));
    assert_eq!((s.tailoring_cash().unwrap(), s.tailoring_balance(acct::HELD_BY_SHOP).unwrap()), (Paise::ZERO, rs(300)));
    s.cancel_tailoring_order(&owner, oid, "Test order", PaymentMode::Cash).unwrap();
    assert_eq!(s.tailoring_cash().unwrap(), Paise::ZERO, "not below zero");
    assert_eq!(s.tailoring_balance(acct::HELD_BY_SHOP).unwrap(), Paise::ZERO);
    assert_eq!(s.tailoring_balance(acct::CUSTOMER_ADVANCES).unwrap(), Paise::ZERO);
    // The shop: UPI in its bank, the cash out of its drawer, nothing held any more.
    assert_eq!(s.account_balance(acct::HELD_FOR_TAILORING).unwrap(), Paise::ZERO);
    assert_eq!(s.account_balance(acct::CASH).unwrap(), rs(-300));
    let m = s.tailoring_money(today(), today()).unwrap();
    assert_eq!((m.received, m.cash_in_hand, m.in_shop_account, m.advances_held), (Paise::ZERO, Paise::ZERO, Paise::ZERO, Paise::ZERO));
    assert!(s.profit_and_loss(today(), today()).unwrap().income.is_empty());
    healthy(&s);

    // Handed back the way it came: nothing moves in the drawer.
    let other = order(&mut s, &owner, 600, (PaymentMode::Upi, 200));
    s.cancel_tailoring_order(&owner, other, "Test order", PaymentMode::Upi).unwrap();
    assert_eq!((s.tailoring_cash().unwrap(), s.tailoring_balance(acct::HELD_BY_SHOP).unwrap()), (Paise::ZERO, Paise::ZERO));
    assert_eq!(s.account_balance(acct::CASH).unwrap(), rs(-300));
    healthy(&s);
}

/// Tailoring takes UPI on the UPI ID chosen for the payment, else on the tailoring business's
/// own, which is also the QR on its bills (the user: the UPI account could not be chosen).
#[test]
fn tailoring_upi_goes_to_the_chosen_account() {
    use retail_store::bank::{BankAccountInput, UpiIdInput};
    let (mut s, owner) = shop();
    let sbi = s.bank_accounts().unwrap()[0].id;
    let hdfc = s.add_bank_account(&owner, &BankAccountInput { name: "HDFC savings".into(), bank: "HDFC Bank".into(), last4: "7788".into(), ..Default::default() }).unwrap();
    let up = |s: &mut Store, bank: i64, id: &str| {
        s.add_upi_id(&owner, &UpiIdInput { bank_account_id: bank, upi_id: id.into(), payee_name: "Demo Silks".into(), business: true, direct: true, merchant_code: String::new(), cashier_allowed: true }).unwrap()
    };
    let shop_upi = up(&mut s, sbi, "demosilks@sbi");
    let tailoring_upi = up(&mut s, hdfc, "demosilks@hdfcbank");
    let upi_of = |s: &Store, doc: &str| -> Option<i64> {
        s.conn().query_row("SELECT upi_id FROM payments WHERE doc_type = ?1 ORDER BY id DESC LIMIT 1", [doc], |r| r.get(0)).unwrap()
    };

    // Chosen for the payment.
    let oid = s
        .create_tailoring_order(
            &owner,
            &TailoringOrderInput {
                customer: CartCustomer { name: "Lakshmi".into(), phone: "9845012345".into(), ..Default::default() },
                due_on: Some(today() + time::Duration::days(5)),
                jobs: vec![JobInput { job_type: "Blouse".into(), fabric_source: "customer".into(), charge: rs(600), ..Default::default() }],
                advance: vec![(PaymentMode::Upi, rs(200))],
                upi_id: Some(tailoring_upi),
                ..Default::default()
            },
        )
        .unwrap()
        .0;
    assert_eq!(upi_of(&s, "tailoring_advance"), Some(tailoring_upi));

    // The tailoring business's own, when none is chosen.
    let mut b = s.tailoring_business().unwrap();
    b.upi_id = Some(tailoring_upi);
    s.save_tailoring_business(&owner, &b).unwrap();
    assert_eq!(s.tailoring_upi().unwrap(), Some(tailoring_upi));
    s.add_tailoring_advance(&owner, oid, PaymentMode::Upi, rs(100)).unwrap();
    assert_eq!(upi_of(&s, "tailoring_advance"), Some(tailoring_upi));
    s.deliver_tailoring_order_to(&owner, oid, &[(PaymentMode::Upi, rs(100))], &new_client_key(), Some(shop_upi)).unwrap().unwrap();
    assert_eq!(upi_of(&s, "sale"), Some(shop_upi));
    s.collect_stitching_due(&owner, oid, PaymentMode::Upi, rs(200), None).unwrap();
    assert_eq!(upi_of(&s, "tailoring_due"), Some(tailoring_upi));
    assert_eq!(s.tailoring_balance(acct::HELD_BY_SHOP).unwrap(), rs(600));
    healthy(&s);
}

#[test]
fn one_job_can_be_several_pieces() {
    // Two pants on the same measurements are one job of 2 pieces (the owner, 2026-11-26).
    let (mut s, owner) = shop();
    let cutter = s.save_worker(&owner, None, "Ravi", "", "cutter").unwrap();
    let karigar = s.save_worker(&owner, None, "Salim", "", "tailor").unwrap();
    let (oid, _) = s
        .create_tailoring_order(
            &owner,
            &TailoringOrderInput {
                customer: CartCustomer { name: "Suresh".into(), phone: "9845066554".into(), ..Default::default() },
                due_on: Some(today() + time::Duration::days(5)),
                jobs: vec![JobInput {
                    job_type: "Pant / trouser".into(),
                    fabric_source: "customer".into(),
                    measurements: vec![("Waist".into(), "34".into())],
                    charge: rs(500),
                    pieces: 2,
                    ..Default::default()
                }],
                advance: vec![(PaymentMode::Cash, rs(1000))],
                ..Default::default()
            },
        )
        .unwrap();
    let o = s.tailoring_order(oid).unwrap();
    assert_eq!((o.jobs.len(), o.jobs[0].pieces, o.jobs[0].charge, o.summary.total), (1, 2, rs(500), rs(1000)));
    assert_eq!(o.summary.jobs, "2 × Pant / trouser");

    // Workers are agreed per piece and owed for both.
    s.assign_workers(&owner, o.jobs[0].id, Some((cutter, rs(80))), Some((karigar, rs(220)))).unwrap();
    s.set_tailoring_status(&owner, oid, "ready", "").unwrap();
    let owed = |s: &Store, id| s.workers().unwrap().into_iter().find(|w| w.id == id).unwrap().payable;
    assert_eq!((owed(&s, cutter), owed(&s, karigar)), (rs(160), rs(440)));

    // The stitching bill has one line of 2 pieces at ₹500.
    let sale = s.deliver_tailoring_order(&owner, oid, &[], &new_client_key()).unwrap().unwrap();
    let inv = s.invoice(sale.invoice_id).unwrap();
    assert_eq!(inv.lines.len(), 1);
    assert_eq!((inv.lines[0].qty, inv.lines[0].unit_price, inv.total), (retail_domain::Qty::units(2), rs(500), rs(1000)));
    healthy(&s);

    // More than 99, or fewer than none, is refused.
    let bad = TailoringOrderInput {
        customer: CartCustomer { name: "Suresh".into(), phone: "9845066554".into(), ..Default::default() },
        due_on: Some(today()),
        jobs: vec![JobInput { job_type: "Pant / trouser".into(), fabric_source: "customer".into(), charge: rs(500), pieces: 100, ..Default::default() }],
        ..Default::default()
    };
    assert!(s.create_tailoring_order(&owner, &bad).is_err());
}

/// All lists the open orders first, soonest due first, then the finished ones newest first
/// (2026-11-28: they came oldest first, so past 500 orders the newest finished ones were left
/// off the list).
#[test]
fn every_order_shows_the_newest_booked_first() {
    let (mut s, owner) = shop();
    let mut ids = Vec::new();
    for days in [3, 1, 4, 2] {
        let input = TailoringOrderInput {
            customer: CartCustomer { name: format!("Customer {days}"), phone: format!("984501234{days}"), ..Default::default() },
            due_on: Some(today() + time::Duration::days(days)),
            jobs: vec![JobInput { job_type: "Blouse".into(), fabric_source: "customer".into(), charge: rs(500), ..Default::default() }],
            ..Default::default()
        };
        ids.push((days, s.create_tailoring_order(&owner, &input).unwrap().0));
    }
    // The orders due in 3 and 4 days are cancelled: finished.
    for (days, id) in &ids {
        if *days >= 3 {
            s.cancel_tailoring_order(&owner, *id, "Changed their mind", PaymentMode::Cash).unwrap();
        }
    }
    let due_in = |list| -> Vec<i64> { s.tailoring_orders(list, None, "").unwrap().iter().map(|o| ids.iter().find(|(_, id)| *id == o.id).unwrap().0).collect() };
    assert_eq!(due_in(OrderList::All), vec![2, 4, 1, 3]);
    assert_eq!(due_in(OrderList::ToStitch), vec![1, 2]);
    healthy(&s);
}

/// The menu's badges count what today's summary counts: stitching due today, late, or ready
/// to hand over, and vendor bill drafts (asked on every page change, so on their own).
#[test]
fn the_menu_badges_count_as_the_day_does() {
    let (mut s, owner) = shop();
    let today_order = order(&mut s, &owner, 500, (PaymentMode::Cash, 0));
    let ready = order(&mut s, &owner, 500, (PaymentMode::Cash, 0));
    let late = order(&mut s, &owner, 500, (PaymentMode::Cash, 0));
    let _later = order(&mut s, &owner, 500, (PaymentMode::Cash, 0));
    let day = retail_store::clock::fmt_date(today());
    let before = retail_store::clock::fmt_date(today() - time::Duration::days(2));
    s.conn().execute("UPDATE tailoring_orders SET due_on = ?1 WHERE id = ?2", rusqlite::params![day, today_order]).unwrap();
    s.conn().execute("UPDATE tailoring_orders SET due_on = ?1 WHERE id IN (?2, ?3)", rusqlite::params![before, late, ready]).unwrap();
    s.set_tailoring_status(&owner, ready, "ready", "").unwrap();
    let sum = s.today_summary().unwrap();
    let (tailoring, drafts) = s.attention_counts().unwrap();
    assert_eq!(tailoring, sum.tailoring_due_today + sum.tailoring_overdue + sum.tailoring_ready);
    assert_eq!((tailoring, drafts), (3, sum.purchase_drafts), "due today, late, and ready; the later one waits");
}

/// What the customer still has to pay is right at every step, and every payment shows with its
/// day and way (the user, 2026-12-20: nobody could tell whether a customer had paid; an
/// order handed over and fully paid still showed its balance).
#[test]
fn an_order_always_says_what_was_paid_and_what_is_left() {
    let (mut s, owner) = shop();
    let oid = order(&mut s, &owner, 600, (PaymentMode::Cash, 200));
    let left = |s: &Store| s.tailoring_order(oid).unwrap().summary.left;
    assert_eq!(left(&s), rs(400));
    s.add_tailoring_advance(&owner, oid, PaymentMode::Upi, rs(100)).unwrap();
    assert_eq!(left(&s), rs(300));
    assert!(s.add_tailoring_advance(&owner, oid, PaymentMode::Cash, rs(301)).unwrap_err().to_string().contains("300"), "never more than is left");

    // Handed over with ₹100 still to pay, then paid.
    let sale = s.deliver_tailoring_order(&owner, oid, &[(PaymentMode::Cash, rs(200))], &new_client_key()).unwrap().unwrap();
    assert_eq!(left(&s), rs(100));
    s.collect_stitching_due(&owner, oid, PaymentMode::Upi, rs(60), None).unwrap();
    assert_eq!(left(&s), rs(40));
    s.collect_stitching_due(&owner, oid, PaymentMode::Cash, rs(40), None).unwrap();
    assert_eq!(left(&s), Paise::ZERO, "fully paid: nothing left, though its advance was only 300 of 600");

    let day = retail_store::clock::fmt_date(today());
    let paid = s.order_payments(oid).unwrap();
    let seen: Vec<_> = paid.iter().map(|p| (p.what, p.mode, p.amount)).collect();
    assert_eq!(
        seen,
        vec![
            (PaidFor::Advance, PaymentMode::Cash, rs(200)),
            (PaidFor::Advance, PaymentMode::Upi, rs(100)),
            (PaidFor::HandOver, PaymentMode::Cash, rs(200)),
            (PaidFor::Later, PaymentMode::Upi, rs(60)),
            (PaidFor::Later, PaymentMode::Cash, rs(40)),
        ]
    );
    assert!(paid.iter().all(|p| p.date == day));
    assert_eq!(paid.iter().map(|p| p.amount).sum::<Paise>(), rs(600));
    // The bill prints the same payments.
    assert_eq!(s.stitching_doc(sale.invoice_id).unwrap().unwrap().paid, paid);

    // Cancelled: the advance goes back, and nothing is left to pay.
    let other = order(&mut s, &owner, 500, (PaymentMode::Cash, 150));
    s.cancel_tailoring_order(&owner, other, "Changed mind", PaymentMode::Cash).unwrap();
    assert_eq!(s.tailoring_order(other).unwrap().summary.left, Paise::ZERO);
    let back: Vec<_> = s.order_payments(other).unwrap().iter().map(|p| (p.what, p.amount)).collect();
    assert_eq!(back, vec![(PaidFor::Advance, rs(150)), (PaidFor::Refund, rs(-150))]);

    // The day's payments from customers, newest first, come to what tailoring took.
    let all = s.stitching_payments(today(), today()).unwrap();
    assert_eq!((all.len(), all[0].what, all[0].order_id), (7, PaidFor::Refund, other));
    assert_eq!(all.iter().map(|p| p.amount).sum::<Paise>(), s.tailoring_money(today(), today()).unwrap().received);
    let before = today() - time::Duration::days(9);
    assert!(s.stitching_payments(before, before).unwrap().is_empty());
    // A shop sale is never in it.
    healthy(&s);
}

/// Each order is in one list, narrowed by that list's own day, and a search looks through
/// every order: the customer often comes without the slip.
#[test]
fn orders_are_listed_once_and_found_by_day_and_name() {
    let (mut s, owner) = shop();
    let book = |s: &mut Store, name: &str, phone: &str, days: i64| {
        s.create_tailoring_order(
            &owner,
            &TailoringOrderInput {
                customer: CartCustomer { name: name.into(), phone: phone.into(), ..Default::default() },
                due_on: Some(today() + time::Duration::days(days)),
                jobs: vec![JobInput { job_type: "Blouse".into(), fabric_source: "customer".into(), charge: rs(500), ..Default::default() }],
                ..Default::default()
            },
        )
        .unwrap()
        .0
    };
    let (late, soon) = (book(&mut s, "Asha", "9845011111", 0), book(&mut s, "Bhavna", "9845022222", 2));
    let (ready, owes, paid) = (book(&mut s, "Chitra", "9845033333", 1), book(&mut s, "Deepa", "9845044444", 1), book(&mut s, "Esha", "9845055555", 1));
    s.set_tailoring_status(&owner, ready, "ready", "").unwrap();
    s.deliver_tailoring_order(&owner, owes, &[(PaymentMode::Cash, rs(450))], &new_client_key()).unwrap();
    let bill = s.deliver_tailoring_order(&owner, paid, &[(PaymentMode::Cash, rs(500))], &new_client_key()).unwrap().unwrap();
    let before = |n: i64| today() - time::Duration::days(n);
    let sql = |d: time::Date| retail_store::clock::fmt_date(d);
    s.conn().execute("UPDATE tailoring_orders SET booked_on = ?1, due_on = ?2 WHERE id = ?3", rusqlite::params![sql(before(9)), sql(before(3)), late]).unwrap();
    s.conn().execute("UPDATE tailoring_orders SET delivered_on = ?1 WHERE id = ?2", rusqlite::params![sql(before(1)), owes]).unwrap();

    let ids = |s: &Store, list, days, search: &str| -> Vec<i64> { s.tailoring_orders(list, days, search).unwrap().iter().map(|o| o.id).collect() };
    assert_eq!(ids(&s, OrderList::ToStitch, None, ""), vec![late, soon], "the late one on top");
    assert_eq!(ids(&s, OrderList::Ready, None, ""), vec![ready]);
    assert_eq!(ids(&s, OrderList::Owed, None, ""), vec![owes], "fully paid ones are not owed");
    assert_eq!(ids(&s, OrderList::HandedOver, None, ""), vec![paid, owes], "newest first");
    assert_eq!(ids(&s, OrderList::All, None, ""), vec![paid, owes, ready, soon, late], "newest booked first");
    assert_eq!(s.tailoring_counts().unwrap(), OrderCounts { to_stitch: 2, ready: 1, owed: 1 });

    // By day: the day promised, the day handed over, and among all orders the day booked.
    let on = |d: time::Date| Some((d, d));
    assert_eq!(ids(&s, OrderList::ToStitch, on(before(3)), ""), vec![late]);
    assert_eq!(ids(&s, OrderList::ToStitch, Some((today(), today() + time::Duration::days(7))), ""), vec![soon]);
    assert_eq!(ids(&s, OrderList::HandedOver, on(before(1)), ""), vec![owes]);
    assert_eq!(ids(&s, OrderList::HandedOver, on(today()), ""), vec![paid]);
    assert_eq!(ids(&s, OrderList::All, on(before(9)), ""), vec![late]);

    // Without the slip: by part of the name, the mobile, the bill number, or its barcode.
    assert_eq!(ids(&s, OrderList::All, None, "dee"), vec![owes]);
    assert_eq!(ids(&s, OrderList::All, None, "55555"), vec![paid]);
    assert_eq!(ids(&s, OrderList::All, None, &bill.number), vec![paid]);
    let code = retail_domain::numbering::bill_scan_code(&bill.number).unwrap();
    assert_eq!(ids(&s, OrderList::All, None, &code), vec![paid]);
    assert!(ids(&s, OrderList::ToStitch, None, "dee").is_empty());

    // Own use and free work are handed over with nothing to pay.
    let own = s
        .create_tailoring_order(&owner, &TailoringOrderInput { own_use: true, due_on: Some(today()), jobs: vec![JobInput { job_type: "Blouse".into(), fabric_source: "customer".into(), ..Default::default() }], ..Default::default() })
        .unwrap()
        .0;
    s.deliver_tailoring_order(&owner, own, &[], &new_client_key()).unwrap();
    assert_eq!((s.tailoring_order(own).unwrap().summary.left, s.tailoring_counts().unwrap().owed), (Paise::ZERO, 1));
    healthy(&s);
}

/// What is stitched, and what is measured for it, is the owner's own list: added, renamed,
/// put in their order and taken off, with customers' saved measurements following along (the
/// user, 2026-12-20: the starter names are not how the shop measures).
#[test]
fn the_owner_keeps_their_own_jobs_and_measurements() {
    let (mut s, owner) = shop();
    let names = |s: &Store| -> Vec<String> { s.job_types().unwrap().into_iter().map(|j| j.name).collect() };
    let new = |names: &[&str]| -> Vec<JobField> { names.iter().map(|n| JobField { was: String::new(), name: n.to_string() }).collect() };
    let first = names(&s)[0].clone();

    // A new job in the owner's words and order; empty boxes are left out.
    let id = s.save_job_type(&owner, None, "sherwani", rs(1800), &new(&["full length", " chest ", "", "neck"])).unwrap();
    let job = |s: &Store, id: i64| s.job_types().unwrap().into_iter().find(|j| j.id == id).unwrap();
    assert_eq!((job(&s, id).name.as_str(), job(&s, id).default_charge), ("Sherwani", rs(1800)));
    assert_eq!(job(&s, id).fields, vec!["Full Length", "Chest", "Neck"]);
    assert_eq!(names(&s).last().unwrap(), "Sherwani");

    // Not twice, whatever the capitals, and no measurement twice in one job.
    assert!(s.save_job_type(&owner, None, "SHERWANI", rs(1), &[]).unwrap_err().to_string().contains("already"));
    assert!(s.save_job_type(&owner, Some(id), &first, rs(1), &[]).is_err());
    assert!(s.save_job_type(&owner, Some(id), "Sherwani", rs(1), &new(&["Chest", "chest"])).unwrap_err().to_string().contains("twice"));
    assert_eq!(job(&s, id).default_charge, rs(1800), "a refused change changes nothing");

    // A customer measured for it.
    let customer = |s: &Store| s.customer_by_phone("9845012345").unwrap().unwrap().id;
    s.create_tailoring_order(
        &owner,
        &TailoringOrderInput {
            customer: CartCustomer { name: "Lakshmi".into(), phone: "9845012345".into(), ..Default::default() },
            due_on: Some(today()),
            jobs: vec![JobInput {
                job_type: "Sherwani".into(),
                fabric_source: "customer".into(),
                measurements: vec![("Full Length".into(), "42".into()), ("Chest".into(), "38 1/2".into()), ("Neck".into(), "15".into())],
                charge: rs(1800),
                ..Default::default()
            }],
            ..Default::default()
        },
    )
    .unwrap();

    // Renamed, put in another order, with one name passed on to another measurement: what was
    // measured follows each to its new name.
    let field = |was: &str, name: &str| JobField { was: was.into(), name: name.into() };
    s.save_job_type(&owner, Some(id), "Wedding Sherwani", rs(2000), &[field("Neck", "Collar"), field("Full Length", "Length"), field("Chest", "Chest Round"), field("", "Sleeve")]).unwrap();
    assert_eq!(job(&s, id).fields, vec!["Collar", "Length", "Chest Round", "Sleeve"]);
    let cid = customer(&s);
    let m = s.last_measurements(cid, "Wedding Sherwani").unwrap().unwrap().1;
    let of = |m: &[(String, String)], n: &str| m.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone());
    assert_eq!((of(&m, "Collar").as_deref(), of(&m, "Length").as_deref(), of(&m, "Chest Round").as_deref()), (Some("15"), Some("42"), Some("38 1/2")));
    assert!(s.last_measurements(cid, "Sherwani").unwrap().is_none());
    // Two names swapped keep their own values.
    s.save_job_type(&owner, Some(id), "Wedding Sherwani", rs(2000), &[field("Collar", "Length"), field("Length", "Collar")]).unwrap();
    let m = s.last_measurements(cid, "Wedding Sherwani").unwrap().unwrap().1;
    assert_eq!((of(&m, "Length").as_deref(), of(&m, "Collar").as_deref()), (Some("15"), Some("42")));
    // Found whatever the capitals: an upgrade once wrote the jobs' names in another way.
    s.conn().execute("UPDATE customer_measurements SET job_type = 'wedding sherwani' WHERE customer_id = ?1", [cid]).unwrap();
    assert!(s.last_measurements(cid, "Wedding Sherwani").unwrap().is_some());
    s.save_job_type(&owner, Some(id), "Wedding Sherwani", rs(2000), &[field("length", "Height"), field("Collar", "Collar")]).unwrap();
    assert_eq!(of(&s.last_measurements(cid, "Wedding Sherwani").unwrap().unwrap().1, "Height").as_deref(), Some("15"));
    // The order keeps the words it was booked with.
    let o = s.tailoring_orders(OrderList::ToStitch, None, "lakshmi").unwrap();
    assert_eq!(s.tailoring_order(o[0].id).unwrap().jobs[0].measurements[0].0, "Full Length");

    // Moved up and down the list; the ends stay put.
    s.move_job_type(&owner, id, true).unwrap();
    assert_eq!(names(&s).iter().position(|n| n == "Wedding Sherwani"), Some(names(&s).len() - 2));
    for _ in 0..20 {
        s.move_job_type(&owner, id, true).unwrap();
    }
    assert_eq!(names(&s)[0], "Wedding Sherwani");
    s.move_job_type(&owner, id, false).unwrap();
    assert_eq!(names(&s)[..2], [first.clone(), "Wedding Sherwani".to_string()]);

    // Taken off the list, then added again by name.
    s.remove_job_type(&owner, id).unwrap();
    assert!(!names(&s).contains(&"Wedding Sherwani".to_string()));
    s.save_job_type(&owner, None, "Wedding Sherwani", rs(2100), &new(&["Length"])).unwrap();
    // The last one stays, so there is always something to book.
    let ids: Vec<i64> = s.job_types().unwrap().iter().map(|j| j.id).collect();
    let refused = ids.iter().filter(|i| s.remove_job_type(&owner, **i).is_err()).count();
    assert_eq!((refused, s.job_types().unwrap().len()), (1, 1));

    // Only the owner changes the list.
    let staff = User { id: owner.id + 1, name: "Cashier".into(), role: "cashier".into() };
    assert!(s.save_job_type(&staff, None, "Cap", rs(50), &[]).is_err());
    healthy(&s);
}
