//! The year's sales (Promotion PRD §11.3): templates kept apart from sales and checked again
//! when used, the owner's festival days, and planned budgets per sale.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::campaigns::{SaleItem, SaleOff, SaleScope, SaleTerms};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use time::{Date, Duration, Month};

mod common;
use common::SignInByPin;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn shop() -> (Store, User, i64) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(&owner, &ProductInput { sub_item: String::new(), item: "Shirt".into(), kind: ProductKind::Garment, hsn: "620520".into(), unit: "PCS".into(), variants: vec![VariantInput { size: "M".into(), price: rs(1_000), mrp: rs(1_000), ..Default::default() }], ..Default::default() })
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    s.post_opening_stock(&owner, vid, Qty::units(10), rs(500)).unwrap();
    (s, owner, vid)
}

fn sale(name: &str) -> SaleTerms {
    SaleTerms {
        name: name.into(),
        starts: today(),
        ends: today() + Duration::days(9),
        off: SaleOff::Percent(2_000),
        scope: SaleScope::Item("Shirt".into()),
        stack: false,
        review: Some(today() + Duration::days(4)),
        min_pieces: 1,
        min_spend: Paise::ZERO,
        plan: Default::default(),
    }
}

#[test]
fn a_template_keeps_the_terms_and_is_checked_again_when_used() {
    let (mut s, owner, vid) = shop();
    let mut t = sale("Shirt fest");
    t.plan.budget = rs(2_000);
    let id = s.save_sale_template(&owner, &t).unwrap();
    // The same name replaces it.
    t.off = SaleOff::Percent(2_500);
    assert_eq!(s.save_sale_template(&owner, &SaleTerms { name: " shirt  FEST ".into(), ..t.clone() }).unwrap(), id);
    let next = today() + Duration::days(60);
    let kept = s.sale_templates(next).unwrap();
    assert_eq!(kept.len(), 1);
    let k = &kept[0].terms;
    assert_eq!((k.starts, k.ends, k.review), (next, next + Duration::days(9), Some(next + Duration::days(4))));
    assert_eq!((k.off, k.scope.clone(), k.plan.budget), (SaleOff::Percent(2_500), SaleScope::Item("Shirt".into()), rs(2_000)));
    // Used: approved as a new sale, checked like any other.
    let sid = s.approve_sale(&owner, k).unwrap();
    assert_eq!(s.sale_campaign(sid).unwrap().terms.plan.budget, rs(2_000));
    // Clearance sales are planned again, not kept.
    let items = SaleTerms { scope: SaleScope::Items(vec![SaleItem { variant_id: vid, off_bps: 2_000 }]), ..sale("Clearance") };
    assert!(s.save_sale_template(&owner, &items).is_err());
    s.add_cashier(&owner, "Ravi", "5813").unwrap();
    let cashier = s.sign_in_pin("5813").unwrap();
    assert!(s.remove_sale_template(&cashier, id).is_err());
    s.remove_sale_template(&owner, id).unwrap();
    assert!(s.sale_templates(today()).unwrap().is_empty());
}

#[test]
fn festivals_are_the_owners_and_anniversaries_come_back_each_year() {
    let (mut s, owner, _) = shop();
    assert!(s.festivals().unwrap().is_empty(), "none at first");
    let y = today().year();
    let onam = Date::from_calendar_date(y + 1, Month::August, 26).unwrap();
    let anniversary = Date::from_calendar_date(y - 2, Month::February, 29).unwrap_or(Date::from_calendar_date(y - 2, Month::March, 1).unwrap());
    s.add_festival(&owner, "Onam", onam, false).unwrap();
    s.add_festival(&owner, "Shop anniversary", anniversary, true).unwrap();
    assert!(s.add_festival(&owner, "onam", onam, false).is_err(), "already there");
    assert!(s.add_festival(&owner, "X", onam, false).is_err(), "two letters at least");
    let from = Date::from_calendar_date(y, Month::January, 1).unwrap();
    let to = Date::from_calendar_date(y + 1, Month::December, 31).unwrap();
    let all = s.festivals_between(from, to).unwrap();
    let names: Vec<&str> = all.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["Shop anniversary", "Shop anniversary", "Onam"], "{all:?}");
    assert_eq!(all[2].day, onam);
    let n = s.next_festival(onam - Duration::days(30)).unwrap().unwrap();
    assert_eq!(n.name, "Onam");
    let id = s.festivals().unwrap()[0].id;
    s.remove_festival(&owner, id).unwrap();
    assert_eq!(s.festivals().unwrap().len(), 1);
}

#[test]
fn a_sales_budget_is_planned_and_what_it_gave_is_counted() {
    let (mut s, owner, vid) = shop();
    let mut t = sale("Shirt week");
    t.plan.budget = rs(-1);
    assert!(s.approve_sale(&owner, &t).is_err());
    t.plan.budget = rs(300);
    let id = s.approve_sale(&owner, &t).unwrap();
    let v = s.variant(vid).unwrap();
    let c = Cart { lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(2).0, discount: CartDiscount::None, rate_override_bps: None }], ..Default::default() };
    let total = s.preview_sale(&c).unwrap().totals.grand_total;
    s.finalize_sale(&owner, &c, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: Some(OwnerOverride { owner: owner.clone(), reason: "Test".into() }), tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap();
    let b = s.planned_budgets(today()).unwrap();
    assert_eq!((b.sales, b.planned, b.used), (1, rs(300), rs(400)), "over its budget: a warning, the sale still went on");
    assert_eq!(s.sale_campaign(id).unwrap().terms.plan.budget, rs(300));
}
