//! Returns without a bill: not accepted until the owner chooses; then exchange only, with the
//! owner's approval, at the lowest price the item sold for in 90 days, with no GST taken back.

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::nobill::{NoBillPolicy, NoBillRequest};
use retail_store::returns::Destination;
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::{Store, StoreError};

mod common;
use common::SignInByPin;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}

fn sell(s: &mut Store, owner: &User, vid: i64, discount: CartDiscount) {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount, rate_override_bps: None }],
        discount_reason: "Regular customer".into(),
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    s.finalize_sale(owner, &cart, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap();
}

#[test]
fn no_bill_returns_are_exchange_only_at_the_lowest_recent_price() {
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
    s.post_opening_stock(&owner, vid, Qty::units(10), rs(520)).unwrap();
    s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = s.sign_in_pin("1357").unwrap();
    let ok = OwnerOverride { owner: owner.clone(), reason: "Regular customer, lost the bill".into() };
    let req = |dest: Destination| NoBillRequest {
        variant_id: vid,
        qty: Qty::ONE,
        destination: dest,
        reason: "Size too small".into(),
        condition: "New, with tags".into(),
        customer_name: "Asha".into(),
        customer_phone: "98450 11111".into(),
        client_key: new_client_key(),
    };

    // Not accepted until the owner chooses, and only the owner chooses.
    assert_eq!(s.no_bill_policy().unwrap(), NoBillPolicy::NotAccepted);
    assert!(matches!(s.post_no_bill_return(&cashier, &ok, &req(Destination::Available)), Err(StoreError::Invalid(m)) if m.contains("not accepted")));
    assert!(s.set_no_bill_policy(&cashier, NoBillPolicy::ExchangeOnly).is_err());
    s.set_no_bill_policy(&owner, NoBillPolicy::ExchangeOnly).unwrap();

    // An item that has not sold in 90 days has no price to check.
    assert_eq!(s.no_bill_price(vid).unwrap(), None);
    assert!(matches!(s.post_no_bill_return(&cashier, &ok, &req(Destination::Available)), Err(StoreError::Invalid(m)) if m.contains("has not sold on a bill")));

    // Sold at ₹949 and at 10% off: the lowest, ₹854.10, is the credit.
    sell(&mut s, &owner, vid, CartDiscount::None);
    sell(&mut s, &owner, vid, CartDiscount::Percent(1_000));
    let price = s.no_bill_price(vid).unwrap().unwrap();
    assert_eq!((price.lowest, price.unit, price.current), (Paise(85_410), Paise(85_410), rs(949)));
    assert!(price.bill.starts_with("INV/"));

    // The owner approves with why; a cashier's approval or an empty why is not enough.
    let cashier_ok = OwnerOverride { owner: cashier.clone(), reason: "Lost bill".into() };
    assert!(matches!(s.post_no_bill_return(&cashier, &cashier_ok, &req(Destination::Available)), Err(StoreError::NeedsApproval(_))));
    let empty = OwnerOverride { owner: owner.clone(), reason: " ".into() };
    assert!(matches!(s.post_no_bill_return(&cashier, &empty, &req(Destination::Available)), Err(StoreError::NeedsApproval(_))));

    let gst = |s: &Store| s.account_balance(acct::OUTPUT_CGST).unwrap() + s.account_balance(acct::OUTPUT_SGST).unwrap();
    let gst_before = gst(&s);
    let stock_before = s.variant(vid).unwrap().on_hand;
    let r = req(Destination::Available);
    let res = s.post_no_bill_return(&cashier, &ok, &r).unwrap();
    assert!(res.number.starts_with("NB/"), "{}", res.number);
    assert_eq!(res.amount, Paise(85_410));
    assert_eq!(s.variant(vid).unwrap().on_hand, stock_before + Qty::ONE);
    assert_eq!(s.account_balance(acct::CUSTOMER_ADVANCES).unwrap(), Paise(-85_410), "credit for the new bill");
    assert_eq!(gst(&s), gst_before, "no GST is taken back without a bill");
    healthy(&s);
    // A retry never makes a second one.
    let again = s.post_no_bill_return(&cashier, &ok, &r).unwrap();
    assert!(again.was_duplicate && again.number == res.number);

    // A damaged piece without a bill is held, with the document in its note.
    let held = s.post_no_bill_return(&cashier, &ok, &req(Destination::Damaged)).unwrap();
    let h = s.held_items().unwrap();
    assert_eq!(h.len(), 1);
    assert!(h[0].note.starts_with(&format!("Returned without a bill {}", held.number)), "{}", h[0].note);
    assert_eq!((h[0].value, h[0].return_number.as_str()), (rs(520), ""));
    healthy(&s);
    let audit: String = s.conn().query_row("SELECT detail FROM audit_events WHERE action = 'sale.no_bill_return' ORDER BY id LIMIT 1", [], |r| r.get(0)).unwrap();
    assert!(audit.contains("Regular customer, lost the bill"), "{audit}");
    let phone: String = s.conn().query_row("SELECT customer_phone FROM no_bill_returns WHERE id = ?1", [res.id], |r| r.get(0)).unwrap();
    assert_eq!(phone, "9845011111");
}
