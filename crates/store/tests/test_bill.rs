//! The test bill (Promotion PRD §6 step 9): a planned sale tried on a few items before it is
//! approved, worked out by the counter's own rules and never saved.

use retail_domain::{Paise, Qty};
use retail_store::campaigns::{SaleOff, SaleScope, SaleTerms};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::details::Detail;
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
    (s, owner)
}

fn product(s: &mut Store, owner: &User, item: &str, category: &str, hsn: &str, price: i64, cost: i64) -> i64 {
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                sub_item: String::new(),
                item: item.into(),
                model: String::new(),
                brand: String::new(),
                department: String::new(),
                category: category.into(),
                kind: ProductKind::Garment,
                hsn: hsn.into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![],
                variants: vec![VariantInput { size: "M".into(), price: rs(price), mrp: rs(price), ..Default::default() }],
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    s.post_opening_stock(owner, vid, Qty::units(5), rs(cost)).unwrap();
    vid
}

fn terms(name: &str, off: SaleOff, scope: SaleScope) -> SaleTerms {
    SaleTerms { name: name.into(), starts: today(), ends: today() + Duration::days(5), off, scope, stack: false, review: None, min_pieces: 1, min_spend: Paise::ZERO, plan: Default::default() }
}

fn bills(s: &Store) -> i64 {
    s.conn().query_row("SELECT COUNT(*) FROM sales_invoices", [], |r| r.get(0)).unwrap()
}

#[test]
fn a_planned_sale_is_tried_on_a_bill_the_way_the_counter_would_make_it() {
    let (mut s, owner) = shop();
    let saree = product(&mut s, &owner, "Saree", "Sarees", "5007", 2_000, 1_000);
    let shirt = product(&mut s, &owner, "Shirt", "Shirts", "620520", 1_000, 500);
    let sarees = terms("Diwali sale", SaleOff::Percent(2_000), SaleScope::Category("sarees".into()));

    let b = s.test_bill(&sarees, None, &[(saree, Qty::ONE), (shirt, Qty::ONE)]).unwrap();
    assert_eq!(b.day, today());
    assert_eq!((b.lines[0].off, b.lines[0].planned, b.lines[0].note.as_str()), (rs(400), true, "Diwali sale: 20% off"));
    assert_eq!((b.lines[1].off, b.lines[1].planned, b.lines[1].note.as_str()), (Paise::ZERO, false, ""));
    assert_eq!((b.listed, b.off, b.planned_off), (rs(3_000), rs(400), rs(400)));
    assert_eq!(b.total, rs(2_600), "prices include GST: the customer pays listed less the sale");
    assert!(b.margin > Paise::ZERO && b.lines[0].pays == rs(1_600));
    assert_eq!(bills(&s), 0, "nothing is saved");

    // Too deep for the saree: the counter would leave it off, and says why.
    let deep = terms("Mega sale", SaleOff::Percent(6_000), SaleScope::Category("sarees".into()));
    let b = s.test_bill(&deep, None, &[(saree, Qty::ONE)]).unwrap();
    assert_eq!(b.planned_off, Paise::ZERO);
    assert!(b.lines[0].note.starts_with("Not in the Mega sale: ") && b.lines[0].note.contains("below the safe price"), "{}", b.lines[0].note);

    // Multi-buy: one piece is not enough, two are.
    let two = SaleTerms { min_pieces: 2, ..sarees.clone() };
    let b = s.test_bill(&two, None, &[(saree, Qty::ONE)]).unwrap();
    assert_eq!((b.planned_off, b.lines[0].note.as_str()), (Paise::ZERO, "Diwali sale: buy 2 or more for 20% off (1 on this bill)"));
    assert_eq!(s.test_bill(&two, None, &[(saree, Qty::units(2))]).unwrap().planned_off, rs(800));

    // A sale already on that gives more wins the line, as at the counter.
    let on = s.approve_sale(&owner, &terms("Saree week", SaleOff::Percent(3_000), SaleScope::Category("sarees".into()))).unwrap();
    let b = s.test_bill(&sarees, None, &[(saree, Qty::ONE)]).unwrap();
    assert_eq!((b.off, b.planned_off, b.lines[0].note.as_str()), (rs(600), Paise::ZERO, "Saree week: 30% off"));
    // Changing that sale: the plan replaces it.
    let b = s.test_bill(&sarees, Some(on), &[(saree, Qty::ONE)]).unwrap();
    assert_eq!((b.off, b.planned_off), (rs(400), rs(400)));

    // A sale that starts later is tried on its first day.
    let later = SaleTerms { starts: today() + Duration::days(10), ends: today() + Duration::days(12), ..sarees.clone() };
    let b = s.test_bill(&later, None, &[(saree, Qty::ONE)]).unwrap();
    assert_eq!((b.day, b.planned_off), (today() + Duration::days(10), rs(400)));

    assert!(s.test_bill(&sarees, None, &[]).is_err());
    assert!(s.test_bill(&SaleTerms { name: String::new(), ..sarees }, None, &[(saree, Qty::ONE)]).is_err());
    assert_eq!(bills(&s), 0);
    assert!(s.books_balance().unwrap());
}
