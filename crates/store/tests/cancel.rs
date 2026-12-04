//! Cancelling today's bill: exact reversal of stock, money, dues, and GST, and the rules
//! that send everything else to Returns.

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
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

fn setup(opening: i64) -> (Store, User, i64) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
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
                variants: vec![VariantInput { size: "M".into(), color: "Teal".into(), price: rs(949), mrp: rs(1_199), ..Default::default() }],
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    s.post_opening_stock(&owner, vid, Qty::units(opening), rs(520)).unwrap();
    (s, owner, vid)
}

fn cart(s: &Store, vid: i64, qty: i64, customer: Option<CartCustomer>) -> Cart {
    let v = s.variant(vid).unwrap();
    Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::Percent(1_000), rate_override_bps: None }],
        discount_reason: "Regular customer".into(),
        customer,
        ..Default::default()
    }
}

fn checkout(payments: Vec<(PaymentMode, Paise)>) -> Checkout {
    Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments, client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO }
}

fn approve(owner: &User) -> OwnerOverride {
    OwnerOverride { owner: owner.clone(), reason: "Wrong items scanned".into() }
}

fn balances(s: &Store) -> Vec<(String, Paise)> {
    s.account_balances().unwrap().into_iter().map(|b| (b.code, b.balance)).collect()
}

#[test]
fn cancel_reverses_stock_money_dues_and_gst_exactly() {
    let (mut s, owner, vid) = setup(10);
    let before = balances(&s);
    let customer = CartCustomer { name: "Asha".into(), phone: "9876543210".into(), ..Default::default() };
    let c = cart(&s, vid, 3, Some(customer));
    let total = s.preview_sale(&c).unwrap().totals.grand_total;
    let sale = s.finalize_sale(&owner, &c, &checkout(vec![(PaymentMode::Cash, rs(1_000)), (PaymentMode::Upi, rs(500))])).unwrap();
    let due = total - rs(1_500);
    assert_eq!(sale.due, due);
    let cid = s.customers("Asha", false).unwrap()[0].id;
    assert_eq!(s.customer(cid).unwrap().dues, due);

    let p = s.cancel_preview(sale.invoice_id).unwrap();
    assert_eq!(p.blocked, None);
    assert_eq!(p.items_back, Qty::units(3));
    assert_eq!(p.refunds, vec![(PaymentMode::Cash, rs(1_000)), (PaymentMode::Upi, rs(500))]);
    assert_eq!(p.dues_cancelled, due);
    assert_eq!(p.refund_total() + p.dues_cancelled, total);

    let r = s.cancel_bill(&owner, sale.invoice_id, &approve(&owner)).unwrap();
    assert_eq!(r.refunds, p.refunds);

    // Stock, dues, and every account are back where they were before the bill.
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(10));
    assert_eq!(s.customer(cid).unwrap().dues, Paise::ZERO);
    assert_eq!(balances(&s), before);
    healthy(&s);

    // The bill keeps its number, marked cancelled, and drops out of sales and GST.
    let doc = s.invoice(sale.invoice_id).unwrap();
    assert_eq!(doc.status, "cancelled");
    assert_eq!(doc.cancel_reason, "Wrong items scanned");
    assert!(doc.cancelled_at.is_some());
    let today = retail_store::clock::today();
    let day = s.day_summary(today).unwrap();
    assert_eq!((day.bills, day.sales_total, day.cash, day.upi, day.due_created), (0, Paise::ZERO, Paise::ZERO, Paise::ZERO, Paise::ZERO));
    assert!(s.hsn_summary(today, today).unwrap().is_empty());
    assert!(s.sales_by_day(today, today).unwrap().is_empty());
    // It is still counted as issued, and as cancelled, for GSTR-1.
    let docs = s.documents_issued(today, today).unwrap();
    assert_eq!(docs.len(), 1);
    assert_eq!((docs[0].kind, docs[0].issued, docs[0].cancelled), ("Bills", 1, 1));
    assert_eq!(docs[0].first, doc.number);

    // Cancelling twice does nothing more.
    assert!(s.cancel_bill(&owner, sale.invoice_id, &approve(&owner)).is_err());
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(10));
    healthy(&s);
}

#[test]
fn cancel_after_selling_beyond_stock_keeps_stock_value_right() {
    // One piece on the shelf, three billed with the owner's override: stock goes to -2.
    let (mut s, owner, vid) = setup(1);
    let c = cart(&s, vid, 3, None);
    let total = s.preview_sale(&c).unwrap().totals.grand_total;
    let mut co = checkout(vec![(PaymentMode::Cash, total)]);
    co.stock_override = Some(OwnerOverride { owner: owner.clone(), reason: "Pieces in the back room".into() });
    let sale = s.finalize_sale(&owner, &c, &co).unwrap();
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(-2));
    s.cancel_bill(&owner, sale.invoice_id, &approve(&owner)).unwrap();
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(1));
    healthy(&s);
}

#[test]
fn only_the_owner_with_a_reason_can_cancel() {
    let (mut s, owner, vid) = setup(10);
    let c = cart(&s, vid, 1, None);
    let total = s.preview_sale(&c).unwrap().totals.grand_total;
    let sale = s.finalize_sale(&owner, &c, &checkout(vec![(PaymentMode::Cash, total)])).unwrap();
    let cashier_id = s.add_cashier(&owner, "Ravi", "7391").unwrap();
    let cashier = User { id: cashier_id, name: "Ravi".into(), role: "cashier".into() };
    let by_cashier = OwnerOverride { owner: cashier.clone(), reason: "Mistake".into() };
    assert!(matches!(s.cancel_bill(&cashier, sale.invoice_id, &by_cashier), Err(StoreError::NeedsApproval(_))));
    let no_reason = OwnerOverride { owner: owner.clone(), reason: "  ".into() };
    assert!(matches!(s.cancel_bill(&owner, sale.invoice_id, &no_reason), Err(StoreError::Invalid(_))));
    assert_eq!(s.invoice(sale.invoice_id).unwrap().status, "final");
    // A cashier at the counter with the owner's approval (PIN) can.
    s.cancel_bill(&cashier, sale.invoice_id, &approve(&owner)).unwrap();
    assert_eq!(s.invoice(sale.invoice_id).unwrap().status, "cancelled");
    healthy(&s);
}

#[test]
fn older_or_returned_bills_go_to_returns_instead() {
    let (mut s, owner, vid) = setup(10);

    // Yesterday's bill.
    let c = cart(&s, vid, 1, None);
    let total = s.preview_sale(&c).unwrap().totals.grand_total;
    let old = s.finalize_sale(&owner, &c, &checkout(vec![(PaymentMode::Cash, total)])).unwrap();
    let yesterday = retail_store::clock::today() - time::Duration::days(1);
    s.conn().execute("UPDATE sales_invoices SET date = ?1 WHERE id = ?2", (retail_store::clock::fmt_date(yesterday), old.invoice_id)).unwrap();
    // An older bill: the owner may cancel it, unless its quarter's Composition tax is paid.
    let p = s.cancel_preview(old.invoice_id).unwrap();
    assert!(p.blocked.is_none());
    s.conn()
        .execute("INSERT INTO composition_payments(quarter_from, quarter_to, turnover, cgst, sgst, paid_on, mode, created_at) VALUES (?1, ?1, 0, 0, 0, ?1, 'bank', ?1)", [retail_store::clock::fmt_date(yesterday)])
        .unwrap();
    let p = s.cancel_preview(old.invoice_id).unwrap();
    assert!(p.blocked.unwrap().contains("already paid"));
    assert!(s.cancel_bill(&owner, old.invoice_id, &approve(&owner)).is_err());

    // A bill with a return against it.
    let c = cart(&s, vid, 2, None);
    let t = s.preview_sale(&c).unwrap().totals.grand_total;
    let sale = s.finalize_sale(&owner, &c, &checkout(vec![(PaymentMode::Cash, t)])).unwrap();
    let line = s.return_info(sale.invoice_id).unwrap().lines[0].line_id;
    s.post_return(
        &owner,
        &ReturnRequest {
            invoice_id: sale.invoice_id,
            lines: vec![(line, Qty::units(1))],
            reason: "Size does not fit".into(),
            destination: Destination::Available,
            settlement: Settlement::Refund(PaymentMode::Cash),
            client_key: new_client_key(),
            late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
        },
    )
    .unwrap();
    assert!(s.cancel_preview(sale.invoice_id).unwrap().blocked.unwrap().contains("already returned"));
    assert!(s.cancel_bill(&owner, sale.invoice_id, &approve(&owner)).is_err());
    healthy(&s);
}

#[test]
fn dues_already_collected_block_cancel() {
    let (mut s, owner, vid) = setup(10);
    let customer = CartCustomer { name: "Meena".into(), phone: "9123456780".into(), ..Default::default() };
    let c = cart(&s, vid, 1, Some(customer));
    let sale = s.finalize_sale(&owner, &c, &checkout(vec![(PaymentMode::Cash, rs(100))])).unwrap();
    let cid = s.customers("Meena", false).unwrap()[0].id;
    s.receive_due(&owner, cid, PaymentMode::Upi, rs(50), "").unwrap();
    assert!(s.cancel_preview(sale.invoice_id).unwrap().blocked.unwrap().contains("already been collected"));
    assert!(s.cancel_bill(&owner, sale.invoice_id, &approve(&owner)).is_err());
    healthy(&s);
}

#[test]
fn takings_exclude_returns_set_against_dues() {
    let (mut s, owner, vid) = setup(10);
    let customer = CartCustomer { name: "Lata".into(), phone: "9000000001".into(), ..Default::default() };
    let c = cart(&s, vid, 2, Some(customer));
    let sale = s.finalize_sale(&owner, &c, &checkout(vec![])).unwrap();
    let line = s.return_info(sale.invoice_id).unwrap().lines[0].line_id;
    s.post_return(
        &owner,
        &ReturnRequest {
            invoice_id: sale.invoice_id,
            lines: vec![(line, Qty::units(1))],
            reason: "Size does not fit".into(),
            destination: Destination::Available,
            settlement: Settlement::ReduceDues,
            client_key: new_client_key(),
            late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
        },
    )
    .unwrap();
    let day = s.today_summary().unwrap();
    assert_eq!(day.cash, Paise::ZERO, "no cash changed hands");
    assert_eq!(day.due_collected, Paise::ZERO, "a return is not money collected");
    assert_eq!(s.account_balance(acct::CASH).unwrap(), Paise::ZERO);
    healthy(&s);
}

/// PRD §13 cancellation and recreation: a cancelled bill's items come back as a new cart
/// with the same prices, discounts, and customer, and the new bill comes to the same total.
#[test]
fn a_cancelled_bill_can_be_made_again() {
    let (mut s, owner, vid) = setup(10);
    let customer = CartCustomer { name: "Asha".into(), phone: "9876543210".into(), ..Default::default() };
    let mut c = cart(&s, vid, 2, Some(customer));
    c.bill_discount = rs(50).0;
    c.discount_reason = "Regular customer".into();
    let total = s.preview_sale(&c).unwrap().totals.grand_total;
    let sale = s.finalize_sale(&owner, &c, &checkout(vec![(PaymentMode::Cash, total)])).unwrap();
    assert!(s.cart_from_cancelled_bill(sale.invoice_id).is_err(), "a bill that stands is never copied");
    s.cancel_bill(&owner, sale.invoice_id, &approve(&owner)).unwrap();

    let again = s.cart_from_cancelled_bill(sale.invoice_id).unwrap();
    assert_eq!(again.lines.len(), 1);
    assert_eq!((again.lines[0].variant_id, again.lines[0].qty, again.lines[0].unit_price), (Some(vid), Qty::units(2).0, rs(949).0));
    assert!(matches!(again.lines[0].discount, CartDiscount::Amount(_)));
    assert_eq!((again.bill_discount, again.discount_reason.as_str()), (rs(50).0, "Regular customer"));
    assert_eq!(again.customer.as_ref().map(|c| c.phone.as_str()), Some("9876543210"));
    assert_eq!(s.preview_sale(&again).unwrap().totals.grand_total, total, "the same bill again comes to the same total");
    let remade = s.finalize_sale(&owner, &again, &checkout(vec![(PaymentMode::Cash, total)])).unwrap();
    assert_ne!(remade.invoice_id, sale.invoice_id);
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(8));
    healthy(&s);

    // A walk-in bill stays a walk-in.
    let w = cart(&s, vid, 1, None);
    let wt = s.preview_sale(&w).unwrap().totals.grand_total;
    let ws = s.finalize_sale(&owner, &w, &checkout(vec![(PaymentMode::Cash, wt)])).unwrap();
    s.cancel_bill(&owner, ws.invoice_id, &approve(&owner)).unwrap();
    assert!(s.cart_from_cancelled_bill(ws.invoice_id).unwrap().customer.is_none());
}

/// A test bill from an earlier day (the user, 2026-11-26: two test bills could not be taken
/// off): the owner cancels it with a reason; its items can stay out of stock when the count
/// already took them off, the cost written off, and the books still balance.
#[test]
fn the_owner_cancels_an_older_test_bill_keeping_stock_as_it_is() {
    let (mut s, owner, vid) = setup(10);
    let before = s.variant(vid).unwrap().on_hand;
    let c = cart(&s, vid, 1, None);
    let total = s.preview_sale(&c).unwrap().totals.grand_total;
    let bill = s.finalize_sale(&owner, &c, &checkout(vec![(PaymentMode::Cash, total)])).unwrap().invoice_id;
    s.conn().execute("UPDATE sales_invoices SET date = date(date, '-2 day') WHERE id = ?1", [bill]).unwrap();
    assert!(s.cancel_preview(bill).unwrap().blocked.is_none(), "an older bill can be cancelled by the owner");
    let ok = OwnerOverride { owner: owner.clone(), reason: "Test bill".into() };
    s.cancel_bill_with(&owner, bill, &ok, false).unwrap();
    assert_eq!(s.invoice(bill).unwrap().status, "cancelled");
    assert_eq!(s.variant(vid).unwrap().on_hand, before - Qty::ONE, "stock stays as it is");
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}
