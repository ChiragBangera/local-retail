//! Reports → Purchases and Discount Watch's headline figures (the user, 2026-12-03:
//! "purchase reports like sales", "which brand, item, sub item, model, size was highest
//! discounted", "overall discount figures based on the dates"). What you bought adds up to
//! Purchases by vendor under every cut, keeps only the details kept, and leaves out drafts and
//! bills outside the days; Every vendor bill lists bills and goods sent back; Discount Watch's
//! figures split the discount into what was typed at the counter, sales, and price lists, and
//! its tops are Discount Watch's own rows.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::campaigns::{SaleOff, SaleScope, SaleTerms};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::cuts::{ItemCut, Only};
use retail_store::details::Detail;
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft, PurchaseReturnLine};
use retail_store::purchase_reports::PurchaseRow;
use retail_store::reports::DiscountGroup;
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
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

/// A product with its brand, item, sub-item, and model on the lists; its sizes' ids.
fn product(s: &mut Store, owner: &User, brand: &str, item: &str, sub_item: &str, model: &str, unit: &str, sizes: &[(&str, i64)]) -> Vec<i64> {
    if !sub_item.is_empty() {
        let _ = s.add_detail_value(owner, Detail::Item, item);
        let _ = s.add_detail_value(owner, Detail::SubItem(item.into()), sub_item);
    }
    let kind = if unit == "MTR" { ProductKind::Fabric } else { ProductKind::Garment };
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                sub_item: sub_item.into(),
                item: item.into(),
                model: model.into(),
                brand: brand.into(),
                department: String::new(),
                category: String::new(),
                kind,
                hsn: "620520".into(),
                unit: unit.into(),
                reorder_level: 0,
                attributes: vec![],
                variants: sizes.iter().map(|&(size, price)| VariantInput { size: size.into(), color: "WHITE".into(), price: rs(price), mrp: rs(price), ..Default::default() }).collect(),
            },
        )
        .unwrap();
    s.product_variants(pid).unwrap().iter().map(|v| v.variant_id).collect()
}

fn line(vid: i64, qty: Qty, rate: i64) -> PurchaseLineDraft {
    PurchaseLineDraft { variant_id: vid, qty, rate: rs(rate), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }
}

fn bill(s: &mut Store, owner: &User, vendor: i64, no: &str, days_ago: i64, lines: Vec<PurchaseLineDraft>, post: bool) -> i64 {
    let day = today() - Duration::days(days_ago);
    let d = PurchaseDraft { vendor_id: vendor, supplier_bill_no: no.into(), bill_date: day, received_date: day, bill_discount: Default::default(), round_off: Paise::ZERO, notes: String::new(), lines };
    let id = s.save_purchase_draft(owner, None, &d).unwrap();
    if post {
        s.post_purchase(owner, id, &[]).unwrap();
    }
    id
}

fn sell(s: &mut Store, owner: &User, lines: &[(i64, Qty, CartDiscount)], bill_discount: i64) -> i64 {
    let cart = Cart {
        lines: lines
            .iter()
            .map(|(vid, qty, d)| {
                let v = s.variant(*vid).unwrap();
                CartLine { variant_id: Some(*vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: qty.0, discount: d.clone(), rate_override_bps: None }
            })
            .collect(),
        bill_discount,
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let co = Checkout {
        upi_id: None,
        upi_waiting: Paise::ZERO,
        payments: vec![(PaymentMode::Cash, total)],
        client_key: new_client_key(),
        stock_override: Some(OwnerOverride { owner: owner.clone(), reason: "Test".into() }),
        tailoring_order_id: None,
        advance_applied: Paise::ZERO,
    };
    s.finalize_sale(owner, &cart, &co).unwrap().invoice_id
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, books) = s.stock_reconciles().unwrap();
    assert_eq!(stock, books);
}

struct Shop {
    s: Store,
    owner: User,
    shirt: Vec<i64>,
    trouser: Vec<i64>,
    vest: Vec<i64>,
    cloth: Vec<i64>,
}

/// Two vendors; Raymond formal shirts (model 8820, M and L) and formal trousers, Jockey vests,
/// and cloth by the metre; two bills in the last month, one two months ago, one draft, and
/// two shirts sent back.
fn shop() -> Shop {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let metro = s.save_vendor(&owner, None, &VendorInput { name: "METRO APPAREL".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let kanchi = s.save_vendor(&owner, None, &VendorInput { name: "KANCHI MILLS".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let shirt = product(&mut s, &owner, "Raymond", "Shirt", "Formal", "8820", "PCS", &[("M", 1_499), ("L", 1_499)]);
    let trouser = product(&mut s, &owner, "Raymond", "Trouser", "Formal", "", "PCS", &[("32", 1_999)]);
    let vest = product(&mut s, &owner, "Jockey", "Vest", "", "", "PCS", &[("M", 399), ("L", 399)]);
    let cloth = product(&mut s, &owner, "", "Cloth", "", "", "MTR", &[("", 180)]);
    bill(&mut s, &owner, metro, "MA-1", 10, vec![line(shirt[0], u(6), 800), line(shirt[1], u(4), 800), line(vest[0], u(12), 200), line(cloth[0], Qty(25_500), 90)], true);
    bill(&mut s, &owner, kanchi, "KM-7", 5, vec![line(trouser[0], u(3), 1_100), line(vest[1], u(10), 200)], true);
    bill(&mut s, &owner, metro, "MA-0", 60, vec![line(shirt[0], u(2), 780)], true);
    bill(&mut s, &owner, kanchi, "KM-8", 2, vec![line(trouser[0], u(50), 1_100)], false);
    s.post_purchase_return(&owner, metro, &[PurchaseReturnLine { variant_id: shirt[1], qty: u(2), rate: rs(800), gst_rate_bps: 500 }], "Stitching came apart", None).unwrap();
    healthy(&s);
    Shop { s, owner, shirt, trouser, vest, cloth }
}

/// Value before GST, GST, with GST, and what went back, over rows.
fn money(rows: &[PurchaseRow]) -> [Paise; 4] {
    [rows.iter().map(|r| r.taxable).sum(), rows.iter().map(|r| r.tax).sum(), rows.iter().map(|r| r.total).sum(), rows.iter().map(|r| r.returned).sum()]
}

/// Pieces and metres apart: bought and sent back.
fn amounts(rows: &[PurchaseRow]) -> [Qty; 4] {
    let sum = |m: bool, f: fn(&PurchaseRow) -> Qty| rows.iter().filter(|r| r.metres == m).map(f).sum::<Qty>();
    [sum(false, |r| r.bought), sum(false, |r| r.sent_back), sum(true, |r| r.bought), sum(true, |r| r.sent_back)]
}

#[test]
fn what_you_bought_adds_up_to_purchases_by_vendor_under_every_cut() {
    let Shop { s, .. } = shop();
    let (from, to) = (today() - Duration::days(30), today());
    let vendors = s.purchases_by_vendor(from, to).unwrap();
    let items = s.purchases_by_detail(from, to, ItemCut::Item, None).unwrap();
    let [taxable, tax, total, returned] = money(&items);
    assert_eq!(taxable, vendors.iter().map(|v| v.taxable).sum::<Paise>());
    assert_eq!(tax, vendors.iter().map(|v| v.tax).sum::<Paise>());
    // No rounding on these bills, so the lines' totals are the bills' totals.
    assert_eq!(total, vendors.iter().map(|v| v.total).sum::<Paise>());
    assert_eq!(returned, vendors.iter().map(|v| v.returned).sum::<Paise>());
    // Shirts 6 + 4, vests 12 + 10, trousers 3; two shirts back; 25.5 metres of cloth. The
    // shirt bought two months ago and the draft's 50 trousers are not in these days.
    assert_eq!(amounts(&items), [u(35), u(2), Qty(25_500), Qty::ZERO]);
    for cut in ItemCut::ALL {
        let rows = s.purchases_by_detail(from, to, cut.clone(), None).unwrap();
        assert_eq!(money(&rows), money(&items), "by {}", cut.name());
        assert_eq!(amounts(&rows), amounts(&items), "by {}", cut.name());
        assert!(rows.windows(2).all(|w| w[0].taxable >= w[1].taxable), "by {}: biggest first", cut.name());
    }
    let totals = s.purchase_totals(from, to, None).unwrap();
    assert_eq!((totals.bills, totals.vendors), (2, 2));
    assert_eq!((totals.pieces, totals.pieces_back, totals.metres, totals.metres_back), (u(35), u(2), Qty(25_500), Qty::ZERO));
    assert_eq!([totals.taxable, totals.tax, totals.total, totals.returned], money(&items));
}

#[test]
fn groups_count_bills_and_vendors_once_and_keep_only_what_is_kept() {
    let Shop { s, shirt, trouser, .. } = shop();
    let (from, to) = (today() - Duration::days(30), today());
    let brands = s.purchases_by_detail(from, to, ItemCut::Brand, None).unwrap();
    let raymond = brands.iter().find(|r| r.name == "Raymond").unwrap();
    // Shirts on MA-1 and trousers on KM-7: two bills from two vendors; 13 in, 2 back.
    assert_eq!((raymond.items, raymond.bills, raymond.vendors, raymond.bought, raymond.sent_back), (2, 2, 2, u(13), u(2)));
    // 10 shirts at 800 and 3 trousers at 1,100, less 2 shirts back at 800: 9,700 before GST.
    assert_eq!(raymond.taxable, rs(9_700));
    assert_eq!(raymond.average_cost(), Paise(88_182), "₹9,700 over 11 kept, to the paisa");
    let jockey = brands.iter().find(|r| r.name == "Jockey").unwrap();
    assert_eq!((jockey.bills, jockey.vendors, jockey.bought), (2, 2, u(22)));

    // Sub-items belong to their item: formal shirts and formal trousers are two groups.
    let subs = s.purchases_by_detail(from, to, ItemCut::SubItem, None).unwrap();
    assert!(subs.iter().any(|r| r.bought == u(10)) && subs.iter().any(|r| r.bought == u(3)), "{subs:?}");
    // Models belong to their brand: Raymond 8820 is the shirts.
    let models = s.purchases_by_detail(from, to, ItemCut::Model, None).unwrap();
    let m8820 = models.iter().find(|r| r.key.ends_with("raymond/8820")).unwrap();
    assert_eq!(m8820.bought, u(10));

    // Only Raymond, by size: the shirts' M and L and the trousers' 32.
    let key = raymond.key.clone();
    let only = Only(vec![(ItemCut::Brand, key.clone())]);
    let sizes = s.purchases_by_detail(from, to, ItemCut::Size, only.clone()).unwrap();
    let mut names: Vec<&str> = sizes.iter().map(|r| r.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["32", "L", "M"]);
    assert_eq!(money(&sizes)[0], raymond.taxable);
    let kept = s.purchase_totals(from, to, only).unwrap();
    assert_eq!((kept.bills, kept.vendors, kept.pieces, kept.pieces_back, kept.taxable), (2, 2, u(13), u(2), rs(9_700)));
    // Each item and each size and colour of the kept brand.
    let each = s.purchases_by_detail(from, to, ItemCut::Variant, Only(vec![(ItemCut::Brand, key)])).unwrap();
    let ids: Vec<i64> = each.iter().map(|r| r.id).collect();
    assert!(ids.contains(&shirt[0]) && ids.contains(&shirt[1]) && ids.contains(&trouser[0]) && ids.len() == 3);
}

#[test]
fn every_vendor_bill_lists_bills_and_goods_sent_back_newest_first() {
    let Shop { s, .. } = shop();
    let (from, to) = (today() - Duration::days(30), today());
    let rows = s.vendor_bill_list(from, to).unwrap();
    let kinds: Vec<(bool, &str)> = rows.iter().map(|r| (r.sent_back, r.number.as_str())).collect();
    // Goods went back today; KM-7 is 5 days old and MA-1 10. MA-0 is older; KM-8 a draft.
    assert_eq!(kinds.len(), 3);
    assert!(kinds[0].0, "{kinds:?}");
    assert_eq!(&kinds[1..], [(false, "KM-7"), (false, "MA-1")]);
    assert!(rows.windows(2).all(|w| w[0].date >= w[1].date));
    let ma1 = &rows[2];
    assert_eq!((ma1.vendor.as_str(), ma1.pieces, ma1.metres), ("METRO APPAREL", u(22), Qty(25_500)));
    assert_eq!(rows[0].pieces, u(2));
    // Bills less what went back is Purchases by vendor.
    let net = |f: fn(&retail_store::purchase_reports::VendorBillRow) -> Paise| rows.iter().map(|r| if r.sent_back { -f(r).0 } else { f(r).0 }).sum::<i64>();
    let vendors = s.purchases_by_vendor(from, to).unwrap();
    assert_eq!(Paise(net(|r| r.taxable)), vendors.iter().map(|v| v.taxable).sum::<Paise>());
    assert_eq!(Paise(net(|r| r.total)), vendors.iter().map(|v| v.total).sum::<Paise>());
}

#[test]
fn discount_figures_say_where_the_discount_came_from_and_add_up() {
    let Shop { mut s, owner, shirt, trouser, vest, cloth } = shop();
    // A sale on vests: 10% off for a week.
    let terms = SaleTerms {
        name: "Vest week".into(),
        starts: today(),
        ends: today() + Duration::days(7),
        off: SaleOff::Percent(1_000),
        scope: SaleScope::Brand("Jockey".into()),
        stack: true,
        review: None,
        min_pieces: 1,
        min_spend: Paise::ZERO,
        plan: Default::default(),
    };
    s.approve_sale(&owner, &terms).unwrap();
    // 1: a shirt with ₹150 typed off and a vest in the sale; 2: a trouser and cloth, ₹100 off
    // the bill; 3: a vest in the sale only; 4: no discount at all.
    sell(&mut s, &owner, &[(shirt[0], u(1), CartDiscount::Amount(rs(150).0)), (vest[0], u(1), CartDiscount::None)], 0);
    sell(&mut s, &owner, &[(trouser[0], u(1), CartDiscount::None), (cloth[0], Qty(2_000), CartDiscount::None)], rs(100).0);
    sell(&mut s, &owner, &[(vest[0], u(2), CartDiscount::None)], 0);
    sell(&mut s, &owner, &[(shirt[1], u(1), CartDiscount::None)], 0);
    healthy(&s);
    let (from, to) = (today(), today());
    let f = s.discount_figures(from, to, None).unwrap();
    let all = s.discount_totals(from, to).unwrap();
    assert_eq!((f.bills, f.gross, f.discount, f.taxable, f.cost), (all.bills, all.gross, all.discount, all.taxable, all.cost));
    assert_eq!((f.bills, f.discounted_bills), (4, 3));
    assert_eq!(f.counter + f.sale + f.price_list, f.discount);
    // Three vests at ₹399 with 10% off; ₹150 and ₹100 typed at the counter.
    assert_eq!(f.sale, Paise(3 * rs(399).0 / 10));
    assert_eq!(f.counter, rs(250));
    assert_eq!(f.price_list, Paise::ZERO);
    assert!(f.rate_bps() > 0 && f.profit() == f.taxable - f.cost);

    // Only Jockey: the vests, on bills 1 and 3, all from the sale.
    let brands = s.discount_watch(from, to, DiscountGroup::Cut(ItemCut::Brand), None).unwrap();
    let jockey = brands.iter().find(|r| r.label == "Jockey").unwrap();
    let j = s.discount_figures(from, to, Only(vec![(ItemCut::Brand, jockey.key.clone())])).unwrap();
    assert_eq!((j.bills, j.discounted_bills, j.counter, j.sale, j.discount), (2, 2, Paise::ZERO, f.sale, jockey.discount));
    assert_eq!(j.gross, jockey.gross);
}

#[test]
fn highest_discounts_are_discount_watchs_own_rows_for_each_detail() {
    let Shop { mut s, owner, shirt, vest, .. } = shop();
    sell(&mut s, &owner, &[(shirt[0], u(2), CartDiscount::Percent(1_500)), (vest[0], u(1), CartDiscount::Amount(rs(40).0))], 0);
    sell(&mut s, &owner, &[(shirt[1], u(1), CartDiscount::None)], 0);
    let (from, to) = (today(), today());
    let cuts = [ItemCut::Brand, ItemCut::Name, ItemCut::SubItem, ItemCut::Model, ItemCut::Size];
    let tops = s.discount_tops(from, to, &cuts, None).unwrap();
    assert_eq!(tops.iter().map(|(c, _)| c.clone()).collect::<Vec<_>>(), cuts.to_vec());
    for (cut, rows) in &tops {
        assert_eq!(rows, &s.discount_watch(from, to, DiscountGroup::Cut(cut.clone()), None).unwrap(), "by {}", cut.name());
        assert!(rows.windows(2).all(|w| w[0].discount >= w[1].discount));
    }
    // Raymond leads the brands; size M (two shirts and a vest) leads the sizes.
    assert_eq!(tops[0].1[0].label, "Raymond");
    assert_eq!(tops[4].1[0].label, "M");
    // Kept to Raymond, the brands are Raymond alone.
    let key = tops[0].1[0].key.clone();
    let kept = s.discount_tops(from, to, &cuts, Only(vec![(ItemCut::Brand, key)])).unwrap();
    assert_eq!(kept[0].1.len(), 1);
    assert!(kept[4].1.iter().all(|r| r.label == "M" || r.label == "L"));
}
