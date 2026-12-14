//! Scheduled sales: checked against the safe price before approval, applied at the counter
//! between their days with the sale kept apart on each line, stacking only when allowed,
//! versioned when changed, paused and ended without touching past bills, and returned
//! exactly.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::campaigns::{SaleOff, SaleScope, SaleTerms};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::details::Detail;
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::{Store, StoreError};
use time::Duration;

mod common;
use common::SignInByPin;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn product(s: &mut Store, owner: &User, name: &str, category: &str, kind: ProductKind, hsn: &str, price: i64, cost: Option<i64>) -> i64 {
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                sub_item: String::new(),
                item: name.into(), model: String::new(),
                brand: String::new(),
                department: String::new(),
                category: category.into(),
                kind,
                hsn: hsn.into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![],
                variants: vec![VariantInput { size: "M".into(), price: rs(price), mrp: rs(price), ..Default::default() }],
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    if let Some(c) = cost {
        s.post_opening_stock(owner, vid, Qty::units(5), rs(c)).unwrap();
    }
    vid
}

fn cart(s: &Store, vid: i64, discount: CartDiscount, bill_discount: i64) -> Cart {
    let v = s.variant(vid).unwrap();
    Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount, rate_override_bps: None }],
        bill_discount,
        ..Default::default()
    }
}

fn sell(s: &mut Store, owner: &User, c: &Cart) -> i64 {
    let total = s.preview_sale(c).unwrap().totals.grand_total;
    s.finalize_sale(owner, c, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: Some(OwnerOverride { owner: owner.clone(), reason: "Test".into() }), tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap()
        .invoice_id
}

fn line_sale(s: &Store, invoice: i64) -> (Option<i64>, Option<i64>, i64) {
    s.conn().query_row("SELECT campaign_id, campaign_version, campaign_discount FROM sales_lines WHERE invoice_id = ?1", [invoice], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap()
}

fn terms(name: &str, off: SaleOff, scope: SaleScope, stack: bool) -> SaleTerms {
    SaleTerms { name: name.into(), starts: today(), ends: today() + Duration::days(5), off, scope, stack, review: None, min_pieces: 1, min_spend: retail_domain::Paise::ZERO, plan: Default::default() }
}

#[test]
fn scheduled_sales_apply_safely_and_keep_their_place_on_each_line() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.add_detail_value(&owner, Detail::Category, "Silk").unwrap();
    s.add_detail_value(&owner, Detail::Category, "Kurtis").unwrap();
    let saree = product(&mut s, &owner, "Silk Saree", "Silk", ProductKind::Saree, "5007", 5_000, Some(3_000));
    let kurti = product(&mut s, &owner, "Kurti", "Kurtis", ProductKind::Garment, "620444", 1_000, Some(900));
    let _tee = product(&mut s, &owner, "Tee", "Kurtis", ProductKind::Garment, "610910", 500, None);

    // Checks before approval.
    let silk = terms("Silk festival", SaleOff::Percent(2_000), SaleScope::Category("silk".into()), false);
    s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = s.sign_in_pin("1357").unwrap();
    assert!(matches!(s.approve_sale(&cashier, &silk), Err(StoreError::NeedsApproval(_))));
    assert!(s.approve_sale(&owner, &SaleTerms { name: " ".into(), ..silk.clone() }).is_err());
    assert!(s.approve_sale(&owner, &SaleTerms { ends: today() - Duration::days(1), ..silk.clone() }).is_err());
    assert!(s.approve_sale(&owner, &SaleTerms { off: SaleOff::Percent(9_500), ..silk.clone() }).is_err());
    assert!(s.approve_sale(&owner, &SaleTerms { scope: SaleScope::Category("Lehengas".into()), ..silk.clone() }).is_err());
    let check = s.check_sale(&silk).unwrap();
    assert_eq!((check.variants, check.pieces, check.listed, check.off_if_all_sold), (1, Qty::units(5), rs(25_000), rs(5_000)));
    assert!(check.below_safe.is_empty() && check.no_cost.is_empty());
    let k = s.check_sale(&terms("Kurti days", SaleOff::Percent(2_000), SaleScope::Category("Kurtis".into()), false)).unwrap();
    assert_eq!((k.below_safe.len(), k.no_cost, k.pieces), (1, vec!["Tee · M".to_string()], Qty::ZERO));
    assert_eq!(k.below_safe[0].2, rs(800), "kurti at ₹800 is below its safe price");

    // Approved: 20% off the saree at the counter, named on the bill, kept apart on the line.
    let silk_id = s.approve_sale(&owner, &silk).unwrap();
    let c = s.sale_campaign(silk_id).unwrap();
    assert_eq!(c.words, format!("20% off Silk, {} to {}; no other discount on these items", retail_store::clock::display_date(today()), retail_store::clock::display_date(today() + Duration::days(5))));
    let plain = cart(&s, saree, CartDiscount::None, 0);
    assert_eq!(s.preview_sale(&plain).unwrap().totals.grand_total, rs(4_000));
    let notes = s.sales_on_bill(&plain).unwrap();
    assert_eq!(notes[0].note, "Silk festival: 20% off");
    let inv = sell(&mut s, &owner, &plain);
    assert_eq!(line_sale(&s, inv), (Some(silk_id), Some(1), rs(1_000).0));
    let doc = s.invoice(inv).unwrap();
    assert_eq!(doc.lines[0].description, "Silk Saree · M (Silk festival)");
    assert_eq!(doc.total, rs(4_000));
    let reason: String = s.conn().query_row("SELECT discount_reason FROM sales_invoices WHERE id = ?1", [inv], |r| r.get(0)).unwrap();
    assert_eq!(reason, "Silk festival");

    // No stacking: a counter discount or a bill discount keeps the sale off the line.
    let manual = cart(&s, saree, CartDiscount::Percent(1_000), 0);
    assert_eq!(s.sales_on_bill(&manual).unwrap()[0].note, "Not in the Silk festival: this line has a counter discount");
    assert_eq!(s.preview_sale(&manual).unwrap().totals.grand_total, rs(4_500));
    assert!(s.sales_on_bill(&cart(&s, saree, CartDiscount::None, rs(100).0)).unwrap()[0].note.ends_with("the bill has a discount"));

    // Changed to allow counter discounts: version 2, and ₹100 more on top is kept apart.
    assert_eq!(s.change_sale(&owner, silk_id, &SaleTerms { stack: true, ..silk.clone() }).unwrap(), 2);
    let on_top = cart(&s, saree, CartDiscount::Amount(rs(100).0), 0);
    assert_eq!(s.preview_sale(&on_top).unwrap().totals.grand_total, rs(3_900));
    let inv2 = sell(&mut s, &owner, &on_top);
    assert_eq!(line_sale(&s, inv2), (Some(silk_id), Some(2), rs(1_000).0));
    assert_eq!(line_sale(&s, inv).1, Some(1), "the first bill keeps version 1");

    // Two sales match: the one giving more off wins; the kurti stays out of the shop-wide
    // sale as ₹500 off would be below its safe price.
    let all = s.approve_sale(&owner, &terms("Shop week", SaleOff::Amount(rs(500)), SaleScope::All, false)).unwrap();
    assert_eq!(s.sales_on_bill(&plain).unwrap()[0].applied.as_ref().map(|a| a.campaign_id), Some(silk_id));
    let k = s.sales_on_bill(&cart(&s, kurti, CartDiscount::None, 0)).unwrap();
    assert!(k[0].applied.is_none() && k[0].note.starts_with("Not in the Shop week: ₹500.00 is below the safe price"), "{}", k[0].note);
    s.end_sale(&owner, all).unwrap();

    // Paused, it stops at once; started again, it applies; a later sale waits for its day.
    s.pause_sale(&owner, silk_id, true).unwrap();
    assert!(s.sales_on_bill(&plain).unwrap()[0].applied.is_none());
    s.pause_sale(&owner, silk_id, false).unwrap();
    assert!(s.sales_on_bill(&plain).unwrap()[0].applied.is_some());
    s.end_sale(&owner, silk_id).unwrap();
    assert_eq!(s.preview_sale(&plain).unwrap().totals.grand_total, rs(5_000));
    s.approve_sale(&owner, &SaleTerms { starts: today() + Duration::days(2), ..silk.clone() }).unwrap();
    assert_eq!(s.preview_sale(&plain).unwrap().totals.grand_total, rs(5_000), "a sale starting later is not on yet");

    // A return gives back exactly what was paid; results count it.
    let line = s.return_info(inv).unwrap().lines[0].line_id;
    let r = s.post_return(&owner, &ReturnRequest { invoice_id: inv, lines: vec![(line, Qty::ONE)], reason: "Changed mind".into(), destination: Destination::Available, settlement: Settlement::Refund(PaymentMode::Cash), client_key: new_client_key(), late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new() }).unwrap();
    assert_eq!(r.amount, rs(4_000));
    let res = s.sale_results(silk_id).unwrap();
    assert_eq!((res.bills, res.pieces, res.sale_off, res.returned), (2, Qty::units(2), rs(2_000), Qty::ONE));
    assert!(res.profit() > Paise::ZERO);

    // Made again after a cancel, the sale's part is left off (today's sales apply instead).
    s.cancel_bill(&owner, inv2, &OwnerOverride { owner: owner.clone(), reason: "Wrong item".into() }).unwrap();
    let again = s.cart_from_cancelled_bill(inv2).unwrap();
    assert_eq!(again.lines[0].discount, CartDiscount::Amount(rs(100).0));
    assert_eq!(again.lines[0].description, "Silk Saree · M");
    assert!(s.books_balance().unwrap());
    let events: i64 = s.conn().query_row("SELECT COUNT(*) FROM audit_events WHERE action LIKE 'sale_campaign.%'", [], |r| r.get(0)).unwrap();
    assert_eq!(events, 8);
}

#[test]
fn a_multi_buy_sale_needs_enough_of_its_pieces_on_the_bill() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.add_detail_value(&owner, Detail::Category, "Kurtis").unwrap();
    let kurti = product(&mut s, &owner, "Kurti", "Kurtis", ProductKind::Garment, "620444", 1_000, Some(500));
    let other = product(&mut s, &owner, "Top", "Kurtis", ProductKind::Garment, "620444", 800, Some(400));
    let three = SaleTerms { min_pieces: 3, ..terms("Kurti festival", SaleOff::Percent(1_000), SaleScope::Category("kurtis".into()), false) };
    assert!(s.approve_sale(&owner, &SaleTerms { min_pieces: 0, ..three.clone() }).is_err());
    assert!(s.approve_sale(&owner, &SaleTerms { min_pieces: 21, ..three.clone() }).is_err());
    let id = s.approve_sale(&owner, &three).unwrap();
    assert!(s.sale_campaign(id).unwrap().words.contains("when buying 3 or more"), "{}", s.sale_campaign(id).unwrap().words);
    assert_eq!(s.sale_campaign(id).unwrap().terms.min_pieces, 3);

    // Two pieces: not yet, and the counter says how many more.
    let mut two = cart(&s, kurti, CartDiscount::None, 0);
    two.lines[0].qty = Qty::units(2).0;
    let notes = s.sales_on_bill(&two).unwrap();
    assert!(notes[0].applied.is_none());
    assert_eq!(notes[0].note, "Kurti festival: buy 3 or more for 10% off (2 on this bill)");
    // A third piece of another item in the same category makes three: both lines get it.
    let mut three_pieces = two.clone();
    three_pieces.lines.push(cart(&s, other, CartDiscount::None, 0).lines.remove(0));
    let notes = s.sales_on_bill(&three_pieces).unwrap();
    assert!(notes.iter().all(|n| n.applied.is_some()), "{notes:?}");
    let bill = sell(&mut s, &owner, &three_pieces);
    assert_eq!(line_sale(&s, bill).0, Some(id));
    assert!(s.books_balance().unwrap());
}

#[test]
fn buy_two_get_one_free_gives_the_cheapest_piece_spread_over_the_offer() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.add_detail_value(&owner, Detail::Category, "Vests").unwrap();
    let vest = product(&mut s, &owner, "Vest", "Vests", ProductKind::Garment, "610910", 300, Some(100));
    let brief = product(&mut s, &owner, "Brief", "Vests", ProductKind::Garment, "610910", 150, Some(50));
    let b2g1 = SaleTerms { min_pieces: 3, ..terms("Buy 2 get 1", SaleOff::Free(1), SaleScope::Category("vests".into()), false) };
    assert!(s.approve_sale(&owner, &SaleTerms { min_pieces: 1, ..b2g1.clone() }).is_err(), "needs pieces to buy as well as free");
    let id = s.approve_sale(&owner, &b2g1).unwrap();
    let words = s.sale_campaign(id).unwrap().words;
    assert!(words.starts_with("Buy 2 get 1 free on Vests (the cheapest free)"), "{words}");
    assert_eq!(s.sale_campaign(id).unwrap().terms.off, SaleOff::Free(1));

    // Two pieces: not yet.
    let mut two = cart(&s, vest, CartDiscount::None, 0);
    two.lines[0].qty = Qty::units(2).0;
    assert_eq!(s.sales_on_bill(&two).unwrap()[0].note, "Buy 2 get 1: buy 2 get 1 free (2 on this bill)");
    // Two vests and a brief: the brief (₹150) is free, spread over ₹750 as 20% off each.
    let mut three = two.clone();
    three.lines.push(cart(&s, brief, CartDiscount::None, 0).lines.remove(0));
    let notes = s.sales_on_bill(&three).unwrap();
    assert_eq!(notes[0].note, "Buy 2 get 1: buy 2 get 1 free");
    let off: Vec<Paise> = notes.iter().map(|n| n.applied.as_ref().unwrap().amount).collect();
    assert_eq!(off, [rs(120), rs(30)]);
    assert_eq!(off.iter().copied().sum::<Paise>(), rs(150), "exactly the cheapest piece");
    let bill = sell(&mut s, &owner, &three);
    assert_eq!(line_sale(&s, bill).0, Some(id));
    assert!(s.books_balance().unwrap());
}

#[test]
fn buy_get_free_is_checked_against_the_safe_price_for_the_worst_basket() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.add_detail_value(&owner, Detail::Category, "Shirts").unwrap();
    // A third off ₹1,000 is ₹666.67, below the safe price of a ₹650 cost.
    product(&mut s, &owner, "Shirt", "Shirts", ProductKind::Garment, "620520", 1_000, Some(650));
    let b2g1 = SaleTerms { min_pieces: 3, ..terms("Shirt offer", SaleOff::Free(1), SaleScope::Category("shirts".into()), false) };
    let check = s.check_sale(&b2g1).unwrap();
    assert_eq!(check.below_safe.len(), 1, "{check:?}");
}

#[test]
fn a_spend_threshold_sale_needs_the_bill_to_reach_its_amount() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.add_detail_value(&owner, Detail::Category, "Sarees").unwrap();
    let saree = product(&mut s, &owner, "Saree", "Sarees", ProductKind::Saree, "5007", 2_000, Some(1_000));
    let t = SaleTerms { min_spend: rs(3_000), ..terms("Big bill offer", SaleOff::Percent(500), SaleScope::All, false) };
    assert!(s.approve_sale(&owner, &SaleTerms { min_spend: Paise(-1), ..t.clone() }).is_err());
    let id = s.approve_sale(&owner, &t).unwrap();
    assert!(s.sale_campaign(id).unwrap().words.contains("when the bill has ₹3,000 or more of it"), "{}", s.sale_campaign(id).unwrap().words);
    let one = cart(&s, saree, CartDiscount::None, 0);
    assert_eq!(s.sales_on_bill(&one).unwrap()[0].note, "Big bill offer: on bills with ₹3,000 or more of it (₹1,000.00 more)");
    let mut two = one.clone();
    two.lines[0].qty = Qty::units(2).0;
    let notes = s.sales_on_bill(&two).unwrap();
    assert_eq!(notes[0].applied.as_ref().map(|a| a.amount), Some(rs(200)));
    assert_eq!(s.sale_campaign(id).unwrap().terms.min_spend, rs(3_000));
}

#[test]
fn a_sale_that_is_over_is_reviewed_item_by_item_and_the_owner_makes_a_call() {
    use retail_store::campaigns::SaleVerdict;
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.add_detail_value(&owner, Detail::Category, "Kurtis").unwrap();
    let kurti = product(&mut s, &owner, "Kurti", "Kurtis", ProductKind::Garment, "620444", 1_000, Some(500));
    product(&mut s, &owner, "Top", "Kurtis", ProductKind::Garment, "620444", 800, Some(400));
    let id = s.approve_sale(&owner, &terms("Kurti week", SaleOff::Percent(1_000), SaleScope::Category("kurtis".into()), false)).unwrap();
    let mut c = cart(&s, kurti, CartDiscount::None, 0);
    c.lines[0].qty = Qty::units(2).0;
    sell(&mut s, &owner, &c);
    assert!(s.record_sale_verdict(&owner, id, SaleVerdict::Repeat, "").is_err(), "not while it is on");
    s.end_sale(&owner, id).unwrap();
    let r = s.sale_review(id).unwrap();
    assert_eq!(r.items.len(), 1, "only what sold, for a sale on a category");
    assert_eq!((r.items[0].sold, r.items[0].left), (Qty::units(2), Qty::units(3)));
    assert_eq!(r.results.pieces, Qty::units(2));
    assert_eq!(r.verdict, None);
    s.record_sale_verdict(&owner, id, SaleVerdict::Change, "  Try 15% next Diwali ").unwrap();
    let r = s.sale_review(id).unwrap();
    assert_eq!((r.verdict, r.note.as_str()), (Some(SaleVerdict::Change), "Try 15% next Diwali"));
}
