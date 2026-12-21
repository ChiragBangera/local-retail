//! What the owner's phone asks for on request (PRD §24 Phase 5): bills of any days a page at
//! a time, and products by brand, item and sub-item, read from the shop's data each time.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::browse::{Facet, Pick};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::{fmt_date, today};
use retail_store::details::Detail;
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartLine, Checkout, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::Store;

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn shop() -> (Store, User) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s.create_company(&CompanySetup { name: "Demo".into(), state_code: "29".into(), owner_name: "Owner".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    (s, owner)
}

fn product(s: &mut Store, owner: &User, brand: &str, item: &str, sub: &str, model: &str, stock: i64) -> i64 {
    if !sub.is_empty() {
        for (list, name) in [(Detail::Item, item), (Detail::SubItem(item.into()), sub)] {
            if s.listed_value(list.clone(), name).unwrap().is_none() {
                s.add_detail_value(owner, list, name).unwrap();
            }
        }
    }
    let variants = ["M", "L"].iter().map(|z| VariantInput { size: z.to_string(), price: rs(900), mrp: rs(900), ..Default::default() }).collect();
    let id = s
        .create_product_listed(owner, &ProductInput { item: item.into(), sub_item: sub.into(), brand: brand.into(), model: model.into(), kind: ProductKind::Garment, hsn: "620520".into(), unit: "PCS".into(), variants, ..Default::default() })
        .unwrap();
    let first = s.product_variants(id).unwrap()[0].variant_id;
    if stock > 0 {
        s.post_opening_stock(owner, first, Qty::units(stock), rs(400)).unwrap();
    }
    id
}

fn sell(s: &mut Store, owner: &User, product: i64, days_ago: i64) -> (i64, String) {
    let v = s.product_variants(product).unwrap().remove(0);
    let cart = Cart { lines: vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(1).0, discount: Default::default(), rate_override_bps: None }], ..Default::default() };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let sale = s
        .finalize_sale(owner, &cart, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap();
    // Bills are dated the day they are made; move this one back, for a shop with some history.
    let day = fmt_date(today() - time::Duration::days(days_ago));
    s.conn().execute("UPDATE sales_invoices SET date = ?1 WHERE id = ?2", (&day, sale.invoice_id)).unwrap();
    let number = s.invoice(sale.invoice_id).unwrap().number;
    (sale.invoice_id, number)
}

#[test]
fn bills_come_a_page_at_a_time_for_the_days_asked() {
    let (mut s, owner) = shop();
    let p = product(&mut s, &owner, "Aarav", "Shirt", "", "A1", 50);
    let old: Vec<_> = (0..5).map(|_| sell(&mut s, &owner, p, 40).1).collect();
    let new: Vec<_> = (0..3).map(|_| sell(&mut s, &owner, p, 0).1).collect();
    let day = today();

    let page = s.bills_page("", Some(day), Some(day), None, 2).unwrap();
    assert_eq!(page.bills.iter().map(|b| b.number.clone()).collect::<Vec<_>>(), [new[2].clone(), new[1].clone()], "newest first");
    let sum = s.bills_sum("", Some(day), Some(day)).unwrap();
    assert_eq!((sum.count, sum.total), (3, rs(2_700)), "the sum is of all the days asked, not of the page");
    let rest = s.bills_page("", Some(day), Some(day), page.older, 2).unwrap();
    assert_eq!(rest.bills.len(), 1);
    assert_eq!(rest.bills[0].number, new[0]);
    assert!(rest.older.is_none(), "nothing older on those days, though older bills exist");

    let all = s.bills_page("", None, None, None, 100).unwrap();
    assert_eq!((all.bills.len(), all.older), (8, None));
    let exact = s.bills_page("", None, None, None, 8).unwrap();
    assert!(exact.older.is_none(), "a full last page does not offer an empty one");
    let found = s.bills_page(&old[0], None, None, None, 10).unwrap();
    assert_eq!(found.bills.len(), 1);
}

#[test]
fn the_sum_leaves_out_what_came_back_and_cancelled_bills() {
    let (mut s, owner) = shop();
    let p = product(&mut s, &owner, "Aarav", "Shirt", "", "A1", 50);
    sell(&mut s, &owner, p, 0);
    let (id, _) = sell(&mut s, &owner, p, 0);
    let line = s.return_info(id).unwrap().lines[0].line_id;
    s.post_return(&owner, &ReturnRequest { invoice_id: id, lines: vec![(line, Qty::units(1))], reason: "Size does not fit".into(), destination: Destination::Available, settlement: Settlement::Refund(PaymentMode::Cash), client_key: new_client_key(), late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new() }).unwrap();
    let (gone, _) = sell(&mut s, &owner, p, 0);
    s.conn().execute("UPDATE sales_invoices SET status = 'cancelled' WHERE id = ?1", [gone]).unwrap();
    let sum = s.bills_sum("", None, None).unwrap();
    assert_eq!((sum.count, sum.total), (1, rs(900)));
}

#[test]
fn one_bill_opens_by_its_exact_number() {
    let (mut s, owner) = shop();
    let p = product(&mut s, &owner, "Aarav", "Shirt", "", "A1", 50);
    let (id, number) = sell(&mut s, &owner, p, 400);
    assert_eq!(s.bill_numbered(&number).unwrap().unwrap().id, id);
    for wrong in ["", "%", "1", &number[1..]] {
        assert!(s.bill_numbered(wrong).unwrap().is_none(), "{wrong:?} is no bill's number");
    }
}

#[test]
fn products_narrow_by_brand_item_and_sub_item_in_any_order() {
    let (mut s, owner) = shop();
    let formal = product(&mut s, &owner, "Aarav", "Shirt", "Formal", "F1", 4);
    product(&mut s, &owner, "Aarav", "Shirt", "Casual", "C1", 0);
    product(&mut s, &owner, "Bindu", "Shirt", "Formal", "F2", 2);
    product(&mut s, &owner, "Bindu", "Saree", "", "S1", 1);
    let any = Pick::default();
    assert_eq!(s.shelf_choices(Facet::Brand, &any).unwrap(), [("Aarav".to_string(), 2), ("Bindu".into(), 2)]);
    assert_eq!(s.shelf_choices(Facet::Item, &any).unwrap(), [("Saree".to_string(), 1), ("Shirt".into(), 3)]);
    let aarav = Pick { brand: "Aarav".into(), ..any.clone() };
    assert_eq!(s.shelf_choices(Facet::Item, &aarav).unwrap(), [("Shirt".to_string(), 2)]);
    // The brand list still offers the other brands, to change to.
    assert_eq!(s.shelf_choices(Facet::Brand, &aarav).unwrap().len(), 2);
    let shirts = Pick { item: "Shirt".into(), ..any.clone() };
    assert_eq!(s.shelf_choices(Facet::SubItem, &shirts).unwrap(), [("Casual".to_string(), 1), ("Formal".into(), 2)]);
    let pick = Pick { brand: "Aarav".into(), item: "Shirt".into(), sub_item: "Formal".into(), ..any };
    let page = s.shelf(&pick, 0, 30).unwrap();
    assert_eq!((page.products.len(), page.count, page.products[0].id, page.products[0].on_hand), (1, 1, formal, Qty::units(4)));
}

#[test]
fn products_are_searched_and_paged() {
    let (mut s, owner) = shop();
    for i in 0..5 {
        product(&mut s, &owner, "Aarav", "Shirt", "", &format!("A{i}"), 1);
    }
    product(&mut s, &owner, "Bindu", "Saree", "", "S1", 1);
    let find = |text: &str| Pick { search: text.into(), ..Default::default() };
    let first = s.shelf(&find("aarav m"), 0, 3).unwrap();
    assert_eq!((first.products.len(), first.count), (3, 5));
    let next = s.shelf(&find("aarav m"), 3, 3).unwrap();
    assert_eq!(next.products.len(), 2);
    assert!(next.products.iter().all(|p| first.products.iter().all(|q| q.id != p.id)));
    assert_eq!(s.shelf(&find("nothing like it"), 0, 3).unwrap().count, 0);
    // A stopped product is not offered.
    let id = first.products[0].id;
    s.conn().execute("UPDATE products SET active = 0 WHERE id = ?1", [id]).unwrap();
    assert_eq!(s.shelf(&find("aarav"), 0, 30).unwrap().count, 4);
}
