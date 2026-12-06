//! Report cuts by product details (PRD §19.5): Sales by item, Bought against sold, Discount
//! Watch, Stock on hand, Slow stock, and Stock value on a date by each item, each size and
//! colour, brand, section, category, type, size, colour, or price range. Every cut adds up to
//! the report without the cut, products with no value form their own group, details match
//! whatever the capitals and spaces, and a group's items add up to it.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::cuts::ItemCut;
use retail_store::details::Detail;
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::reports::{BoughtSold, DiscountGroup, DiscountRow, ItemSales, SlowItem, StockLine};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, new_client_key};
use retail_store::setup::{CompanySetup, User};
use time::Duration;

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn u(n: i64) -> Qty {
    Qty::units(n)
}

struct Item<'a> {
    name: &'a str,
    /// Only to tell two products of one brand and item apart.
    model: &'a str,
    brand: &'a str,
    section: &'a str,
    category: &'a str,
    kind: ProductKind,
    unit: &'a str,
    /// (size, colour, selling price in rupees)
    variants: &'a [(&'a str, &'a str, i64)],
}

fn product(s: &mut Store, owner: &User, p: &Item) -> Vec<i64> {
    // On the shop's lists first; a value already there in other capitals stays as it is.
    for (d, v) in [(Detail::Brand, p.brand), (Detail::Section, p.section), (Detail::Category, p.category)] {
        if !v.trim().is_empty() {
            let _ = s.add_detail_value(owner, d, v);
        }
    }
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                sub_item: String::new(),
                item: p.name.into(),
                model: p.model.into(),
                brand: p.brand.into(),
                department: p.section.into(),
                category: p.category.into(),
                kind: p.kind,
                hsn: "620444".into(),
                unit: p.unit.into(),
                reorder_level: 0,
                attributes: vec![],
                variants: p.variants.iter().map(|&(size, color, price)| VariantInput { size: size.into(), color: color.into(), price: rs(price), mrp: rs(price), ..Default::default() }).collect(),
            },
        )
        .unwrap();
    // These tests are about grouping reports, not names: each product is named by its item
    // alone, as products were before names were made from brand, item, and model.
    s.conn().execute("UPDATE products SET name = item WHERE id = ?1", [pid]).unwrap();
    s.product_variants(pid).unwrap().iter().map(|v| v.variant_id).collect()
}

/// Sells each (variant, quantity), or a stitching line for `None`; returns the bill's id.
fn sell(s: &mut Store, owner: &User, lines: &[(Option<i64>, Qty)]) -> i64 {
    let cart = Cart {
        lines: lines
            .iter()
            .map(|&(vid, qty)| match vid {
                Some(vid) => {
                    let v = s.variant(vid).unwrap();
                    CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: qty.0, discount: CartDiscount::None, rate_override_bps: None }
                }
                None => CartLine { variant_id: None, description: "Blouse stitching".into(), hsn: "998821".into(), is_service: true, unit_price: rs(450).0, qty: qty.0, discount: CartDiscount::None, rate_override_bps: None },
            })
            .collect(),
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    s.finalize_sale(owner, &cart, &co).unwrap().invoice_id
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, books) = s.stock_reconciles().unwrap();
    assert_eq!(stock, books);
}

/// Pieces and metres apart, which cannot be added together.
fn qty_by_unit<T>(rows: &[T], q: fn(&T) -> Qty, metres: fn(&T) -> bool) -> (Qty, Qty) {
    (rows.iter().filter(|r| !metres(r)).map(q).sum(), rows.iter().filter(|r| metres(r)).map(q).sum())
}

fn sales_totals(rows: &[ItemSales]) -> (Paise, Paise, (Qty, Qty), (Qty, Qty)) {
    (rows.iter().map(|r| r.sales).sum(), rows.iter().map(|r| r.cost).sum(), qty_by_unit(rows, |r| r.sold, |r| r.metres), qty_by_unit(rows, |r| r.returned, |r| r.metres))
}

fn bought_totals(rows: &[BoughtSold]) -> [(Qty, Qty); 5] {
    let m = |r: &BoughtSold| r.metres;
    [qty_by_unit(rows, |r| r.bought, m), qty_by_unit(rows, |r| r.sent_back, m), qty_by_unit(rows, |r| r.sold, m), qty_by_unit(rows, |r| r.returned, m), qty_by_unit(rows, |r| r.on_hand, m)]
}

/// A shop with brands spelt three ways, items with no brand, sarees, fabric by the metre,
/// stitching, and prices across the bands, with sales and a return in the last month.
fn shop() -> (Store, User) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "METRO APPAREL".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let g = ProductKind::Garment;
    let kurti = product(&mut s, &owner, &Item { name: "Cotton Kurti", model: "", brand: "Biba", section: "Womenswear", category: "Kurtis", kind: g, unit: "PCS", variants: &[("M", "Teal", 949), ("L", "Teal", 949), ("M", "Red", 1_099)] });
    // The same brand typed in capitals with a space after it, and the same name as above.
    let kurti2 = product(&mut s, &owner, &Item { name: "Cotton Kurti", model: "Plain", brand: "BIBA ", section: "womenswear", category: "Kurtis", kind: g, unit: "PCS", variants: &[("M", "Black", 1_299)] });
    // New products take the shop's spelling; this one is spelled as it was saved before that.
    let pid = s.variant(kurti2[0]).unwrap().product_id;
    s.conn().execute("UPDATE products SET brand = 'BIBA ', department = 'womenswear', item = '', model = '' WHERE id = ?1", [pid]).unwrap();
    let shirt = product(&mut s, &owner, &Item { name: "Linen Shirt", model: "", brand: "Fab  India", section: "Menswear", category: "Shirts", kind: g, unit: "PCS", variants: &[("M", "White", 1_899), ("XL", "White", 1_899)] });
    let tee = product(&mut s, &owner, &Item { name: "T-Shirt", model: "", brand: "", section: "Menswear", category: "", kind: g, unit: "PCS", variants: &[("M", "White", 399)] });
    let saree = product(&mut s, &owner, &Item { name: "Kanjivaram silk saree", model: "", brand: "", section: "Sarees", category: "Silk", kind: ProductKind::Saree, unit: "PCS", variants: &[("", "Maroon", 18_500)] });
    let cotton = product(&mut s, &owner, &Item { name: "Cotton Fabric", model: "", brand: "", section: "Fabric", category: "Cotton", kind: ProductKind::Fabric, unit: "MTR", variants: &[("", "White", 180)] });
    let line = |vid: i64, qty: Qty, rate: i64| PurchaseLineDraft { variant_id: vid, qty, rate: rs(rate), discount_bps: 0, gst_rate_bps: 500, ..Default::default() };
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: "MA-1".into(),
        bill_date: today() - Duration::days(10),
        received_date: today() - Duration::days(10),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![
            line(kurti[0], u(10), 520),
            line(kurti[1], u(5), 520),
            line(kurti[2], u(4), 600),
            line(kurti2[0], u(3), 700),
            line(shirt[0], u(4), 1_000),
            line(shirt[1], u(2), 1_000),
            line(tee[0], u(10), 180),
            line(saree[0], u(2), 11_000),
            line(cotton[0], Qty(30_000), 90),
        ],
    };
    let bill = s.save_purchase_draft(&owner, None, &draft).unwrap();
    s.post_purchase(&owner, bill, &[]).unwrap();
    sell(&mut s, &owner, &[(Some(kurti[0]), u(3)), (Some(kurti[2]), u(1)), (Some(tee[0]), u(4)), (None, u(1))]);
    sell(&mut s, &owner, &[(Some(kurti2[0]), u(2)), (Some(shirt[0]), u(1)), (Some(cotton[0]), Qty(4_500))]);
    let back = sell(&mut s, &owner, &[(Some(saree[0]), u(1)), (Some(kurti[1]), u(1))]);
    let l = s.return_info(back).unwrap().lines.iter().find(|l| l.variant_id == Some(kurti[1])).unwrap().line_id;
    s.post_return(
        &owner,
        &ReturnRequest {
            invoice_id: back,
            lines: vec![(l, u(1))],
            reason: "Size does not fit".into(),
            destination: Destination::Available,
            settlement: Settlement::Refund(PaymentMode::Cash),
            client_key: new_client_key(),
            late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
        },
    )
    .unwrap();
    healthy(&s);
    (s, owner)
}

#[test]
fn every_cut_adds_up_to_the_report_without_it() {
    let (s, _) = shop();
    let (from, to) = (today() - Duration::days(30), today());
    let items = s.item_sales(from, to, ItemCut::Item, None).unwrap();
    let sizes = s.item_sales(from, to, ItemCut::Variant, None).unwrap();
    assert_eq!(sales_totals(&items), sales_totals(&sizes));
    let bought = s.bought_against_sold(from, to, ItemCut::Item, None).unwrap();
    let bought_sizes = s.bought_against_sold(from, to, ItemCut::Variant, None).unwrap();
    for cut in ItemCut::ALL {
        let rows = s.item_sales(from, to, cut.clone(), None).unwrap();
        assert_eq!(sales_totals(&rows), sales_totals(&items), "Sales by {}", cut.name());
        assert!(rows.windows(2).all(|w| w[0].sales >= w[1].sales), "Sales by {}: best first", cut.name());
        let rows = s.bought_against_sold(from, to, cut.clone(), None).unwrap();
        // On hand counts each item's whole stock for cuts by product, and only the sizes and
        // colours listed for the others, so those add up to Each size and colour.
        let uncut = if cut.by_product() { &bought } else { &bought_sizes };
        assert_eq!(bought_totals(&rows), bought_totals(uncut), "Bought against sold by {}", cut.name());
        assert!(rows.iter().all(|r| !r.key.is_empty()), "{}: every row can list its items", cut.name());
    }
}

#[test]
fn groups_ignore_capitals_and_spaces_and_name_what_has_no_value() {
    let (s, _) = shop();
    let (from, to) = (today() - Duration::days(30), today());
    let brands = s.item_sales(from, to, ItemCut::Brand, None).unwrap();
    let names: Vec<&str> = brands.iter().map(|r| r.name.as_str()).collect();
    // Biba and "BIBA " are one brand; the T-Shirt, saree, and fabric have none; the fabric is
    // by the metre, so it is a group apart from the pieces with no brand.
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(sorted, ["Biba", "Fab India", "No brand", "No brand, by the metre", "Stitching and services"]);
    let biba = brands.iter().find(|r| r.name == "Biba").unwrap();
    // 3 M Teal + 1 M Red + 2 M Black sold; 1 L Teal sold and returned.
    assert_eq!((biba.items, biba.sold, biba.returned, biba.net_qty()), (2, u(7), u(1), u(6)));
    assert!(biba.brand.is_empty() && biba.detail.is_empty() && biba.id == 0);
    let none = brands.iter().find(|r| r.name == "No brand").unwrap();
    assert_eq!((none.items, none.sold), (2, u(5)), "the T-Shirt and the saree");
    let stitching = brands.iter().find(|r| r.name == "Stitching and services").unwrap();
    assert_eq!((stitching.items, stitching.sold), (0, u(1)));

    // Sections: "Womenswear" and "womenswear" are one.
    let sections = s.item_sales(from, to, ItemCut::Section, None).unwrap();
    let women = sections.iter().find(|r| r.name == "Womenswear").unwrap();
    assert_eq!(women.items, 2);
    assert!(sections.iter().all(|r| r.name != "womenswear"));
    // How it is sold: every product is one way (PRD §7.1a).
    let types: Vec<String> = s.item_sales(from, to, ItemCut::Type, None).unwrap().into_iter().map(|r| r.name).collect();
    for t in ["With sizes and colours", "One piece per colour", "By the metre", "Stitching and services"] {
        assert!(types.iter().any(|x| x == t), "{t}");
    }
    // Size cuts across items: every M together.
    let sizes = s.item_sales(from, to, ItemCut::Size, None).unwrap();
    let m = sizes.iter().find(|r| r.name == "M").unwrap();
    assert_eq!((m.items, m.sold), (4, u(11)), "the two kurtis, the shirt, and the T-Shirt");
    assert!(sizes.iter().any(|r| r.name == "No size"), "the saree has no size");
    // Price range from each size and colour's selling price.
    let prices = s.item_sales(from, to, ItemCut::PriceRange, None).unwrap();
    let band = |n: &str| prices.iter().find(|r| r.name == n).map(|r| r.sold);
    assert_eq!(band("Under ₹500"), Some(u(4)), "the ₹399 T-Shirt; the fabric is a group of its own");
    assert_eq!(band("₹500–999"), Some(u(4)), "the ₹949 kurtis: 3 M and 1 L");
    assert_eq!(band("₹1,000–2,499"), Some(u(4)), "the ₹1,099 and ₹1,299 kurtis and the shirt");
    assert_eq!(band("₹5,000 and above"), Some(u(1)), "the saree");
    assert_eq!(band("Under ₹500, by the metre"), Some(Qty(4_500)));

    // Each item: the brand is shown beside the name, so the two cotton kurtis can be told apart.
    let items = s.item_sales(from, to, ItemCut::Item, None).unwrap();
    let kurtis: Vec<&str> = items.iter().filter(|r| r.name == "Cotton Kurti").map(|r| r.brand.as_str()).collect();
    assert_eq!(kurtis.len(), 2);
    assert!(kurtis.contains(&"Biba") && kurtis.contains(&"BIBA"));
    assert!(items.iter().all(|r| r.items == 1 || r.id == 0));
}

#[test]
fn a_groups_items_add_up_to_the_group() {
    let (s, _) = shop();
    let (from, to) = (today() - Duration::days(30), today());
    for cut in ItemCut::ALL.into_iter().filter(|c| c.is_group()) {
        let groups = s.item_sales(from, to, cut.clone(), None).unwrap();
        for g in &groups {
            let items = s.item_sales(from, to, ItemCut::Item, Some((cut.clone(), g.key.as_str()))).unwrap();
            assert_eq!(sales_totals(&items), sales_totals(std::slice::from_ref(g)), "Sales by {}: {}", cut.name(), g.name);
            assert_eq!(items.iter().filter(|r| r.id != 0).count() as i64, g.items, "{}: {}", cut.name(), g.name);
        }
        let groups = s.bought_against_sold(from, to, cut.clone(), None).unwrap();
        for g in &groups {
            let items = s.bought_against_sold(from, to, ItemCut::Item, Some((cut.clone(), g.key.as_str()))).unwrap();
            assert_eq!(bought_totals(&items), bought_totals(std::slice::from_ref(g)), "Bought against sold by {}: {}", cut.name(), g.name);
        }
    }
    // Sell-through of a group is worked out from its totals, not averaged.
    let brands = s.bought_against_sold(from, to, ItemCut::Brand, None).unwrap();
    let biba = brands.iter().find(|r| r.name == "Biba").unwrap();
    // 22 bought, 7 sold less 1 returned: 6 of 22 is 27.27%.
    assert_eq!((biba.kept(), biba.net_sold(), biba.sell_through_bps()), (u(22), u(6), Some(2_727)));
    // An M-size group lists each item's M sizes only.
    let sizes = s.bought_against_sold(from, to, ItemCut::Size, None).unwrap();
    let m = sizes.iter().find(|r| r.name == "M").unwrap();
    let in_m = s.bought_against_sold(from, to, ItemCut::Item, Some((ItemCut::Size, m.key.as_str()))).unwrap();
    let shirt = in_m.iter().find(|r| r.name == "Linen Shirt").unwrap();
    assert_eq!((shirt.bought, shirt.on_hand), (u(4), u(3)), "only the M shirts, not the XL");
    // A group key that is not there lists nothing.
    assert!(s.item_sales(from, to, ItemCut::Item, Some((ItemCut::Brand, "p:no such brand"))).unwrap().is_empty());
}

/// The id of the size and colour of the item named, by its colour.
fn vid(s: &Store, name: &str, size: &str, colour: &str) -> i64 {
    s.conn()
        .query_row("SELECT v.id FROM variants v JOIN products p ON p.id = v.product_id WHERE lower(p.name) = lower(?1) AND lower(v.size) = lower(?2) AND lower(v.color) = lower(?3)", [name, size, colour], |r| r.get(0))
        .unwrap()
}

/// Sells each (variant, quantity, percent off) on one bill with `off` rupees off the whole
/// bill and the reason given.
fn sell_discounted(s: &mut Store, owner: &User, lines: &[(i64, i64, i64)], off: i64, reason: &str) {
    let cart = Cart {
        lines: lines
            .iter()
            .map(|&(vid, qty, pct)| {
                let v = s.variant(vid).unwrap();
                let discount = if pct == 0 { CartDiscount::None } else { CartDiscount::Percent(pct * 100) };
                CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: u(qty).0, discount, rate_override_bps: None }
            })
            .collect(),
        bill_discount: rs(off).0,
        discount_reason: reason.into(),
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    s.finalize_sale(owner, &cart, &co).unwrap();
}

fn discount_totals(rows: &[DiscountRow]) -> (Paise, Paise, Paise, Paise, (Qty, Qty)) {
    (rows.iter().map(|r| r.gross).sum(), rows.iter().map(|r| r.discount).sum(), rows.iter().map(|r| r.taxable).sum(), rows.iter().map(|r| r.cost).sum(), qty_by_unit(rows, |r| r.qty, |r| r.metres))
}

fn stock_totals(rows: &[StockLine]) -> ((Qty, Qty), Paise, Paise) {
    (qty_by_unit(rows, |r| r.qty, |r| r.metres), rows.iter().map(|r| r.value).sum(), rows.iter().map(|r| r.at_price).sum())
}

fn slow_totals(rows: &[SlowItem]) -> ((Qty, Qty), Paise) {
    (qty_by_unit(rows, |r| r.qty, |r| r.metres), rows.iter().map(|r| r.value).sum())
}

#[test]
fn discount_watch_by_a_product_detail_adds_up_and_counts_each_bill_once() {
    let (mut s, owner) = shop();
    let teal = vid(&s, "Cotton Kurti", "M", "Teal");
    let red = vid(&s, "Cotton Kurti", "M", "Red");
    let shirt = vid(&s, "Linen Shirt", "M", "White");
    sell_discounted(&mut s, &owner, &[(teal, 2, 10), (shirt, 1, 20)], 0, "Festival");
    sell_discounted(&mut s, &owner, &[(teal, 1, 0), (red, 1, 0)], 200, "Regular customer");
    healthy(&s);
    let (from, to) = (today() - Duration::days(30), today());
    let all = s.discount_totals(from, to).unwrap();
    for cut in ItemCut::ALL {
        let rows = s.discount_watch(from, to, DiscountGroup::Cut(cut.clone()), None).unwrap();
        let (gross, discount, taxable, cost, _) = discount_totals(&rows);
        assert_eq!((gross, discount, taxable, cost), (all.gross, all.discount, all.taxable, all.cost), "Discount Watch by {}", cut.name());
        assert!(rows.windows(2).all(|w| w[0].discount >= w[1].discount), "Discount Watch by {}: biggest discount first", cut.name());
        assert!(rows.iter().all(|r| !r.key.is_empty() && r.bills > 0), "{}: every row can list its items", cut.name());
        if cut.is_group() {
            for g in &rows {
                let items = s.discount_watch(from, to, DiscountGroup::Cut(ItemCut::Item), Some((cut.clone(), g.key.as_str()))).unwrap();
                assert_eq!(discount_totals(&items), discount_totals(std::slice::from_ref(g)), "Discount Watch by {}: {}", cut.name(), g.label);
                assert_eq!(items.iter().filter(|r| r.id != 0).count() as i64, g.items, "{}: {}", cut.name(), g.label);
            }
        }
    }
    let brands = s.discount_watch(from, to, DiscountGroup::Cut(ItemCut::Brand), None).unwrap();
    let biba = brands.iter().find(|r| r.label == "Biba").unwrap();
    // Five bills had Biba kurtis; the first and the last had two each, and count once.
    assert_eq!((biba.bills, biba.items, biba.qty), (5, 2, u(11)));
    assert!(biba.discount > rs(200) && biba.discount < rs(400), "10% off two ₹949 kurtis and the ₹200 bill discount");
    assert_eq!(brands[0].label, "Biba", "the biggest discount first");
    let fab = brands.iter().find(|r| r.label == "Fab India").unwrap();
    assert_eq!((fab.bills, fab.rate_bps() > 0), (2, true));
    let stitching = brands.iter().find(|r| r.is_services()).unwrap();
    assert_eq!((stitching.label.as_str(), stitching.items, stitching.discount), ("Stitching and services", 0, Paise::ZERO));
    // Each size and colour names the size and colour; each item shows its brand.
    let sizes = s.discount_watch(from, to, DiscountGroup::Cut(ItemCut::Variant), None).unwrap();
    assert!(sizes.iter().any(|r| r.label == "Cotton Kurti" && r.detail == "M TEAL" && r.brand == "Biba" && r.id == teal));
    // Reason and cashier take no group.
    let reasons = s.discount_watch(from, to, DiscountGroup::Reason, Some((ItemCut::Brand, biba.key.as_str()))).unwrap();
    assert_eq!(reasons.iter().map(|r| r.gross).sum::<Paise>(), all.gross);
    assert_eq!(DiscountGroup::at(0, &[]), DiscountGroup::Reason);
    assert_eq!(DiscountGroup::at(1, &[]), DiscountGroup::Cashier);
    assert_eq!(DiscountGroup::at(4, &[]), DiscountGroup::Cut(ItemCut::Brand));
    assert_eq!(DiscountGroup::at(2 + ItemCut::PriceRange.index(&[]), &[]), DiscountGroup::Cut(ItemCut::PriceRange));
}

#[test]
fn stock_on_hand_and_value_on_a_date_by_a_product_detail_add_up_and_open() {
    let (s, _) = shop();
    // Kurtis are running low at 6 or fewer.
    s.conn().execute("UPDATE products SET reorder_level = 6 WHERE brand = 'Biba'", []).unwrap();
    let each = s.stock_on_hand(ItemCut::Variant, None, false).unwrap();
    let valued = s.stock_valuation_by(today(), ItemCut::Variant, None).unwrap();
    for cut in ItemCut::ALL {
        let rows = s.stock_on_hand(cut.clone(), None, false).unwrap();
        assert_eq!(stock_totals(&rows), stock_totals(&each), "Stock on hand by {}", cut.name());
        if cut.is_group() {
            assert!(rows.windows(2).all(|w| w[0].value >= w[1].value), "Stock on hand by {}: biggest value first", cut.name());
            for g in &rows {
                let items = s.stock_on_hand(ItemCut::Item, Some((cut.clone(), g.key.as_str())), false).unwrap();
                assert_eq!(stock_totals(&items), stock_totals(std::slice::from_ref(g)), "Stock on hand by {}: {}", cut.name(), g.name);
                assert_eq!(items.len() as i64, g.items, "{}: {}", cut.name(), g.name);
            }
        }
        // Value on a date, today, is the same stock, and its statement is grouped the same way.
        let v = s.stock_valuation_by(today(), cut.clone(), None).unwrap();
        assert_eq!((stock_totals(&v.lines).0, stock_totals(&v.lines).1), (stock_totals(&valued.lines).0, v.total), "Value on a date by {}", cut.name());
        assert!(v.matches_books());
        assert_eq!(v.rows.len(), valued.rows.len());
        let headings: Vec<(String, Paise)> = v.groups().into_iter().map(|g| (g.name, g.value)).collect();
        if cut.is_group() {
            let lines: Vec<(String, Paise)> = v.lines.iter().filter(|l| !l.qty.is_zero() || !l.value.is_zero()).map(|l| (l.name.clone(), l.value)).collect();
            assert_eq!(headings, lines, "Value on a date by {}: the statement has the screen's groups in its order", cut.name());
        } else {
            assert_eq!(headings.len(), 1, "{}: not grouped", cut.name());
            assert!(headings[0].0.is_empty());
        }
    }
    let brands = s.stock_on_hand(ItemCut::Brand, None, false).unwrap();
    let biba = brands.iter().find(|r| r.name == "Biba").unwrap();
    // 7 M Teal and 5 L Teal at ₹520, 3 M Red at ₹600, 1 M Black at ₹700.
    assert_eq!((biba.items, biba.qty, biba.value, biba.at_price), (2, u(16), rs(8_740), rs(15_984)));
    assert!(biba.size.is_empty() && biba.sku.is_empty() && biba.price.is_zero() && biba.brand.is_empty());
    let teal = each.iter().find(|r| r.name == "Cotton Kurti" && r.size == "M" && r.colour == "TEAL").unwrap();
    assert_eq!((teal.brand.as_str(), teal.price, teal.qty, teal.average_cost()), ("Biba", rs(949), u(7), rs(520)));
    assert!(!teal.sku.is_empty());
    // Running low: the L Teal and M Red kurtis, not the M Teal (7) or the BIBA kurti (no level).
    let low = s.stock_on_hand(ItemCut::Brand, None, true).unwrap();
    assert_eq!(low.iter().map(|r| (r.name.as_str(), r.items, r.qty)).collect::<Vec<_>>(), [("Biba", 1, u(8))]);
    // One brand's value on a date: its sizes and colours under its heading, the total still all stock.
    let biba_value = s.stock_valuation_by(today(), ItemCut::Item, Some((ItemCut::Brand, biba.key.as_str()))).unwrap();
    assert_eq!(biba_value.rows.len(), 4);
    assert!(biba_value.rows.iter().all(|r| r.group == "Biba"));
    assert_eq!(biba_value.lines.iter().map(|l| l.value).sum::<Paise>(), rs(8_740));
    assert_eq!(biba_value.total, valued.total);
}

#[test]
fn slow_stock_by_a_product_detail_judges_each_size_and_colour() {
    let (mut s, owner) = shop();
    let (fresh, slow) = (s.slow_stock(today(), 0).unwrap(), s.slow_stock(today(), 5).unwrap());
    // Everything came in ten days ago; the XL shirts never sold, and the L kurti that sold
    // came back, so it was never really sold either (the user, 2026-11-27).
    assert_eq!(slow.iter().map(|r| (r.name.as_str(), r.size.as_str(), r.qty)).collect::<Vec<_>>(), [("Cotton Kurti", "L", u(5)), ("Linen Shirt", "XL", u(2))]);
    for cut in ItemCut::ALL {
        for days in [0, 5] {
            let rows = s.slow_stock_by(today(), days, cut.clone(), None).unwrap();
            assert_eq!(slow_totals(&rows), slow_totals(if days == 0 { &fresh } else { &slow }), "Slow stock by {} at {days} days", cut.name());
            if cut.is_group() {
                for g in &rows {
                    let items = s.slow_stock_by(today(), days, ItemCut::Item, Some((cut.clone(), g.key.as_str()))).unwrap();
                    assert_eq!(slow_totals(&items), slow_totals(std::slice::from_ref(g)), "Slow stock by {}: {}", cut.name(), g.name);
                    assert_eq!(items.len() as i64, g.items);
                }
            }
        }
    }
    // A brand's group takes its latest sale and its fewest days without one.
    let brands = s.slow_stock_by(today(), 0, ItemCut::Brand, None).unwrap();
    let fab = brands.iter().find(|r| r.name == "Fab India").unwrap();
    assert_eq!((fab.items, fab.qty, fab.last_sold.is_some(), fab.days_unsold, fab.on_sale), (1, u(5), true, 0, true));
    let slow_brands = s.slow_stock_by(today(), 5, ItemCut::Brand, None).unwrap();
    let fab = slow_brands.iter().find(|r| r.name == "Fab India").unwrap();
    assert_eq!((fab.name.as_str(), fab.qty, fab.last_sold.clone(), fab.days_unsold), ("Fab India", u(2), None, 10));
    // Stopping the XL shirts: the group is no longer on sale.
    let xl = vid(&s, "Linen Shirt", "XL", "White");
    s.set_variant_active(&owner, xl, false).unwrap();
    assert!(!s.slow_stock_by(today(), 5, ItemCut::Size, None).unwrap().iter().find(|r| r.name == "XL").unwrap().on_sale);
    assert!(s.slow_stock_by(today(), 0, ItemCut::Brand, None).unwrap().iter().find(|r| r.name == "Fab India").unwrap().on_sale, "the M shirts are still on sale");
}

#[test]
fn item_name_model_and_the_owners_details_are_cuts_that_add_up() {
    let (mut s, owner) = shop();
    // Fabric is a detail the owner added.
    s.add_detail_kind(&owner, "Fabric").unwrap();
    for v in ["Cotton", "Linen"] {
        let _ = s.add_detail_value(&owner, Detail::Other("Fabric".into()), v);
    }
    // The kurtis and the tee are cotton, the shirt linen; the saree and the fabric have none.
    s.conn().execute("UPDATE products SET attributes = json_object('Fabric', 'Cotton') WHERE item IN ('Cotton Kurti', 'T-Shirt')", []).unwrap();
    s.conn().execute("UPDATE products SET attributes = json_object('Fabric', 'Linen') WHERE item = 'Linen Shirt'", []).unwrap();
    let kinds = s.detail_kinds().unwrap();
    let menu = ItemCut::menu(&kinds);
    assert!(menu.contains(&ItemCut::Other("Fabric".into())));
    assert_eq!(menu.len(), ItemCut::ALL.len() + kinds.len());
    let (from, to) = (today() - Duration::days(30), today());
    let items = s.item_sales(from, to, ItemCut::Item, None).unwrap();
    for cut in &menu {
        let rows = s.item_sales(from, to, cut.clone(), None).unwrap();
        assert_eq!(sales_totals(&rows), sales_totals(&items), "Sales by {}", cut.name());
        let stock = s.stock_on_hand(cut.clone(), None, false).unwrap();
        assert_eq!(stock_totals(&stock), stock_totals(&s.stock_on_hand(ItemCut::Variant, None, false).unwrap()), "Stock by {}", cut.name());
    }
    let fabric = ItemCut::Other("Fabric".into());
    let rows = s.item_sales(from, to, fabric.clone(), None).unwrap();
    let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    assert!(names.contains(&"Cotton") && names.contains(&"Linen") && names.contains(&"No fabric"), "{names:?}");
    // A group opens to its items: the cotton kurtis and the tee.
    let cotton = rows.iter().find(|r| r.name == "Cotton").unwrap();
    let inside = s.item_sales(from, to, ItemCut::Item, Some((fabric, cotton.key.as_str()))).unwrap();
    let mut inside: Vec<&str> = inside.iter().map(|r| r.name.as_str()).collect();
    inside.sort();
    inside.dedup();
    assert_eq!(inside, ["Cotton Kurti", "T-Shirt"]);
    // Item name puts both kurtis together, whatever their brand or model; the kurti saved
    // before the lists has none.
    let by_item = s.item_sales(from, to, ItemCut::Name, None).unwrap();
    assert!(by_item.iter().any(|r| r.name == "Cotton Kurti" && r.items == 1), "{by_item:?}");
    assert!(by_item.iter().any(|r| r.name == "No item name"));
    let by_model = s.item_sales(from, to, ItemCut::Model, None).unwrap();
    assert!(by_model.iter().any(|r| r.name == "No model or design"));
    // Discount Watch's menu puts the owner's details after the fixed cuts too.
    let at = ItemCut::Other("Fabric".into()).index(&kinds);
    assert_eq!(DiscountGroup::at(2 + at, &kinds), DiscountGroup::Cut(ItemCut::Other("Fabric".into())));
}

#[test]
fn any_mix_of_details_keeps_only_what_is_in_all_of_them() {
    let (mut s, owner) = shop();
    let teal = vid(&s, "Cotton Kurti", "M", "Teal");
    let shirt = vid(&s, "Linen Shirt", "M", "White");
    sell_discounted(&mut s, &owner, &[(teal, 2, 10), (shirt, 1, 20)], 0, "Festival");
    healthy(&s);
    let (from, to) = (today() - Duration::days(30), today());
    let key = |cut: ItemCut, name: &str| s.item_sales(from, to, cut.clone(), None).unwrap().into_iter().find(|r| r.name == name).unwrap().key;
    let biba = (ItemCut::Brand, key(ItemCut::Brand, "Biba"));
    let m = (ItemCut::Size, key(ItemCut::Size, "M"));
    let teal_colour = (ItemCut::Colour, key(ItemCut::Colour, "TEAL"));

    // Biba in size M, by colour: the teal and red mediums and the black one, nothing else.
    let rows = s.item_sales(from, to, ItemCut::Colour, vec![biba.clone(), m.clone()]).unwrap();
    let mut names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    names.sort();
    assert_eq!(names, vec!["BLACK", "RED", "TEAL"]);
    // The same as each size and colour of Biba in M, added up.
    let each: Vec<ItemSales> = s.item_sales(from, to, ItemCut::Variant, vec![biba.clone(), m.clone()]).unwrap();
    assert_eq!(sales_totals(&rows), sales_totals(&each));
    assert!(each.iter().all(|r| r.brand.eq_ignore_ascii_case("biba") && r.detail.starts_with("M ")), "{each:?}");
    // The order of the details does not matter, and three at once narrow it further.
    assert_eq!(sales_totals(&s.item_sales(from, to, ItemCut::Item, vec![m.clone(), biba.clone()]).unwrap()), sales_totals(&each));
    let teal_m = s.item_sales(from, to, ItemCut::Item, vec![biba.clone(), m.clone(), teal_colour.clone()]).unwrap();
    assert_eq!(teal_m.len(), 1);
    // 3 on the first bill and 2 on the discounted one.
    assert_eq!((teal_m[0].sold, teal_m[0].returned), (u(5), Qty::ZERO));
    // Nothing is in two brands at once.
    let fab = (ItemCut::Brand, key(ItemCut::Brand, "Fab India"));
    assert!(s.item_sales(from, to, ItemCut::Item, vec![biba.clone(), fab]).unwrap().is_empty());
    // The other reports take the same mix.
    let stock = s.stock_on_hand(ItemCut::Variant, vec![biba.clone(), m.clone()], false).unwrap();
    assert!(!stock.is_empty() && stock.iter().all(|r| r.size == "M"), "{stock:?}");
    let watch = s.discount_watch(from, to, DiscountGroup::Cut(ItemCut::Item), vec![biba.clone(), m.clone()]).unwrap();
    assert_eq!(watch.iter().map(|r| r.discount).sum::<Paise>(), teal_m[0].discount, "only the teal M had a discount among Biba's mediums");

    // Discount and margin on Sales by item: 10% off two ₹949 kurtis, the price on the tag
    // for the three sold before, and every brand's discount adds up to Discount Watch's.
    let t = &teal_m[0];
    assert_eq!(t.gross, rs(949 * 5));
    assert_eq!(t.discount, Paise(18_980));
    assert_eq!(t.discount_bps(), Some(400));
    assert!(t.margin_bps().is_some_and(|m| m > 0 && m < 10_000));
    let brands = s.item_sales(from, to, ItemCut::Brand, None).unwrap();
    let all = s.discount_totals(from, to).unwrap();
    assert_eq!(brands.iter().map(|r| r.discount).sum::<Paise>(), all.discount);
    for r in &brands {
        assert_eq!(r.profit(), r.sales - r.cost);
    }
}

#[test]
fn a_returned_pieces_discount_is_not_counted() {
    let (mut s, owner) = shop();
    let teal = vid(&s, "Cotton Kurti", "M", "Teal");
    // One bill, two kurtis at 10% off; one comes back.
    let before = s.item_sales(today(), today(), ItemCut::Item, None).unwrap();
    let kurti = |rows: &[ItemSales]| rows.iter().find(|r| r.name == "Cotton Kurti" && r.brand == "Biba").cloned().unwrap_or_default();
    let was = kurti(&before);
    sell_discounted(&mut s, &owner, &[(teal, 2, 10)], 0, "Festival");
    let bill: i64 = s.conn().query_row("SELECT MAX(id) FROM sales_invoices", [], |r| r.get(0)).unwrap();
    let l = s.return_info(bill).unwrap().lines.iter().find(|l| l.variant_id == Some(teal)).unwrap().line_id;
    s.post_return(
        &owner,
        &ReturnRequest {
            invoice_id: bill,
            lines: vec![(l, u(1))],
            reason: "Size does not fit".into(),
            destination: Destination::Available,
            settlement: Settlement::Refund(PaymentMode::Cash),
            client_key: new_client_key(),
            late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
        },
    )
    .unwrap();
    healthy(&s);
    let now = kurti(&s.item_sales(today(), today(), ItemCut::Item, None).unwrap());
    // One kurti kept: its price on the tag and its ₹94.90 off, nothing for the one returned.
    assert_eq!(now.gross - was.gross, rs(949));
    assert_eq!(now.discount - was.discount, Paise(9_490));
    assert_eq!((now.sold - was.sold, now.returned - was.returned), (u(2), u(1)));
}
