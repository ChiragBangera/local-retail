//! The year's sales (Promotion PRD §11.3): sales on the same items on the same days are found
//! before approval and on the calendar, the calendar holds the financial year's sales with an
//! early end counted, and a sale that is over is planned again from today's stock and costs.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::campaigns::{SaleItem, SaleOff, SaleScope, SaleTerms};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::details::Detail;
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::Store;
use time::Duration;

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn shop() -> (Store, User) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    for c in ["Sarees", "Shirts"] {
        s.add_detail_value(&owner, Detail::Category, c).unwrap();
    }
    s.add_detail_value(&owner, Detail::Brand, "Raymond").unwrap();
    (s, owner)
}

fn product(s: &mut Store, owner: &User, name: &str, brand: &str, category: &str, price: i64, cost: i64, qty: i64) -> i64 {
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                sub_item: String::new(),
                item: name.into(),
                model: String::new(),
                brand: brand.into(),
                department: String::new(),
                category: category.into(),
                kind: ProductKind::Garment,
                hsn: "620520".into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![],
                variants: vec![VariantInput { size: "M".into(), price: rs(price), mrp: rs(price), ..Default::default() }],
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    s.post_opening_stock(owner, vid, Qty::units(qty), rs(cost)).unwrap();
    vid
}

fn terms(name: &str, from: i64, days: i64, off: SaleOff, scope: SaleScope) -> SaleTerms {
    let starts = today() + Duration::days(from);
    SaleTerms { name: name.into(), starts, ends: starts + Duration::days(days), off, scope, stack: false, review: None, min_pieces: 1, min_spend: Paise::ZERO, plan: Default::default() }
}

fn sell(s: &mut Store, owner: &User, vid: i64, qty: i64) {
    let v = s.variant(vid).unwrap();
    let c = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::None, rate_override_bps: None }],
        ..Default::default()
    };
    let total = s.preview_sale(&c).unwrap().totals.grand_total;
    s.finalize_sale(owner, &c, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: Some(OwnerOverride { owner: owner.clone(), reason: "Test".into() }), tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap();
}

#[test]
fn a_sale_on_the_same_items_and_days_as_another_is_found_before_approval() {
    let (mut s, owner) = shop();
    product(&mut s, &owner, "Saree", "", "Sarees", 2_000, 1_000, 3);
    product(&mut s, &owner, "Shirt", "Raymond", "Shirts", 1_000, 500, 3);
    product(&mut s, &owner, "Formal shirt", "Raymond", "Shirts", 1_200, 600, 3);
    let diwali = s.approve_sale(&owner, &terms("Diwali sale", 0, 6, SaleOff::Percent(1_000), SaleScope::Category("sarees".into()))).unwrap();
    let brand = s.approve_sale(&owner, &terms("Raymond week", 2, 6, SaleOff::Percent(500), SaleScope::Brand("raymond".into()))).unwrap();

    // Everything, on days both run: shares the saree with Diwali and both shirts with Raymond.
    let all = terms("Big sale", 3, 2, SaleOff::Percent(500), SaleScope::All);
    let o = s.sale_overlaps(&all, None).unwrap();
    assert_eq!(o.iter().map(|o| (o.id, o.shared)).collect::<Vec<_>>(), vec![(diwali, 1), (brand, 2)]);
    assert!(!o[0].combo);

    // On the Shirts category only Raymond shares items; after the Diwali sale's days, nothing.
    let shirts = terms("Shirt sale", 3, 2, SaleOff::Percent(500), SaleScope::Category("shirts".into()));
    assert_eq!(s.sale_overlaps(&shirts, None).unwrap().iter().map(|o| o.id).collect::<Vec<_>>(), vec![brand]);
    assert!(s.sale_overlaps(&terms("Later", 20, 3, SaleOff::Percent(500), SaleScope::All), None).unwrap().is_empty());

    // A sale being changed is not compared with itself; one that is over is left out.
    let raymond = s.sale_campaign(brand).unwrap().terms;
    assert!(s.sale_overlaps(&raymond, Some(brand)).unwrap().is_empty());
    s.end_sale(&owner, diwali).unwrap();
    assert_eq!(s.sale_overlaps(&all, None).unwrap().len(), 1);
}

#[test]
fn the_calendar_holds_the_years_sales_with_an_early_end_counted() {
    let (mut s, owner) = shop();
    product(&mut s, &owner, "Saree", "", "Sarees", 2_000, 1_000, 3);
    let a = s.approve_sale(&owner, &terms("Diwali sale", 0, 6, SaleOff::Percent(1_000), SaleScope::Category("sarees".into()))).unwrap();
    let b = s.approve_sale(&owner, &terms("Weekend", 1, 1, SaleOff::Percent(500), SaleScope::All)).unwrap();
    let cal = s.sale_calendar(today()).unwrap();
    assert!(cal.starts <= today() && today() <= cal.ends);
    assert_eq!(cal.sales.iter().map(|x| x.sale.id).collect::<Vec<_>>(), vec![a, b], "earliest first");
    assert_eq!(cal.sales[0].overlaps.iter().map(|o| o.id).collect::<Vec<_>>(), vec![b]);
    assert_eq!(cal.sales[1].overlaps.iter().map(|o| (o.id, o.shared)).collect::<Vec<_>>(), vec![(a, 1)]);

    // Ended today, the Diwali sale ran only today, so the weekend no longer shares its days.
    s.end_sale(&owner, a).unwrap();
    let cal = s.sale_calendar(today()).unwrap();
    assert_eq!(cal.sales[0].last_day, today());
    assert!(cal.sales[0].overlaps.is_empty() && cal.sales[1].overlaps.is_empty());

    let years = s.sale_years(today()).unwrap();
    assert_eq!(years.first().map(|y| y.0.clone()), Some(cal.label.clone()));
    assert_eq!(years.len(), if cal.ends < today() + Duration::days(7) { 2 } else { 1 });
}

#[test]
fn a_sale_that_is_over_runs_again_from_todays_stock_and_costs() {
    let (mut s, owner) = shop();
    let saree = product(&mut s, &owner, "Saree", "", "Sarees", 2_000, 1_000, 3);
    let t = SaleTerms { review: Some(today() + Duration::days(3)), min_pieces: 2, ..terms("Diwali sale", 0, 6, SaleOff::Percent(1_000), SaleScope::Category("sarees".into())) };
    let id = s.approve_sale(&owner, &t).unwrap();
    s.end_sale(&owner, id).unwrap();
    let from = today() + Duration::days(10);
    let again = s.sale_again(id, from).unwrap();
    assert_eq!((again.starts, again.ends, again.review), (from, from + Duration::days(6), Some(from + Duration::days(3))));
    assert_eq!((again.off, again.scope.clone(), again.min_pieces, again.name.as_str()), (t.off, t.scope.clone(), 2, "Diwali sale"));
    let new = s.approve_sale(&owner, &again).unwrap();
    assert_ne!(new, id, "a new sale, the old one stays as it ran");

    // A clearance sale keeps only its items still in the shop, suggested again.
    let shirt = product(&mut s, &owner, "Shirt", "Raymond", "Shirts", 1_000, 500, 1);
    let clear = SaleTerms { review: None, ..terms("Clearance", 0, 10, SaleOff::Percent(2_000), SaleScope::Items(vec![SaleItem { variant_id: saree, off_bps: 2_000 }, SaleItem { variant_id: shirt, off_bps: 2_000 }])) };
    let cid = s.approve_sale(&owner, &clear).unwrap();
    sell(&mut s, &owner, shirt, 1);
    s.end_sale(&owner, cid).unwrap();
    let again = s.sale_again(cid, today()).unwrap();
    assert_eq!(again.scope, SaleScope::Items(vec![SaleItem { variant_id: saree, off_bps: 2_000 }]));
    sell(&mut s, &owner, saree, 3);
    assert!(s.sale_again(cid, today()).is_err(), "nothing of it left");
    assert!(s.books_balance().unwrap());
}
