//! Comparing offers before approving a sale (Promotion PRD §6 step 6, §9.5, §16): two or three
//! offers side by side from today's stock, prices, costs, and the last 90 days' sales, with the
//! guesses said to be guesses.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::campaigns::{SaleOff, SaleScope, SaleTerms};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use time::Duration;

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn product(s: &mut Store, owner: &User, item: &str, price: i64, cost: i64, stock: i64) -> i64 {
    let pid = s
        .create_product_listed(owner, &ProductInput { sub_item: String::new(), item: item.into(), kind: ProductKind::Garment, hsn: "620520".into(), unit: "PCS".into(), variants: vec![VariantInput { size: "M".into(), price: rs(price), mrp: rs(price), ..Default::default() }], ..Default::default() })
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    s.post_opening_stock(owner, vid, Qty::units(stock), rs(cost)).unwrap();
    vid
}

fn sell(s: &mut Store, owner: &User, vid: i64) {
    let v = s.variant(vid).unwrap();
    let c = Cart { lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }], ..Default::default() };
    let total = s.preview_sale(&c).unwrap().totals.grand_total;
    s.finalize_sale(owner, &c, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: Some(OwnerOverride { owner: owner.clone(), reason: "Test".into() }), tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap();
}

fn sale(off: SaleOff, scope: SaleScope) -> SaleTerms {
    SaleTerms { name: "Week sale".into(), starts: today(), ends: today() + Duration::days(9), off, scope, stack: false, review: None, min_pieces: 1, min_spend: Paise::ZERO, plan: Default::default() }
}

fn shop() -> (Store, User, i64) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let shirt = product(&mut s, &owner, "Shirt", 1_000, 500, 30);
    // 9 shirts sold in the last 90 days: one every ten days.
    for _ in 0..9 {
        sell(&mut s, &owner, shirt);
    }
    (s, owner, shirt)
}

#[test]
fn offers_are_compared_side_by_side_from_the_shops_own_numbers() {
    let (mut s, owner, _) = shop();
    // A shirt that would go below its safe price at 20% off, and one that never sold.
    s.add_detail_value(&owner, retail_store::details::Detail::Item, "Kurta").unwrap();
    product(&mut s, &owner, "Kurta", 1_000, 850, 4);
    let w = s.what_if(&sale(SaleOff::Percent(2_000), SaleScope::All), 5_000).unwrap();
    assert_eq!(w.days, 10);
    assert_eq!(w.unsold, 1, "the kurta never sold");
    // The usual pace over ten days: 9 in 90 days is 1 piece, ₹452.38 profit at full price.
    assert_eq!(w.normal_pieces, Qty::ONE);
    assert_eq!(w.normal_profit, Paise(45_238));
    let words: Vec<&str> = w.scenarios.iter().map(|x| x.words.as_str()).collect();
    assert_eq!(words.len(), 3, "{words:?}");
    assert_eq!(words[0], "10% off", "lightest first: {words:?}");
    assert_eq!(words[1], "20% off");
    let typed = w.scenarios.iter().find(|x| x.typed).unwrap();
    assert_eq!(typed.words, "20% off");
    assert_eq!((typed.in_sale, typed.left_out), (1, 1), "the kurta is below its safe price at 20%");
    assert_eq!(typed.pieces, Qty::units(21));
    assert_eq!((typed.usual_price, typed.usual_sale_price), (rs(1_000), rs(800)));
    // Before GST: ₹761.90 a shirt in the sale, ₹952.38 at full price, on a ₹500 cost.
    assert_eq!(typed.margin_bps, Some(3_437));
    assert_eq!(typed.normal_margin_bps, Some(4_750));
    // ₹452.38 / ₹261.90 profit a piece: 1.73 times the pieces for the same profit.
    assert_eq!(typed.volume_x100, Some(173));
    // Usual pace, up 50%, up 100%.
    let p: Vec<Qty> = typed.outcomes.iter().map(|o| o.pieces).collect();
    assert_eq!(p, [Qty(1_000), Qty(1_500), Qty(2_000)]);
    assert_eq!(typed.outcomes[1].left, Qty(19_500));
    assert_eq!(typed.outcomes[1].off, rs(300));
    assert_eq!(typed.outcomes[1].profit, Paise(39_285));
    // The deepest that keeps every piece safe is offered when the typed one leaves some out:
    // the kurta (₹850 cost) is safe only at 5% off or less, so nothing is deeper for both.
    let deeper = &w.scenarios[2];
    assert!(deeper.usual_sale_price < rs(800), "{:?}", deeper.words);
}

#[test]
fn buy_x_get_y_compares_buying_one_fewer_and_one_more() {
    let (s, _, _) = shop();
    let mut t = sale(SaleOff::Free(1), SaleScope::All);
    t.min_pieces = 3;
    let w = s.what_if(&t, 5_000).unwrap();
    let words: Vec<&str> = w.scenarios.iter().map(|x| x.words.as_str()).collect();
    assert_eq!(words, ["buy 3 get 1 free", "buy 2 get 1 free", "buy 1 get 1 free"]);
}

#[test]
fn combos_and_clearance_have_their_own_planners_and_bills_give_the_usual_bill() {
    let (s, _, shirt) = shop();
    let items = SaleScope::Items(vec![retail_store::campaigns::SaleItem { variant_id: shirt, off_bps: 2_000 }]);
    assert!(s.what_if(&sale(SaleOff::Percent(2_000), items), 5_000).unwrap().scenarios.is_empty());
    let parts = SaleScope::Combo(vec![retail_store::combos::ComboPart::of(retail_store::combos::PartKind::Item, "Shirt")]);
    assert!(s.what_if(&sale(SaleOff::Combo(rs(900)), parts), 5_000).unwrap().scenarios.is_empty());
    assert_eq!(s.usual_bill().unwrap(), rs(1_000));
}
