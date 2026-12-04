//! Revenue with an exchange (the user, 2026-11-27): bill A paid in cash, bill B paid by UPI
//! QR, A's item brought back for credit, and the credit used on bill C. Only B and C are
//! sales: every figure that counts bills or money must say 2 bills and B + C, and the money
//! must match the drawer and the bank. Then (the user, 2026-11-27: "check exchange with a
//! partial return and dues too"): an exchange of one item of a bill, and exchanges on bills
//! not fully paid, where only what was paid becomes credit.

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::bank::UpiIdInput;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::cuts::ItemCut;
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, new_client_key};
use retail_store::setup::{CompanySetup, User};

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn product(s: &mut Store, owner: &User, item: &str, price: i64) -> i64 {
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                item: item.into(),
                kind: ProductKind::Garment,
                hsn: "620520".into(),
                unit: "PCS".into(),
                variants: vec![VariantInput { size: "M".into(), price: rs(price), mrp: rs(price), ..Default::default() }],
                ..Default::default()
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    s.post_opening_stock(owner, vid, Qty::units(5), rs(price / 2)).unwrap();
    vid
}

fn line(s: &Store, vid: i64, discount: CartDiscount) -> CartLine {
    let v = s.variant(vid).unwrap();
    CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount, rate_override_bps: None }
}

fn pay(payments: Vec<(PaymentMode, Paise)>, upi_waiting: Paise) -> Checkout {
    Checkout { upi_id: None, upi_waiting, payments, client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO }
}

struct Day {
    s: Store,
    owner: User,
    a: i64,
    b: i64,
    c: i64,
    shirt: i64,
    lakshmi: i64,
}

/// A: Lakshmi's shirt, ₹1,000 less 10%, ₹900 in cash. B: a walk-in's saree, ₹2,000 by UPI QR,
/// received. The shirt comes back for credit (₹900). C: Lakshmi's trouser, ₹1,200: the ₹900
/// credit and ₹300 in cash. A Composition shop, like the user's.
fn the_day() -> Day {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, composition: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.set_return_policy(&owner, 0, 30).unwrap();
    let bank = s.bank_accounts().unwrap()[0].id;
    s.add_upi_id(&owner, &UpiIdInput { bank_account_id: bank, upi_id: "shop@sbi".into(), payee_name: "T".into(), business: true, direct: true, merchant_code: String::new(), cashier_allowed: true }).unwrap();
    let shirt = product(&mut s, &owner, "Shirt", 1_000);
    let saree = product(&mut s, &owner, "Saree", 2_000);
    let trouser = product(&mut s, &owner, "Trouser", 1_200);
    let lakshmi = Some(CartCustomer { name: "Lakshmi".into(), phone: "9845012345".into(), ..Default::default() });

    let cart = Cart { lines: vec![line(&s, shirt, CartDiscount::Percent(1_000))], customer: lakshmi.clone(), discount_reason: "Regular".into(), ..Default::default() };
    let a = s.finalize_sale(&owner, &cart, &pay(vec![(PaymentMode::Cash, rs(900))], Paise::ZERO)).unwrap();
    assert_eq!(a.total, rs(900));

    let cart = Cart { lines: vec![line(&s, saree, CartDiscount::None)], ..Default::default() };
    let b = s.finalize_sale(&owner, &cart, &pay(vec![], rs(2_000))).unwrap();
    let w = s.upi_waiting().unwrap()[0].id;
    s.upi_received(&owner, w, rs(2_000), "").unwrap();

    let l = s.return_info(a.invoice_id).unwrap().lines[0].line_id;
    let r = s
        .post_return(
            &owner,
            &ReturnRequest {
                invoice_id: a.invoice_id,
                lines: vec![(l, Qty::ONE)],
                reason: "Size does not fit".into(),
                destination: Destination::Available,
                settlement: Settlement::ExchangeCredit,
                client_key: new_client_key(),
                late_override: None,
                condition: String::new(),
                responsibility: String::new(),
                claim: String::new(),
            },
        )
        .unwrap();
    let credit = s.credit_by_number(&r.number).unwrap().unwrap();
    assert_eq!(credit.amount, rs(900));
    let lakshmi_id = credit.customer_id.expect("the credit stays with Lakshmi");

    let cart = Cart { lines: vec![line(&s, trouser, CartDiscount::None)], credits: vec![credit.id], customer: Some(CartCustomer { id: Some(lakshmi_id), ..Default::default() }), ..Default::default() };
    let c = s.finalize_sale(&owner, &cart, &pay(vec![(PaymentMode::Cash, rs(300))], Paise::ZERO)).unwrap();
    assert_eq!(c.total, rs(1_200));
    Day { s, owner, a: a.invoice_id, b: b.invoice_id, c: c.invoice_id, shirt, lakshmi: lakshmi_id }
}

#[test]
fn the_books_count_b_and_c() {
    let Day { s, .. } = the_day();
    let t = retail_store::clock::today();
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
    // Composition: no GST, so sales before GST are the bills' totals.
    let pl = s.profit_and_loss(t, t).unwrap();
    assert_eq!(pl.total_income, rs(3_200), "income: {:?}", pl.income);
    let cogs: Paise = pl.expenses.iter().filter(|l| l.code == acct::COGS).map(|l| l.amount).sum();
    assert_eq!(cogs, rs(1_680), "cost of the saree and the trouser only, with their 5% GST (Composition)");
    // Money: the shirt's ₹900 stayed in the drawer and paid for most of the trouser.
    assert_eq!(s.expected_cash().unwrap(), rs(1_200));
    assert_eq!(s.account_balance(acct::CUSTOMER_ADVANCES).unwrap(), Paise::ZERO, "no credit left owing");
    let modes = s.payments_by_mode(t, t).unwrap();
    let net = |m: &str| modes.iter().filter(|x| x.mode == m).map(|x| x.money_in - x.money_out).sum::<Paise>();
    assert_eq!((net("cash"), net("upi")), (rs(1_200), rs(2_000)));
    // The Composition tax is on B and C.
    let q = s.composition_quarter(t).unwrap();
    assert_eq!(q.turnover, rs(3_200));
    assert_eq!(s.composition_year_turnover(t).unwrap(), rs(3_200));
}

#[test]
fn home_and_the_money_page_say_two_bills() {
    let Day { s, owner, .. } = the_day();
    let day = s.today_summary().unwrap();
    assert_eq!((day.bills, day.bills_returned_in_full, day.bills_kept()), (3, 1, 2), "3 bills made, 1 returned in full");
    assert_eq!((day.sales_total, day.returns_total, day.net_sales()), (rs(4_100), rs(900), rs(3_200)));
    assert_eq!((day.cash, day.upi), (rs(1_200), rs(2_000)), "takings match the sales");
    assert_eq!(day.cash + day.upi, day.net_sales());
    assert_eq!(s.my_bills_today(owner.id).unwrap(), (2, rs(3_200)));
}

#[test]
fn bills_mark_the_returned_one() {
    let Day { s, a, b, c, .. } = the_day();
    let list = s.invoices("", None, None, 50).unwrap();
    let get = |id: i64| list.iter().find(|x| x.id == id).unwrap();
    assert_eq!((get(a).returned_in_full, get(a).returned_total, get(a).exchange), (true, rs(900), false));
    assert_eq!((get(b).returned_in_full, get(b).returned, get(b).exchange), (false, false, false));
    assert_eq!((get(c).returned_in_full, get(c).returned, get(c).exchange), (false, false, true));
    assert_eq!(get(c).customer_name, "Lakshmi", "bill C names the credit's customer");
    let kept = list.iter().filter(|x| x.status == "final" && !x.returned_in_full).count();
    let net: Paise = list.iter().filter(|x| x.status == "final").map(|x| x.total - x.returned_total).sum();
    assert_eq!((kept, net), (2, rs(3_200)));
}

#[test]
fn every_sales_report_says_two_bills_and_3200() {
    let Day { s, owner, shirt, .. } = the_day();
    let t = retail_store::clock::today();
    // Sales by day, month, and year.
    let days = s.sales_by_day(t, t).unwrap();
    let sum = |f: fn(&retail_store::reports::DaySales) -> i64| days.iter().map(f).sum::<i64>();
    assert_eq!(sum(|d| d.bills), 2, "bills by day");
    assert_eq!(Paise(sum(|d| d.total.0)), rs(3_200));
    assert_eq!(Paise(sum(|d| d.taxable.0)), rs(3_200));
    assert_eq!(Paise(sum(|d| d.cost.0)), rs(1_680));
    assert_eq!(Paise(sum(|d| d.discount.0)), Paise::ZERO, "the shirt's discount went back with it");
    let months = s.sales_by_month(t, t).unwrap();
    assert_eq!((months.iter().map(|m| m.bills).sum::<i64>(), months.iter().map(|m| m.total).sum::<Paise>()), (2, rs(3_200)));
    let year = s.sales_between(t, t).unwrap();
    assert_eq!((year.bills, year.total), (2, rs(3_200)));
    // Sales by item: the shirt was sold and came back.
    let items = s.item_sales(t, t, ItemCut::Item, None).unwrap();
    assert_eq!(items.iter().map(|i| i.sales).sum::<Paise>(), rs(3_200));
    let sh = items.iter().find(|i| i.name.contains("Shirt")).unwrap();
    assert_eq!((sh.net_qty(), sh.sales), (Qty::ZERO, Paise::ZERO));
    let bs = s.bought_against_sold(t, t, ItemCut::Item, None).unwrap();
    assert_eq!(bs.iter().map(|b| b.net_sold()).sum::<Qty>(), Qty::units(2));
    // GST and HSN (Composition: no tax, sales less returns).
    assert_eq!(s.gst_summary(t, t).unwrap().iter().map(|r| r.taxable).sum::<Paise>(), rs(3_200));
    assert_eq!(s.hsn_summary(t, t).unwrap().iter().map(|r| r.taxable).sum::<Paise>(), rs(3_200));
    // Each person.
    let me = s.by_person(t, t).unwrap().into_iter().find(|p| p.user_id == owner.id).unwrap();
    assert_eq!((me.bills, me.total), (2, rs(3_200)));
    // Returns and stock.
    let back = s.returns_and_cancellations(t, t).unwrap();
    assert_eq!((back.len(), back[0].amount), (1, rs(900)));
    assert_eq!(s.returns_done(None, 10).unwrap()[0].outcome, "Credit used");
    assert_eq!(s.variant(shirt).unwrap().on_hand, Qty::units(5), "the shirt is back on the shelf");
    // Slow stock: the shirt was never really sold.
    let slow = s.slow_stock(t, 0).unwrap();
    assert_eq!(slow.iter().find(|x| x.name.contains("Shirt")).unwrap().last_sold, None);
}

#[test]
fn lakshmi_bought_one_bill_of_1200() {
    let Day { s, lakshmi, .. } = the_day();
    let t = retail_store::clock::today();
    let p = s.customer_profile(lakshmi).unwrap();
    assert_eq!((p.bills, p.spent_all, p.spent_year, p.average_bill), (1, rs(1_200), rs(1_200), rs(1_200)));
    let top = s.top_customers(t, t, 10).unwrap();
    let l = top.iter().find(|x| x.id == lakshmi).unwrap();
    assert_eq!((l.bills, l.spent), (1, rs(1_200)));
    assert_eq!(s.spent_by_customer(t, t).unwrap(), vec![(lakshmi, rs(1_200))]);
}

#[test]
fn bill_a_from_yesterday_comes_off_today() {
    // The shirt was bought yesterday and brought back today: yesterday keeps its sale, today
    // takes it off with the bill, and the two days together are still 2 bills and ₹3,200.
    let Day { s, a, .. } = the_day();
    let t = retail_store::clock::today();
    let y = t - time::Duration::days(1);
    let yd = retail_store::clock::fmt_date(y);
    s.conn().execute("UPDATE sales_invoices SET date = ?1 WHERE id = ?2", rusqlite::params![yd, a]).unwrap();
    s.conn().execute("UPDATE journals SET date = ?1 WHERE doc_type = 'sale' AND doc_id = ?2", rusqlite::params![yd, a]).unwrap();
    s.conn().execute("UPDATE payments SET date = ?1 WHERE doc_type = 'sale' AND doc_id = ?2", rusqlite::params![yd, a]).unwrap();
    let days = s.sales_by_day(y, t).unwrap();
    let on = |d: time::Date| days.iter().find(|x| x.date == retail_store::clock::fmt_date(d)).map(|x| (x.bills, x.total)).unwrap();
    assert_eq!(on(y), (1, rs(900)), "yesterday: bill A");
    assert_eq!(on(t), (1, rs(2_300)), "today: B and C, less A returned in full");
    assert_eq!((days.iter().map(|d| d.bills).sum::<i64>(), days.iter().map(|d| d.total).sum::<Paise>()), (2, rs(3_200)));
    let today = s.today_summary().unwrap();
    assert_eq!((today.bills, today.bills_returned_in_full, today.bills_kept(), today.net_sales()), (2, 1, 1, rs(2_300)));
    let two = s.sales_between(y, t).unwrap();
    assert_eq!((two.bills, two.total), (2, rs(3_200)));
    assert!(s.books_balance().unwrap());
}

#[test]
fn an_undone_exchange_makes_the_bill_a_sale_again() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, composition: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.set_return_policy(&owner, 0, 30).unwrap();
    let shirt = product(&mut s, &owner, "Shirt", 1_000);
    let cart = Cart { lines: vec![line(&s, shirt, CartDiscount::None)], ..Default::default() };
    let a = s.finalize_sale(&owner, &cart, &pay(vec![(PaymentMode::Cash, rs(1_000))], Paise::ZERO)).unwrap();
    let l = s.return_info(a.invoice_id).unwrap().lines[0].line_id;
    let req = ReturnRequest {
        invoice_id: a.invoice_id,
        lines: vec![(l, Qty::ONE)],
        reason: "Size does not fit".into(),
        destination: Destination::Available,
        settlement: Settlement::ExchangeCredit,
        client_key: new_client_key(),
        late_override: None,
        condition: String::new(),
        responsibility: String::new(),
        claim: String::new(),
    };
    let r = s.post_return(&owner, &req).unwrap();
    let t = retail_store::clock::today();
    assert_eq!(s.today_summary().unwrap().bills_kept(), 0);
    assert_eq!(s.sales_by_day(t, t).unwrap().iter().map(|d| (d.bills, d.total)).collect::<Vec<_>>(), vec![(0, Paise::ZERO)]);
    let credit = s.credit_by_number(&r.number).unwrap().unwrap();
    s.undo_exchange(&owner, credit.id).unwrap();
    let day = s.today_summary().unwrap();
    assert_eq!((day.bills_kept(), day.net_sales()), (1, rs(1_000)));
    assert_eq!(s.sales_by_day(t, t).unwrap().iter().map(|d| (d.bills, d.total)).collect::<Vec<_>>(), vec![(1, rs(1_000))]);
    let bill = s.invoices("", None, None, 5).unwrap().into_iter().find(|b| b.id == a.invoice_id).unwrap();
    assert_eq!((bill.returned_in_full, bill.returned, bill.returned_total), (false, false, Paise::ZERO));
    assert!(s.books_balance().unwrap());
}

// ---- An exchange of part of a bill, and exchanges with dues (the user, 2026-11-27) ----

fn shop() -> (Store, User) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, composition: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.set_return_policy(&owner, 0, 30).unwrap();
    (s, owner)
}

fn lakshmi() -> Option<CartCustomer> {
    Some(CartCustomer { name: "Lakshmi".into(), phone: "9845012345".into(), ..Default::default() })
}

/// Brings back one piece of the bill's line `idx` for exchange credit.
fn exchange(s: &mut Store, owner: &User, invoice_id: i64, idx: usize) -> retail_store::returns::ReturnResult {
    let l = s.return_info(invoice_id).unwrap().lines[idx].line_id;
    s.post_return(
        owner,
        &ReturnRequest {
            invoice_id,
            lines: vec![(l, Qty::ONE)],
            reason: "Size does not fit".into(),
            destination: Destination::Available,
            settlement: Settlement::ExchangeCredit,
            client_key: new_client_key(),
            late_override: None,
            condition: String::new(),
            responsibility: String::new(),
            claim: String::new(),
        },
    )
    .unwrap()
}

/// A new bill for Lakshmi paid first with the credit, then `cash`; the rest is left due.
fn bill_with_credit(s: &mut Store, owner: &User, vid: i64, credit_id: i64, cash: Paise) -> i64 {
    let who = s.store_credit(credit_id).unwrap().customer_id;
    let cart = Cart { lines: vec![line(s, vid, CartDiscount::None)], credits: vec![credit_id], customer: Some(CartCustomer { id: who, ..Default::default() }), ..Default::default() };
    s.finalize_sale(owner, &cart, &pay(if cash.is_zero() { vec![] } else { vec![(PaymentMode::Cash, cash)] }, Paise::ZERO)).unwrap().invoice_id
}

fn settled(s: &Store, how: &str) -> Paise {
    let t = retail_store::clock::today();
    s.return_settlements(t, t).unwrap().into_iter().filter(|l| l.how == how).map(|l| l.amount).sum()
}

#[test]
fn a_part_returned_bill_still_counts_with_what_was_kept() {
    // A: Lakshmi's shirt ₹1,000 and kurti ₹800, ₹180 off the bill, ₹1,620 in cash. B: a
    // walk-in's saree, ₹2,000 by UPI. Only the shirt comes back: ₹900 credit (its ₹100 share
    // of the discount stays off). C: a trouser, ₹1,200, the ₹900 credit and ₹300 in cash.
    // A is still a sale, of the kurti (₹720): 3 bills, ₹720 + ₹2,000 + ₹1,200 = ₹3,920.
    let (mut s, owner) = shop();
    let shirt = product(&mut s, &owner, "Shirt", 1_000);
    let kurti = product(&mut s, &owner, "Kurti", 800);
    let saree = product(&mut s, &owner, "Saree", 2_000);
    let trouser = product(&mut s, &owner, "Trouser", 1_200);
    let cart = Cart { lines: vec![line(&s, shirt, CartDiscount::None), line(&s, kurti, CartDiscount::None)], bill_discount: rs(180).0, discount_reason: "Regular".into(), customer: lakshmi(), ..Default::default() };
    let a = s.finalize_sale(&owner, &cart, &pay(vec![(PaymentMode::Cash, rs(1_620))], Paise::ZERO)).unwrap().invoice_id;
    let cart = Cart { lines: vec![line(&s, saree, CartDiscount::None)], ..Default::default() };
    s.finalize_sale(&owner, &cart, &pay(vec![(PaymentMode::Upi, rs(2_000))], Paise::ZERO)).unwrap();
    let r = exchange(&mut s, &owner, a, 0);
    assert_eq!((r.amount, r.dues_reduced), (rs(900), Paise::ZERO));
    let credit = s.credit_by_number(&r.number).unwrap().unwrap();
    let c = bill_with_credit(&mut s, &owner, trouser, credit.id, rs(300));
    let t = retail_store::clock::today();

    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
    assert_eq!(s.profit_and_loss(t, t).unwrap().total_income, rs(3_920));
    // Home.
    let day = s.today_summary().unwrap();
    assert_eq!((day.bills, day.bills_returned_in_full, day.bills_kept()), (3, 0, 3), "a bill with an item kept is still a bill");
    assert_eq!((day.sales_total, day.returns_total, day.net_sales()), (rs(4_820), rs(900), rs(3_920)));
    assert_eq!((day.cash, day.upi), (rs(1_920), rs(2_000)));
    assert_eq!(s.my_bills_today(owner.id).unwrap(), (3, rs(3_920)));
    // Bills.
    let list = s.invoices("", None, None, 50).unwrap();
    let get = |id: i64| list.iter().find(|x| x.id == id).unwrap();
    assert_eq!((get(a).returned, get(a).returned_in_full, get(a).returned_total), (true, false, rs(900)), "A: part returned");
    assert!(get(c).exchange);
    let net: Paise = list.iter().map(|x| x.total - x.returned_total).sum();
    assert_eq!(net, rs(3_920));
    // Reports.
    let days = s.sales_by_day(t, t).unwrap();
    assert_eq!((days[0].bills, days[0].total, days[0].discount), (3, rs(3_920), rs(80)), "the kurti's ₹80 of the discount is still given");
    let months = s.sales_by_month(t, t).unwrap();
    assert_eq!((months[0].bills, months[0].total), (3, rs(3_920)));
    let year = s.sales_between(t, t).unwrap();
    assert_eq!((year.bills, year.total), (3, rs(3_920)));
    let me = s.by_person(t, t).unwrap().into_iter().find(|p| p.user_id == owner.id).unwrap();
    assert_eq!((me.bills, me.total), (3, rs(3_920)));
    let items = s.item_sales(t, t, ItemCut::Item, None).unwrap();
    assert_eq!(items.iter().map(|i| i.sales).sum::<Paise>(), rs(3_920));
    let sh = items.iter().find(|i| i.name.contains("Shirt")).unwrap();
    assert_eq!((sh.net_qty(), sh.sales), (Qty::ZERO, Paise::ZERO));
    let ku = items.iter().find(|i| i.name.contains("Kurti")).unwrap();
    assert_eq!((ku.net_qty(), ku.sales), (Qty::ONE, rs(720)));
    assert_eq!(s.composition_quarter(t).unwrap().turnover, rs(3_920));
    // Lakshmi: A (the kurti) and C.
    let lak = credit.customer_id.unwrap();
    let p = s.customer_profile(lak).unwrap();
    assert_eq!((p.bills, p.spent_all), (2, rs(1_920)));
    let top = s.top_customers(t, t, 10).unwrap();
    let l = top.iter().find(|x| x.id == lak).unwrap();
    assert_eq!((l.bills, l.spent), (2, rs(1_920)));
    // Returns.
    let done = s.returns_done(None, 10).unwrap();
    assert_eq!((done.len(), done[0].amount, done[0].outcome.as_str(), done[0].off_dues), (1, rs(900), "Credit used", Paise::ZERO));
    assert_eq!(settled(&s, "exchange_credit"), rs(900));
    assert_eq!(s.account_balance(acct::CUSTOMER_ADVANCES).unwrap(), Paise::ZERO);
}

#[test]
fn an_exchange_gives_credit_only_for_what_was_paid() {
    // A: Lakshmi's shirt, ₹1,000: ₹400 in cash, ₹600 left due. She brings it back for
    // exchange: the ₹600 never paid comes off her dues and only the ₹400 she paid is credit
    // (returns module §12), never ₹1,000 of credit while she still owes ₹600 on a bill she
    // gave back. C: a trouser, ₹1,200: the ₹400 credit, ₹500 in cash, ₹300 left due on C.
    let (mut s, owner) = shop();
    let shirt = product(&mut s, &owner, "Shirt", 1_000);
    let trouser = product(&mut s, &owner, "Trouser", 1_200);
    let cart = Cart { lines: vec![line(&s, shirt, CartDiscount::None)], customer: lakshmi(), ..Default::default() };
    let a = s.finalize_sale(&owner, &cart, &pay(vec![(PaymentMode::Cash, rs(400))], Paise::ZERO)).unwrap().invoice_id;
    assert_eq!(s.unpaid_on_bill(a).unwrap(), rs(600));
    let r = exchange(&mut s, &owner, a, 0);
    assert_eq!((r.amount, r.dues_reduced), (rs(1_000), rs(600)));
    let credit = s.credit_by_number(&r.number).unwrap().unwrap();
    let lak = credit.customer_id.unwrap();
    assert_eq!(credit.left(), rs(400), "credit for what was paid");
    assert_eq!(s.customer(lak).unwrap().dues, Paise::ZERO, "the unpaid ₹600 is cancelled");
    let done = s.returns_done(None, 5).unwrap();
    assert_eq!((done[0].outcome.as_str(), done[0].off_dues), ("Credit waiting", rs(600)));
    assert!(s.books_balance().unwrap());

    let c = bill_with_credit(&mut s, &owner, trouser, credit.id, rs(500));
    let t = retail_store::clock::today();
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
    // Only C is a sale; the money is ₹400 + ₹500 in the drawer and ₹300 owed on C.
    assert_eq!(s.profit_and_loss(t, t).unwrap().total_income, rs(1_200));
    let day = s.today_summary().unwrap();
    assert_eq!((day.bills_kept(), day.net_sales()), (1, rs(1_200)));
    assert_eq!((day.cash, day.due_collected), (rs(900), Paise::ZERO), "dues cancelled by a return are not dues collected");
    assert_eq!(day.cash + s.customer(lak).unwrap().dues, day.net_sales());
    assert_eq!(s.customer(lak).unwrap().dues, rs(300));
    assert_eq!(s.account_balance(acct::RECEIVABLES).unwrap(), rs(300));
    assert_eq!(s.account_balance(acct::CUSTOMER_ADVANCES).unwrap(), Paise::ZERO);
    let list = s.invoices("", None, None, 50).unwrap();
    let get = |id: i64| list.iter().find(|x| x.id == id).unwrap();
    assert_eq!((get(a).returned_in_full, get(a).due), (true, Paise::ZERO), "nothing is due on the bill she gave back");
    assert_eq!((get(c).exchange, get(c).due), (true, rs(300)));
    let days = s.sales_by_day(t, t).unwrap();
    assert_eq!((days[0].bills, days[0].total), (1, rs(1_200)));
    assert_eq!(s.sales_between(t, t).unwrap().total, rs(1_200));
    let p = s.customer_profile(lak).unwrap();
    assert_eq!((p.bills, p.spent_all), (1, rs(1_200)));
    let done = s.returns_done(None, 5).unwrap();
    assert_eq!((done[0].outcome.as_str(), done[0].off_dues, done[0].used_on.is_empty()), ("Credit used", rs(600), false));
    // How it was settled: ₹600 off dues and ₹400 credit, the ₹1,000 that came back.
    assert_eq!((settled(&s, "reduce_dues"), settled(&s, "exchange_credit")), (rs(600), rs(400)));

    // She pays the ₹300 later by UPI: dues collected, not a sale.
    s.receive_due(&owner, lak, PaymentMode::Upi, rs(300), "").unwrap();
    let day = s.today_summary().unwrap();
    assert_eq!((day.bills_kept(), day.net_sales(), day.due_collected, day.upi), (1, rs(1_200), rs(300), rs(300)));
    assert_eq!(s.profit_and_loss(t, t).unwrap().total_income, rs(1_200));
    assert_eq!(s.sales_by_day(t, t).unwrap()[0].total, rs(1_200));
    assert_eq!(s.customer(lak).unwrap().dues, Paise::ZERO);
    assert!(s.books_balance().unwrap());
}

#[test]
fn undoing_the_exchange_puts_the_dues_back() {
    let (mut s, owner) = shop();
    let shirt = product(&mut s, &owner, "Shirt", 1_000);
    let cart = Cart { lines: vec![line(&s, shirt, CartDiscount::None)], customer: lakshmi(), ..Default::default() };
    let a = s.finalize_sale(&owner, &cart, &pay(vec![(PaymentMode::Cash, rs(400))], Paise::ZERO)).unwrap().invoice_id;
    let r = exchange(&mut s, &owner, a, 0);
    let credit = s.credit_by_number(&r.number).unwrap().unwrap();
    let lak = credit.customer_id.unwrap();
    s.undo_exchange(&owner, credit.id).unwrap();
    assert!(s.books_balance().unwrap());
    assert_eq!(s.customer(lak).unwrap().dues, rs(600), "she owes the ₹600 again");
    assert_eq!((s.account_balance(acct::RECEIVABLES).unwrap(), s.account_balance(acct::CUSTOMER_ADVANCES).unwrap()), (rs(600), Paise::ZERO));
    let day = s.today_summary().unwrap();
    assert_eq!((day.bills_kept(), day.net_sales(), day.cash), (1, rs(1_000), rs(400)));
    let bill = s.invoices("", None, None, 5).unwrap().into_iter().find(|b| b.id == a).unwrap();
    assert_eq!((bill.returned, bill.due), (false, rs(600)));
    assert_eq!(s.returns_done(None, 5).unwrap()[0].outcome, "Undone");
    assert_eq!(s.unpaid_on_bill(a).unwrap(), rs(600));
}

#[test]
fn a_bill_not_paid_at_all_gives_no_credit() {
    // The shirt was taken wholly on dues: bringing it back only cancels the ₹1,000 owed.
    let (mut s, owner) = shop();
    let shirt = product(&mut s, &owner, "Shirt", 1_000);
    let cart = Cart { lines: vec![line(&s, shirt, CartDiscount::None)], customer: lakshmi(), ..Default::default() };
    let a = s.finalize_sale(&owner, &cart, &pay(vec![], Paise::ZERO)).unwrap().invoice_id;
    let r = exchange(&mut s, &owner, a, 0);
    assert_eq!((r.amount, r.dues_reduced), (rs(1_000), rs(1_000)));
    let credit = s.credit_by_number(&r.number).unwrap().unwrap();
    assert_eq!(credit.left(), Paise::ZERO);
    assert!(s.open_credits(None).unwrap().is_empty(), "no credit waits for a new bill");
    assert_eq!(s.customer(credit.customer_id.unwrap()).unwrap().dues, Paise::ZERO);
    let done = s.returns_done(None, 5).unwrap();
    assert_eq!((done[0].outcome.as_str(), done[0].off_dues), ("Taken off dues", rs(1_000)));
    assert_eq!(settled(&s, "reduce_dues"), rs(1_000));
    let day = s.today_summary().unwrap();
    assert_eq!((day.bills_kept(), day.net_sales(), day.cash, day.due_collected), (0, Paise::ZERO, Paise::ZERO, Paise::ZERO));
    assert!(s.books_balance().unwrap());
    // Undone by mistake: the dues come back.
    s.undo_exchange(&owner, credit.id).unwrap();
    assert_eq!(s.customer(credit.customer_id.unwrap()).unwrap().dues, rs(1_000));
    assert!(s.books_balance().unwrap());
}

#[test]
fn a_second_exchange_on_the_bill_takes_off_only_what_is_still_unpaid() {
    // Lakshmi owes ₹500 on an older bill X. A: shirt ₹1,000 and kurti ₹800, ₹1,000 paid, ₹800
    // due. The shirt comes back: ₹800 off the dues, ₹200 credit. Then the kurti: nothing on A
    // is unpaid now, so all ₹800 is credit; X's ₹500 is still owed. She paid ₹1,000 on A and
    // has ₹1,000 of credit.
    let (mut s, owner) = shop();
    let shirt = product(&mut s, &owner, "Shirt", 1_000);
    let kurti = product(&mut s, &owner, "Kurti", 800);
    let dupatta = product(&mut s, &owner, "Dupatta", 500);
    let cart = Cart { lines: vec![line(&s, dupatta, CartDiscount::None)], customer: lakshmi(), ..Default::default() };
    s.finalize_sale(&owner, &cart, &pay(vec![], Paise::ZERO)).unwrap();
    let cart = Cart { lines: vec![line(&s, shirt, CartDiscount::None), line(&s, kurti, CartDiscount::None)], customer: lakshmi(), ..Default::default() };
    let a = s.finalize_sale(&owner, &cart, &pay(vec![(PaymentMode::Cash, rs(1_000))], Paise::ZERO)).unwrap().invoice_id;
    let r1 = exchange(&mut s, &owner, a, 0);
    assert_eq!((r1.amount, r1.dues_reduced), (rs(1_000), rs(800)));
    assert_eq!(s.unpaid_on_bill(a).unwrap(), Paise::ZERO, "A is settled; X's dues are not A's");
    let r2 = exchange(&mut s, &owner, a, 1);
    assert_eq!((r2.amount, r2.dues_reduced), (rs(800), Paise::ZERO));
    let lak = s.credit_by_number(&r2.number).unwrap().unwrap().customer_id.unwrap();
    assert_eq!(s.customer(lak).unwrap().dues, rs(500));
    assert_eq!(s.open_credits(Some(lak)).unwrap().iter().map(|c| c.left()).sum::<Paise>(), rs(1_000));
    let bill = s.invoices("", None, None, 5).unwrap().into_iter().find(|b| b.id == a).unwrap();
    assert_eq!((bill.returned_in_full, bill.due), (true, Paise::ZERO));
    assert!(s.books_balance().unwrap());
}
