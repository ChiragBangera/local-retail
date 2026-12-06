//! What should I order? (Stock and Vendor Intelligence PRD, Stage A and §16 acceptance):
//! out of stock, running low, and selling fast items with a suggested quantity, vendor
//! prices, and a vendor bill draft that changes nothing until posted.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::reorder::{ReorderDays, ReorderReason};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::{Store, StoreError};

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn product(s: &mut Store, owner: &User, name: &str, kind: ProductKind, reorder: i64, price: i64) -> i64 {
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                sub_item: String::new(),
                item: name.into(), model: String::new(),
                brand: String::new(),
                department: String::new(),
                category: String::new(),
                kind,
                hsn: if kind == ProductKind::Fabric { "5208".into() } else { "620444".into() },
                unit: if kind == ProductKind::Fabric { "MTR".into() } else { "PCS".into() },
                reorder_level: reorder,
                attributes: vec![],
                variants: vec![VariantInput { size: "M".into(), color: "Teal".into(), price: rs(price), mrp: rs(price), ..Default::default() }],
            },
        )
        .unwrap();
    s.product_variants(pid).unwrap()[0].variant_id
}

fn buy(s: &mut Store, owner: &User, vendor: i64, items: &[(i64, Qty, i64)], days_ago: i64) {
    let d = today() - time::Duration::days(days_ago);
    let lines = items.iter().map(|(v, q, rate)| PurchaseLineDraft { variant_id: *v, qty: *q, rate: rs(*rate), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }).collect();
    let id = s.save_purchase_draft(owner, None, &PurchaseDraft { vendor_id: vendor, supplier_bill_no: format!("B{days_ago}"), bill_date: d, received_date: d, bill_discount: Default::default(), round_off: Paise::ZERO, notes: String::new(), lines }).unwrap();
    s.post_purchase(owner, id, &[]).unwrap();
}

fn sell(s: &mut Store, owner: &User, vid: i64, qty: Qty, discount_pct: i64) {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: qty.0, discount: if discount_pct > 0 { CartDiscount::Percent(discount_pct * 100) } else { CartDiscount::None }, rate_override_bps: None }],
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let co = Checkout {
        payments: vec![(PaymentMode::Cash, total)],
        client_key: new_client_key(),
        stock_override: Some(OwnerOverride { owner: owner.clone(), reason: "test".into() }),
        tailoring_order_id: None,
        advance_applied: Paise::ZERO,
        upi_id: None,
        upi_waiting: Paise::ZERO,
    };
    s.finalize_sale(owner, &cart, &co).unwrap();
}

#[test]
fn what_to_order() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let metro = s.save_vendor(&owner, None, &VendorInput { name: "Metro".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let sharma = s.save_vendor(&owner, None, &VendorInput { name: "SHARMA".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let kurti = product(&mut s, &owner, "Kurti", ProductKind::Garment, 5, 1_000);
    let trouser = product(&mut s, &owner, "Trouser", ProductKind::Garment, 0, 1_500);
    let saree = product(&mut s, &owner, "Saree", ProductKind::Saree, 0, 5_000);
    let tee = product(&mut s, &owner, "Tee", ProductKind::Garment, 0, 400);
    let fabric = product(&mut s, &owner, "Cotton Fabric", ProductKind::Fabric, 0, 200);
    let old = product(&mut s, &owner, "Old style", ProductKind::Garment, 0, 800);
    buy(&mut s, &owner, metro, &[(trouser, Qty::units(3), 520), (tee, Qty::units(40), 200), (fabric, Qty::units(10), 100), (old, Qty::units(2), 400)], 90);
    buy(&mut s, &owner, sharma, &[(trouser, Qty::units(0) + Qty::units(1), 560), (kurti, Qty::units(4), 500), (saree, Qty::units(20), 3_000)], 10);
    for _ in 0..4 {
        sell(&mut s, &owner, trouser, Qty::ONE, 0);
    }
    sell(&mut s, &owner, saree, Qty::units(10), 0);
    sell(&mut s, &owner, tee, Qty::units(30), 25);
    sell(&mut s, &owner, fabric, Qty(7_500), 0);
    sell(&mut s, &owner, old, Qty::units(2), 0);
    s.set_variant_active(&owner, old, false).unwrap();

    let list = s.reorder_suggestions().unwrap();
    let find = |vid: i64| list.iter().find(|l| l.variant_id == vid).cloned();
    assert!(find(saree).is_none(), "ten left at ten a month lasts a month: not listed");
    assert!(find(old).is_none(), "an item no longer on sale is never suggested");
    let t = find(trouser).unwrap();
    assert_eq!((t.reason, t.on_hand, t.sold, t.suggested), (ReorderReason::Out, Qty::ZERO, Qty::units(4), Qty::units(4)));
    assert_eq!(t.why, "Sold 4 in the last 30 days; 0 left.");
    // Bought last from Sharma at ₹560; Metro was cheaper at ₹520.
    assert_eq!(t.last.as_ref().map(|p| (p.vendor.as_str(), p.net_rate)), Some(("SHARMA", rs(560))));
    assert_eq!(t.cheapest.as_ref().map(|p| (p.vendor.as_str(), p.net_rate)), Some(("METRO", rs(520))));
    let k = find(kurti).unwrap();
    assert_eq!((k.reason, k.suggested, k.days_left), (ReorderReason::Low, Qty::units(2), None), "up to one above the reorder level of 5");
    assert!(k.cheapest.is_none(), "one vendor only");
    let e = find(tee).unwrap();
    assert_eq!((e.reason, e.days_left, e.suggested, e.mostly_discounted), (ReorderReason::Fast, Some(10), Qty::units(20), true));
    let f = find(fabric).unwrap();
    assert!(f.metres && f.why.starts_with("Sold 7.5 m"), "{}", f.why);
    assert_eq!((f.reason, f.suggested), (ReorderReason::Fast, Qty::units(5)), "7.5 m a month less 2.5 m left, rounded up to whole metres");
    assert_eq!(list.first().map(|l| l.reason), Some(ReorderReason::Out), "most urgent first");

    // A draft from the list: the vendor's last rate, nothing changes until it is posted, and
    // the list counts it as already ordered.
    assert!(matches!(s.draft_from_reorder(&User { id: 99, name: "C".into(), role: "cashier".into() }, metro, &[(trouser, Qty::units(4))]), Err(StoreError::NeedsApproval(_))));
    assert!(s.draft_from_reorder(&owner, metro, &[(trouser, Qty::ZERO)]).is_err());
    let draft = s.draft_from_reorder(&owner, metro, &[(trouser, Qty::units(3)), (kurti, Qty::units(2))]).unwrap();
    let lines = s.purchase_draft(draft).unwrap().lines;
    assert_eq!(lines.iter().map(|l| (l.variant_id, l.qty, l.rate)).collect::<Vec<_>>(), vec![(trouser, Qty::units(3), rs(520)), (kurti, Qty::units(2), rs(500))]);
    assert_eq!(s.variant(trouser).unwrap().on_hand, Qty::ZERO, "a draft adds no stock");
    let t = s.reorder_suggestions().unwrap().into_iter().find(|l| l.variant_id == trouser).unwrap();
    assert_eq!((t.in_drafts, t.suggested), (Qty::units(3), Qty::ONE));
    assert!(t.why.ends_with("3 already on a vendor bill draft."));

    // Days the owner chooses.
    assert!(s.set_reorder_days(&owner, ReorderDays { lookback: 3, cover: 30 }).is_err());
    s.set_reorder_days(&owner, ReorderDays { lookback: 30, cover: 60 }).unwrap();
    let e = s.reorder_suggestions().unwrap().into_iter().find(|l| l.variant_id == tee).unwrap();
    assert_eq!(e.suggested, Qty::units(50), "two months of thirty a month, less ten left");
    assert!(s.books_balance().unwrap());
}
