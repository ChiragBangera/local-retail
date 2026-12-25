//! Price lists (PRD §11.4, §12): none until the owner makes one; a customer on a list gets its
//! share off each goods line at the counter, never below the safe price, never on top of a
//! live sale, with a counter discount still allowed on top; each line keeps its list and
//! amount, the bill takes the list's name as its reason, and a stopped list gives nothing.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::campaigns::{SaleOff, SaleScope, SaleTerms};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::parties::CustomerInput;
use retail_store::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::{Store, StoreError};

mod common;
use common::SignInByPin;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn product(s: &mut Store, owner: &User, item: &str, brand: &str, price: i64, cost: Option<i64>) -> i64 {
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                sub_item: String::new(),
                item: item.into(),
                brand: brand.into(),
                kind: ProductKind::Garment,
                hsn: "620444".into(),
                unit: "PCS".into(),
                variants: vec![VariantInput { size: "M".into(), price: rs(price), mrp: rs(price), ..Default::default() }],
                ..Default::default()
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    if let Some(c) = cost {
        s.post_opening_stock(owner, vid, Qty::units(5), rs(c)).unwrap();
    }
    vid
}

fn cart(s: &Store, customer: Option<i64>, lines: &[(i64, CartDiscount)]) -> Cart {
    Cart {
        lines: lines
            .iter()
            .map(|&(vid, discount)| {
                let v = s.variant(vid).unwrap();
                CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount, rate_override_bps: None }
            })
            .collect(),
        customer: customer.map(|id| CartCustomer { id: Some(id), name: "Ravi Traders".into(), phone: "9876500001".into(), ..Default::default() }),
        ..Default::default()
    }
}

fn sell(s: &mut Store, owner: &User, c: &Cart) -> i64 {
    let total = s.preview_sale(c).unwrap().totals.grand_total;
    s.finalize_sale(owner, c, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: Some(OwnerOverride { owner: owner.clone(), reason: "Test".into() }), tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap()
        .invoice_id
}

fn lines(s: &Store, invoice: i64) -> Vec<(Option<i64>, i64, i64, Option<i64>)> {
    let mut st = s.conn().prepare("SELECT price_list_id, price_list_discount, line_discount, campaign_id FROM sales_lines WHERE invoice_id = ?1 ORDER BY line_no").unwrap();
    st.query_map([invoice], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().collect::<Result<_, _>>().unwrap()
}

#[test]
fn a_customer_on_a_price_list_gets_its_price_safely() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = s.sign_in_pin("1357").unwrap();
    assert!(s.price_lists().unwrap().is_empty(), "a shop starts with no price list");
    let kurti = product(&mut s, &owner, "Kurti", "Biba", 1_000, Some(500));
    let thin = product(&mut s, &owner, "Shirt", "Raymond", 1_000, Some(880));
    let nocost = product(&mut s, &owner, "Vest", "Jockey", 300, None);
    let saree = product(&mut s, &owner, "Saree", "Kanchi", 2_000, Some(1_000));
    let customer = s.save_customer(&owner, None, &CustomerInput { name: "Ravi Traders".into(), phone: "9876500001".into(), ..Default::default() }).unwrap();

    // Only the owner makes a list, with a sensible share off.
    assert!(matches!(s.add_price_list(&cashier, "Wholesale", 1_000), Err(StoreError::NeedsApproval(_))));
    assert!(s.add_price_list(&owner, "Wholesale", 6_000).is_err());
    assert!(s.add_price_list(&owner, "W", 1_000).is_err());
    let wholesale = s.add_price_list(&owner, "Wholesale", 1_000).unwrap();
    assert!(s.add_price_list(&owner, " wholesale ", 500).is_err(), "one name once");
    assert!(s.set_customer_price_list(&cashier, customer, Some(wholesale)).is_err());
    s.set_customer_price_list(&owner, customer, Some(wholesale)).unwrap();
    assert_eq!(s.customer_price_list(customer).unwrap(), Some((wholesale, "Wholesale".into(), true)));
    assert_eq!(s.price_lists().unwrap()[0].customers, 1);

    // A sale on sarees today: that line keeps the sale, not the list.
    s.approve_sale(&owner, &SaleTerms { name: "Saree sale".into(), starts: today(), ends: today() + time::Duration::days(3), off: SaleOff::Percent(2_000), scope: SaleScope::Brand("kanchi".into()), stack: false, review: None, min_pieces: 1, min_spend: retail_domain::Paise::ZERO, plan: Default::default() }).unwrap();

    let c = cart(&s, Some(customer), &[(kurti, CartDiscount::None), (thin, CartDiscount::None), (nocost, CartDiscount::None), (saree, CartDiscount::None), (kurti, CartDiscount::Percent(500))]);
    let notes = s.sales_on_bill(&c).unwrap();
    assert_eq!(notes[0].note, "Wholesale price: ₹900.00 each");
    assert!(notes[1].note.starts_with("No Wholesale price: ₹900.00 is below the safe price"), "{}", notes[1].note);
    assert_eq!(notes[2].note, "No Wholesale price: no cost known to check it");
    assert!(notes[3].applied.is_some() && notes[3].list.is_none(), "the sale line keeps the sale");
    let invoice = sell(&mut s, &owner, &c);
    let got = lines(&s, invoice);
    assert_eq!(got[0], (Some(wholesale), 10_000, 10_000, None));
    assert_eq!((got[1].0, got[2].0), (None, None));
    assert!(got[3].3.is_some() && got[3].0.is_none());
    // A counter discount on top: 5% of the list price.
    assert_eq!(got[4], (Some(wholesale), 10_000, 10_000 + 4_500, None));
    let reason: String = s.conn().query_row("SELECT discount_reason FROM sales_invoices WHERE id = ?1", [invoice], |r| r.get(0)).unwrap();
    assert_eq!(reason, "Saree sale", "a sale names the bill first");

    // A walk-in, or a customer on no list, pays the price.
    let c2 = cart(&s, None, &[(kurti, CartDiscount::None)]);
    let walk_in = sell(&mut s, &owner, &c2);
    assert_eq!(lines(&s, walk_in)[0].0, None);
    // The list alone names the bill's reason.
    let c2 = cart(&s, Some(customer), &[(kurti, CartDiscount::None)]);
    let only = sell(&mut s, &owner, &c2);
    let reason: String = s.conn().query_row("SELECT discount_reason FROM sales_invoices WHERE id = ?1", [only], |r| r.get(0)).unwrap();
    assert_eq!(reason, "Wholesale price list");

    // Stopped: the customer stays on it, with no price off.
    s.edit_price_list(&owner, wholesale, "Wholesale", 1_000, false).unwrap();
    let c2 = cart(&s, Some(customer), &[(kurti, CartDiscount::None)]);
    let stopped = sell(&mut s, &owner, &c2);
    assert_eq!(lines(&s, stopped)[0].0, None);
    assert_eq!(s.customer_price_list(customer).unwrap().map(|l| l.2), Some(false));
    s.set_customer_price_list(&owner, customer, None).unwrap();
    assert_eq!(s.customer_price_list(customer).unwrap(), None);
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}

#[test]
fn editing_a_price_list_bill_does_not_take_the_list_off_twice() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let kurti = product(&mut s, &owner, "Kurti", "Biba", 1_000, Some(500));
    let customer = s.save_customer(&owner, None, &CustomerInput { name: "Ravi Traders".into(), phone: "9876500001".into(), ..Default::default() }).unwrap();
    let wholesale = s.add_price_list(&owner, "Wholesale", 1_000).unwrap();
    s.set_customer_price_list(&owner, customer, Some(wholesale)).unwrap();
    // ₹1,000 less the list's 10%, less ₹20 by hand.
    let c = cart(&s, Some(customer), &[(kurti, CartDiscount::Amount(rs(20).0))]);
    assert_eq!(s.preview_sale(&c).unwrap().totals.grand_total, rs(880));
    let invoice = sell(&mut s, &owner, &c);
    let edit = s.cart_for_edit(invoice).unwrap();
    assert_eq!(edit.lines[0].discount, CartDiscount::Amount(rs(20).0), "only the hand discount is carried");
    assert_eq!(s.preview_sale(&edit).unwrap().totals.grand_total, rs(880), "opened for editing, the bill costs what it did");
}
