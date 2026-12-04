//! What a return or an exchange does to the money, as the owner asked (2026-11-26): a shop
//! under Composition that takes no returns, exchange within 7 days. The bill itself never
//! changes; a credit note is made against it, and every figure (sales, profit, takings, the
//! drawer, stock, and the 1% the shop pays each quarter) counts the bill less the credit note.

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::returns::{CLAIM_KINDS, Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};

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

fn sell(s: &mut Store, owner: &User, vid: i64, credit: Paise) -> (i64, Paise) {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }],
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let pay = total - credit;
    let sale = s
        .finalize_sale(owner, &cart, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, pay)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: credit })
        .unwrap();
    (sale.invoice_id, total)
}

fn back(s: &Store, invoice: i64, settlement: Settlement) -> ReturnRequest {
    let line = s.return_info(invoice).unwrap().lines[0].line_id;
    ReturnRequest { invoice_id: invoice, lines: vec![(line, Qty::ONE)], reason: "Size does not fit".into(), destination: Destination::Available, settlement, client_key: new_client_key(), late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new() }
}

#[test]
fn a_return_and_an_exchange_add_up_everywhere() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, composition: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.set_return_policy(&owner, 0, 7).unwrap();
    let shirt = product(&mut s, &owner, "Shirt", 1_000);
    let pant = product(&mut s, &owner, "Pant", 1_500);
    let quarter = |s: &Store| s.composition_quarter(today()).unwrap().turnover;

    // 1. A shirt sold for ₹1,000 cash.
    let (bill, total) = sell(&mut s, &owner, shirt, Paise::ZERO);
    assert_eq!(total, rs(1_000));
    assert_eq!(quarter(&s), rs(1_000));

    // 2. Sold with no returns: a plain refund needs the owner, as a claim ...
    let plain = s.post_return(&owner, &back(&s, bill, Settlement::Refund(PaymentMode::Cash)));
    assert!(plain.unwrap_err().to_string().contains("claim"));
    // ... which the owner gives as goodwill (no defect), saying why.
    let mut goodwill = back(&s, bill, Settlement::Refund(PaymentMode::Cash));
    goodwill.claim = CLAIM_KINDS[2].into();
    goodwill.late_override = Some(OwnerOverride { owner: owner.clone(), reason: "Regular customer, wrong size, unworn".into() });
    let note = s.post_return(&owner, &goodwill).unwrap();
    assert_eq!(note.amount, rs(1_000));

    // The bill never changes: still final, still ₹1,000, with the credit note against it.
    let inv = s.invoice(bill).unwrap();
    assert_eq!((inv.status.as_str(), inv.total), ("final", rs(1_000)));
    // The shirt is back on the shelf; the drawer gave the ₹1,000 back.
    assert_eq!(s.variant(shirt).unwrap().on_hand, Qty::units(5));
    assert_eq!(s.account_balance(acct::CASH).unwrap(), Paise::ZERO);
    let day = s.today_summary().unwrap();
    assert_eq!(day.cash, Paise::ZERO, "takings: ₹1,000 in, ₹1,000 back");
    // Profit and the 1% Composition tax count the bill less the credit note: nothing sold.
    let pl = s.profit_and_loss(today(), today()).unwrap();
    assert_eq!(pl.total_income, Paise::ZERO, "{pl:?}");
    assert_eq!(pl.profit, Paise::ZERO, "the shirt's cost came back with it");
    assert_eq!(quarter(&s), Paise::ZERO, "no tax on a sale that was returned");
    // The day shows the bill and the return, and sales net of it.
    assert_eq!((day.sales_total, day.returns_total, day.net_sales()), (rs(1_000), rs(1_000), Paise::ZERO));
    healthy(&s);

    // 3. An exchange: a ₹1,000 shirt sold, brought back within 7 days for a ₹1,500 pant.
    let (bill2, _) = sell(&mut s, &owner, shirt, Paise::ZERO);
    let credit = s.post_return(&owner, &back(&s, bill2, Settlement::ExchangeCredit)).unwrap();
    assert_eq!(credit.amount, rs(1_000));
    let (_, pant_total) = sell(&mut s, &owner, pant, credit.amount);
    assert_eq!(pant_total, rs(1_500));
    // Both bills stay as they were; the customer paid ₹500 more.
    assert_eq!(s.invoice(bill2).unwrap().total, rs(1_000));
    assert_eq!(s.account_balance(acct::CASH).unwrap(), rs(1_500), "₹1,000 for the shirt, then ₹500 more");
    assert_eq!(s.account_balance(acct::CUSTOMER_ADVANCES).unwrap(), Paise::ZERO, "the credit is used up");
    assert_eq!((s.variant(shirt).unwrap().on_hand, s.variant(pant).unwrap().on_hand), (Qty::units(5), Qty::units(4)));
    // Sales net: ₹1,000 + ₹1,000 + ₹1,500 on bills, less ₹2,000 back = ₹1,500, the pant.
    let pl = s.profit_and_loss(today(), today()).unwrap();
    assert_eq!(pl.total_income, rs(1_500));
    assert_eq!(pl.profit, Paise(71_250), "the pant cost ₹750 and its 5% GST, which a Composition shop cannot claim");
    assert_eq!(quarter(&s), rs(1_500), "the 1% is on ₹1,500");
    let day = s.today_summary().unwrap();
    assert_eq!((day.sales_total, day.returns_total, day.net_sales()), (rs(3_500), rs(2_000), rs(1_500)));
    healthy(&s);
}
