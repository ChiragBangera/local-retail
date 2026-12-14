//! Combos (Promotion PRD §5.3): the planner's advice from what pieces cost and sell for, a
//! combo approved as a sale, the counter giving the combo price only for complete sets that
//! save the customer money and keep the safe price, and ideas from the shop's own bills.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::campaigns::{SaleOff, SaleScope, SaleTerms};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::combos::{ComboPart, PartKind};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use time::Duration;

mod common;
use common::SignInByPin;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

/// An item with sizes at `prices`, each with five pieces at `cost`.
fn item(s: &mut Store, owner: &User, item: &str, prices: &[(&str, i64)], cost: i64) -> Vec<i64> {
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                sub_item: String::new(),
                item: item.into(),
                kind: ProductKind::Garment,
                hsn: "620444".into(),
                unit: "PCS".into(),
                variants: prices.iter().map(|(size, p)| VariantInput { size: (*size).into(), price: rs(*p), mrp: rs(*p), ..Default::default() }).collect(),
                ..Default::default()
            },
        )
        .unwrap();
    let ids: Vec<i64> = s.product_variants(pid).unwrap().iter().map(|v| v.variant_id).collect();
    for id in &ids {
        s.post_opening_stock(owner, *id, Qty::units(5), rs(cost)).unwrap();
    }
    ids
}

fn line(s: &Store, vid: i64, n: i64) -> CartLine {
    let v = s.variant(vid).unwrap();
    CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(n).0, discount: CartDiscount::None, rate_override_bps: None }
}

fn sell(s: &mut Store, owner: &User, c: &Cart) -> i64 {
    let total = s.preview_sale(c).unwrap().totals.grand_total;
    s.finalize_sale(owner, c, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: Some(OwnerOverride { owner: owner.clone(), reason: "Test".into() }), tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap()
        .invoice_id
}

fn parts(a: &str, b: &str) -> Vec<ComboPart> {
    vec![ComboPart::of(PartKind::Item, a), ComboPart::of(PartKind::Item, b)]
}

fn shop() -> (Store, User, Vec<i64>, Vec<i64>) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let kurtis = item(&mut s, &owner, "Kurti", &[("M", 900), ("L", 1_000), ("XL", 1_100)], 500);
    let leggings = item(&mut s, &owner, "Legging", &[("M", 350), ("L", 400)], 150);
    (s, owner, kurtis, leggings)
}

#[test]
fn the_planner_says_what_a_combo_normally_costs_what_is_safe_and_what_makes_sense() {
    let (s, _, _, _) = shop();
    let p = parts("Kurti", "Legging");
    let at0 = s.combo_check(&p, Paise::ZERO).unwrap();
    assert_eq!((at0.normal_low, at0.normal_usual, at0.normal_high), (rs(1_250), rs(1_400), rs(1_500)));
    assert_eq!(at0.parts[0].cost_high, rs(500));
    assert_eq!(at0.sets_in_stock, 10);
    // Safe: (500 + 150) cost plus 10% margin, 5% GST: 583.33 and 175.00 a piece, about ₹758.
    assert!(at0.safe_any > rs(750) && at0.safe_any < rs(770), "{:?}", at0.safe_any);
    // Suggested: a tenth off the usual ₹1,400 is ₹1,260, but 5% off the cheapest pair
    // (₹1,250) is ₹1,187.50, so every choice saves: ₹1,179.
    assert_eq!(at0.suggested, rs(1_179));
    let good = s.combo_check(&p, rs(1_199)).unwrap();
    assert!(good.can_approve() && good.advice[0].0 == "success", "{:?}", good.advice);
    assert_eq!((good.save_low, good.save_high), (rs(51), rs(301)));
    assert!(good.margin_low_bps.unwrap() > 3_000);
    // Saves nothing on the cheapest pair; not a deal at all at the dearest.
    let none = s.combo_check(&p, rs(1_300)).unwrap();
    assert!(none.advice.iter().any(|(k, w)| k == "warning" && w.contains("saves nothing")), "{:?}", none.advice);
    assert!(!s.combo_check(&p, rs(1_500)).unwrap().can_approve());
    // Too low: below the safe price of the usual pieces.
    let low = s.combo_check(&p, rs(700)).unwrap();
    assert!(!low.can_approve() && low.advice.iter().any(|(_, w)| w.contains("below the safe price")), "{:?}", low.advice);
}

#[test]
fn the_counter_gives_the_combo_price_for_each_complete_set() {
    let (mut s, owner, kurtis, leggings) = shop();
    let terms = SaleTerms {
        name: "Kurti + Legging ₹1,199".into(),
        starts: today(),
        ends: today() + Duration::days(10),
        off: SaleOff::Combo(rs(1_199)),
        scope: SaleScope::Combo(parts("Kurti", "Legging")),
        stack: false,
        review: None,
        min_pieces: 1,
        min_spend: Paise::ZERO,
        plan: Default::default(),
    };
    assert!(s.approve_sale(&owner, &SaleTerms { scope: SaleScope::Combo(parts("Kurti", "Lehenga")), ..terms.clone() }).is_err(), "parts come from the lists");
    let id = s.approve_sale(&owner, &terms).unwrap();
    assert!(s.sale_campaign(id).unwrap().words.starts_with("Kurti + Legging for ₹1,199 (one of each)"), "{}", s.sale_campaign(id).unwrap().words);

    // A kurti alone: the counter says what to add.
    let alone = Cart { lines: vec![line(&s, kurtis[1], 1)], ..Default::default() };
    assert_eq!(s.sales_on_bill(&alone).unwrap()[0].note, "Kurti + Legging ₹1,199: add Legging for the combo price");
    // Kurti L (₹1,000) and Legging L (₹400): ₹201 off, spread 1,000 : 400.
    let pair = Cart { lines: vec![line(&s, kurtis[1], 1), line(&s, leggings[1], 1)], ..Default::default() };
    let notes = s.sales_on_bill(&pair).unwrap();
    let off: Vec<Paise> = notes.iter().map(|n| n.applied.as_ref().map(|a| a.amount).unwrap_or_default()).collect();
    assert_eq!(off, [Paise(14_357), Paise(5_743)]);
    assert_eq!(notes[0].note, "Kurti + Legging ₹1,199: combo price");
    assert_eq!(s.preview_sale(&pair).unwrap().totals.grand_total, rs(1_199));
    // Two kurtis, one legging: one set, with the dearer kurti in it.
    let more = Cart { lines: vec![line(&s, kurtis[0], 1), line(&s, kurtis[2], 1), line(&s, leggings[0], 1)], ..Default::default() };
    let notes = s.sales_on_bill(&more).unwrap();
    assert!(notes[0].applied.is_none() && notes[1].applied.is_some() && notes[2].applied.is_some(), "{notes:?}");
    assert_eq!(s.preview_sale(&more).unwrap().totals.grand_total, rs(900 + 1_199));
    // Two sets.
    let two = Cart { lines: vec![line(&s, kurtis[1], 2), line(&s, leggings[1], 2)], ..Default::default() };
    assert_eq!(s.preview_sale(&two).unwrap().totals.grand_total, rs(2_398));
    let bill = sell(&mut s, &owner, &two);
    let n: i64 = s.conn().query_row("SELECT COUNT(*) FROM sales_lines WHERE invoice_id = ?1 AND campaign_id = ?2", [bill, id], |r| r.get(0)).unwrap();
    assert_eq!(n, 2);
    assert!(s.books_balance().unwrap());
}

#[test]
fn a_combo_is_left_off_a_bill_where_it_saves_nothing_or_goes_below_the_safe_price() {
    let (mut s, owner, kurtis, leggings) = shop();
    let at = |price: i64| SaleTerms {
        name: format!("Combo {price}"),
        starts: today(),
        ends: today() + Duration::days(10),
        off: SaleOff::Combo(rs(price)),
        scope: SaleScope::Combo(parts("Kurti", "Legging")),
        stack: false,
        review: None,
        min_pieces: 1,
        min_spend: Paise::ZERO,
        plan: Default::default(),
    };
    let dear = s.approve_sale(&owner, &at(1_300)).unwrap();
    let cheap_pair = Cart { lines: vec![line(&s, kurtis[0], 1), line(&s, leggings[0], 1)], ..Default::default() };
    assert_eq!(s.sales_on_bill(&cheap_pair).unwrap()[0].note, "Combo 1300: no saving on these pieces (₹1,250.00 bought separately)");
    s.end_sale(&owner, dear).unwrap();
    s.approve_sale(&owner, &at(600)).unwrap();
    let note = s.sales_on_bill(&cheap_pair).unwrap()[0].note.clone();
    assert!(note.starts_with("Not in the Combo 600: ₹600.00 is below the safe price"), "{note}");
}

#[test]
fn ideas_come_from_items_bought_together() {
    let (mut s, owner, kurtis, leggings) = shop();
    for _ in 0..2 {
        let c = Cart { lines: vec![line(&s, kurtis[1], 1), line(&s, leggings[1], 1)], ..Default::default() };
        sell(&mut s, &owner, &c);
    }
    let ideas = s.combo_ideas().unwrap();
    assert!(ideas.iter().any(|i| i.why == "Bought together on 2 bills in the last year" && i.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>() == ["Kurti", "Legging"]), "{ideas:?}");
}

fn combo(name: &str, parts: Vec<ComboPart>, price: i64) -> SaleTerms {
    SaleTerms {
        name: name.into(),
        starts: today(),
        ends: today() + Duration::days(10),
        off: SaleOff::Combo(rs(price)),
        scope: SaleScope::Combo(parts),
        stack: false,
        review: None,
        min_pieces: 1,
        min_spend: Paise::ZERO,
        plan: Default::default(),
    }
}

/// Promotion PRD §5.5: a curated set is chosen sizes of one product per part, with the owner's
/// notes; only those sizes make a set at the counter.
#[test]
fn a_set_takes_only_the_sizes_the_owner_chose() {
    let (mut s, owner, kurtis, leggings) = shop();
    let kurti_name = s.variant(kurtis[0]).unwrap().product_name;
    let legging_name = s.variant(leggings[0]).unwrap().product_name;
    // Kurti in M and L only, any legging.
    let set = vec![ComboPart { kind: PartKind::Pieces, name: format!("{kurti_name} (M, L)"), pieces: vec![kurtis[0], kurtis[1]] }, ComboPart::of(PartKind::Item, "Legging")];
    let check = s.combo_check(&set, rs(1_149)).unwrap();
    // The cheapest set is Kurti M with Legging M (₹1,250), the dearest Kurti L with Legging L.
    assert_eq!((check.normal_low, check.normal_high), (rs(1_250), rs(1_400)));
    assert_eq!(check.parts[0].variants, 2);

    // No sizes ticked, or sizes of two products in one part, are refused.
    let empty = vec![ComboPart { kind: PartKind::Pieces, name: kurti_name.clone(), pieces: vec![] }, ComboPart::of(PartKind::Item, "Legging")];
    assert!(s.approve_sale(&owner, &combo("Empty", empty, 1_149)).is_err());
    let mixed = vec![ComboPart { kind: PartKind::Pieces, name: kurti_name.clone(), pieces: vec![kurtis[0], leggings[0]] }, ComboPart::of(PartKind::Item, "Legging")];
    assert!(s.approve_sale(&owner, &combo("Mixed", mixed, 1_149)).is_err());

    let mut t = combo("Festive set", set.clone(), 1_149);
    t.plan.note = "Maroon kurti with a gold legging".into();
    let id = s.approve_sale(&owner, &t).unwrap();
    let kept = s.sale_campaign(id).unwrap();
    assert_eq!(kept.terms.plan.note, "Maroon kurti with a gold legging");
    assert_eq!(kept.terms.scope, SaleScope::Combo(set));

    // Kurti XL is not in the set: no combo price.
    let xl = Cart { lines: vec![line(&s, kurtis[2], 1), line(&s, leggings[0], 1)], ..Default::default() };
    assert!(s.sales_on_bill(&xl).unwrap().iter().all(|n| n.applied.is_none()));
    let m = Cart { lines: vec![line(&s, kurtis[0], 1), line(&s, leggings[0], 1)], ..Default::default() };
    assert_eq!(s.preview_sale(&m).unwrap().totals.grand_total, rs(1_149));
    let _ = legging_name;
}

/// Promotion PRD §7.2: the owner's items that go together. Empty at first (no warnings); once
/// it has pairs, a combo of two items not on it is warned about but may still be approved, and
/// ideas never add a pair by themselves.
#[test]
fn items_that_go_together_are_the_owners_list() {
    let (mut s, owner, kurtis, leggings) = shop();
    s.add_detail_value(&owner, retail_store::details::Detail::Item, "Dupatta").unwrap();
    item(&mut s, &owner, "Dupatta", &[("Free", 300)], 120);
    let pair = parts("Kurti", "Legging");
    let no_list = s.combo_check(&pair, rs(1_199)).unwrap();
    assert!(!no_list.advice.iter().any(|(_, w)| w.contains("go together")), "{:?}", no_list.advice);

    assert!(s.add_item_pair(&owner, "Kurti", "Kurti", "").is_err(), "two different items");
    assert!(s.add_item_pair(&owner, "Kurti", "Lehenga", "").is_err(), "from the Item list");
    let id = s.add_item_pair(&owner, "kurti", "Dupatta", "Same colour family").unwrap();
    assert!(s.add_item_pair(&owner, "Dupatta", "Kurti", "").is_err(), "a pair works both ways");
    let list = s.item_pairs().unwrap();
    assert_eq!((list[0].lead.as_str(), list[0].companion.as_str(), list[0].note.as_str()), ("Kurti", "Dupatta", "Same colour family"));

    let warned = s.combo_check(&pair, rs(1_199)).unwrap();
    assert!(warned.advice.iter().any(|(k, w)| k == "warning" && w.starts_with("Kurti and Legging are not on your items that go together")), "{:?}", warned.advice);
    assert!(warned.can_approve(), "the owner's call");
    let ok = s.combo_check(&parts("Dupatta", "Kurti"), rs(1_149)).unwrap();
    assert!(!ok.advice.iter().any(|(_, w)| w.contains("not on your items")), "{:?}", ok.advice);

    // Ideas say whether their pair is on the list and never add it.
    for _ in 0..2 {
        let c = Cart { lines: vec![line(&s, kurtis[1], 1), line(&s, leggings[1], 1)], ..Default::default() };
        sell(&mut s, &owner, &c);
    }
    let ideas = s.combo_ideas().unwrap();
    assert!(ideas.iter().any(|i| !i.paired && i.why.ends_with("not on your items that go together yet")), "{ideas:?}");
    assert_eq!(s.item_pairs().unwrap().len(), 1);
    s.add_item_pair(&owner, "Legging", "Kurti", "").unwrap();
    assert!(s.combo_ideas().unwrap()[0].paired);

    s.add_cashier(&owner, "Cash", "5823").unwrap();
    let cashier = s.sign_in_pin("5823").unwrap();
    assert!(s.remove_item_pair(&cashier, id).is_err());
    s.remove_item_pair(&owner, id).unwrap();
    assert_eq!(s.item_pairs().unwrap().len(), 1);
}
