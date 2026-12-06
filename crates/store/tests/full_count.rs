//! Counting one item or the whole shop (PRD §10.5): the list of expected items, scans
//! and typed counts, items not counted, stock that changes while counting, and one reviewed
//! correction that keeps the books and stock reconciled.

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::details::Detail;
use retail_store::full_count::{CountScope, CountState};
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::{Store, StoreError};

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}

fn product(s: &mut Store, owner: &User, item: &str, model: &str, kind: ProductKind) -> i64 {
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                sub_item: String::new(),
                item: item.into(), model: model.into(),
                brand: String::new(),
                department: String::new(),
                category: String::new(),
                kind,
                hsn: if kind == ProductKind::Fabric { "520812".into() } else { "620444".into() },
                unit: if kind == ProductKind::Fabric { "MTR".into() } else { "PCS".into() },
                reorder_level: 0,
                attributes: vec![],
                variants: vec![VariantInput { size: String::new(), color: "Maroon".into(), price: rs(1_499), mrp: rs(1_799), ..Default::default() }],
            },
        )
        .unwrap();
    // Each kept as asked, as products made before the item decided how it is sold (PRD
    // §7.1a): an upgraded shop can have pieces and metres under one item.
    s.conn().execute("UPDATE products SET kind = ?1, unit = ?2 WHERE id = ?3", rusqlite::params![kind.as_str(), if kind == ProductKind::Fabric { "MTR" } else { "PCS" }, pid]).unwrap();
    s.product_variants(pid).unwrap()[0].variant_id
}

struct Shop {
    s: Store,
    owner: User,
    silk: i64,
    cotton: i64,
    fabric: i64,
    kurti: i64,
    gift: i64,
}

/// Saree: 2 silk, 3 cotton, and 10.5 m of saree fabric. Kurti: 5. Gift Box: 4. All on one vendor bill at ₹500 a piece (₹100 a metre) + 5% GST.
fn shop_in(mut s: Store) -> Shop {
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    // An item on the list with nothing in stock.
    s.add_detail_value(&owner, Detail::Item, "Shirt").unwrap();
    let silk = product(&mut s, &owner, "Saree", "Mysore silk", ProductKind::Garment);
    let cotton = product(&mut s, &owner, "Saree", "Cotton", ProductKind::Garment);
    let fabric = product(&mut s, &owner, "SAREE", "Fabric", ProductKind::Fabric);
    let kurti = product(&mut s, &owner, "Kurti", "", ProductKind::Garment);
    let gift = product(&mut s, &owner, "Gift Box", "", ProductKind::Other);
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "METRO APPAREL".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let line = |variant_id, qty: Qty, rate| PurchaseLineDraft { variant_id, qty, rate: rs(rate), discount_bps: 0, gst_rate_bps: 500, ..Default::default() };
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: "MA-1".into(),
        bill_date: retail_store::clock::today(),
        received_date: retail_store::clock::today(),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![line(silk, Qty::units(2), 500), line(cotton, Qty::units(3), 500), line(fabric, Qty(10_500), 100), line(kurti, Qty::units(5), 500), line(gift, Qty::units(4), 500)],
    };
    let bill = s.save_purchase_draft(&owner, None, &draft).unwrap();
    s.post_purchase(&owner, bill, &[]).unwrap();
    Shop { s, owner, silk, cotton, fabric, kurti, gift }
}

fn shop() -> Shop {
    shop_in(Store::open_in_memory().unwrap())
}

fn on_hand(s: &Store, vid: i64) -> Qty {
    s.variant(vid).unwrap().on_hand
}

fn sell(s: &mut Store, owner: &User, vid: i64, qty: i64, allow_short: bool) {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::None, rate_override_bps: None }],
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let stock_override = allow_short.then(|| OwnerOverride { owner: owner.clone(), reason: "On the shelf, not entered yet".into() });
    let co = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override, tailoring_order_id: None, advance_applied: Paise::ZERO };
    s.finalize_sale(owner, &cart, &co).unwrap();
}

#[test]
fn the_start_screen_lists_each_item_with_what_the_app_expects() {
    let Shop { s, .. } = shop();
    let scopes = s.count_scopes().unwrap();
    let got: Vec<(String, usize, Paise)> = scopes.iter().map(|c| (c.scope.title(), c.items, c.value)).collect();
    // The fabric typed as "SAREE" is the same item as the sarees.
    assert_eq!(
        got,
        [
            ("Whole shop".to_string(), 5, rs(8_050)),
            ("Gift Box".to_string(), 1, rs(2_000)),
            ("Kurti".to_string(), 1, rs(2_500)),
            ("Saree".to_string(), 3, rs(3_550)),
        ]
    );
}

#[test]
fn an_item_count_corrects_missing_pieces_in_one_document() {
    let Shop { mut s, owner, silk, cotton, fabric, kurti, .. } = shop();
    let count = s.start_full_count(&owner, &CountScope::Item("Saree".into())).unwrap();
    assert_eq!(count.items.len(), 3);
    assert!(count.items.iter().all(|it| it.state == CountState::NotCounted));

    // Every piece is scanned; the fabric is measured and typed.
    for _ in 0..2 {
        s.count_piece(&owner, count.id, silk).unwrap();
    }
    for _ in 0..2 {
        s.count_piece(&owner, count.id, cotton).unwrap();
    }
    let err = s.count_piece(&owner, count.id, fabric).unwrap_err();
    assert!(err.to_string().contains("sold by the metre"), "{err}");
    let it = s.set_count(&owner, count.id, fabric, Some(Qty(10_000))).unwrap();
    assert_eq!((it.state, it.change()), (CountState::Counted, Some(Qty(-500))));
    let err = s.set_count(&owner, count.id, cotton, Some(Qty(1_500))).unwrap_err();
    assert!(err.to_string().contains("whole pieces"), "{err}");

    // A kurti found on the saree shelf is counted with the kurtis, not taken for all of them.
    let err = s.count_piece(&owner, count.id, kurti).unwrap_err();
    assert!(err.to_string().contains("belongs to Kurti"), "{err}");

    let open = s.open_full_count().unwrap().unwrap();
    let review = open.review(None);
    assert_eq!((review.counted, review.not_counted, review.fewer, review.more), (3, 0, 2, 0));
    assert_eq!(review.value_down, rs(550), "one cotton saree at ₹500 and half a metre at ₹100");
    assert_eq!(review.blocker(false), None, "nothing is left uncounted, so there is nothing to choose");

    let r = s.post_full_count(&owner, count.id, None, "Before Diwali").unwrap();
    let adj = r.adjustment.expect("stock was corrected");
    assert!(adj.number.starts_with("ADJ/"));
    assert_eq!((adj.qty_down, adj.value_down, adj.itc_to_reverse), (Qty(1_500), rs(550), Paise(2_750)));
    assert_eq!((on_hand(&s, silk), on_hand(&s, cotton), on_hand(&s, fabric), on_hand(&s, kurti)), (Qty::units(2), Qty::units(2), Qty(10_000), Qty::units(5)));
    assert_eq!(s.account_balance(acct::STOCK_ADJUSTMENT).unwrap(), rs(550));
    let note: String = s.conn().query_row("SELECT note FROM stock_adjustments WHERE id = ?1", [adj.id], |r| r.get(0)).unwrap();
    assert_eq!(note, "Count of Saree: Before Diwali");
    assert!(s.open_full_count().unwrap().is_none(), "the count is closed");
    healthy(&s);

    let log = s.activity(5).unwrap();
    assert_eq!(log[0].2, "stock.count");
    assert!(log[0].3.contains("Count of Saree: 3 of 3 items counted") && log[0].3.contains(&adj.number), "{}", log[0].3);
}

#[test]
fn items_not_counted_are_missing_or_left_only_when_the_owner_says() {
    let Shop { mut s, owner, silk, cotton, fabric, kurti, gift } = shop();
    let count = s.start_full_count(&owner, &CountScope::Shop).unwrap();
    for _ in 0..5 {
        s.count_piece(&owner, count.id, kurti).unwrap();
    }
    let open = s.open_full_count().unwrap().unwrap();
    let review = open.review(None);
    assert_eq!((review.items, review.counted, review.not_counted, review.not_counted_value), (5, 1, 4, rs(5_550)));
    assert!(review.blocker(false).unwrap().contains("Choose what to do with the 4 items you did not count"));
    let err = s.post_full_count(&owner, count.id, None, "").unwrap_err();
    assert!(err.to_string().contains("Choose what to do"), "{err}");

    // Left as they are: the kurtis matched, so nothing changes, and the count still closes.
    let r = s.post_full_count(&owner, count.id, Some(false), "").unwrap();
    assert_eq!((r.counted, r.left, r.missing, r.adjustment.is_none()), (1, 4, 0, true));
    assert_eq!(on_hand(&s, gift), Qty::units(4));
    assert!(s.activity(1).unwrap()[0].3.contains("everything matched"));

    // Taken as missing: what was not counted of the sarees goes to zero.
    let count = s.start_full_count(&owner, &CountScope::Item("Saree".into())).unwrap();
    s.count_piece(&owner, count.id, silk).unwrap();
    s.count_piece(&owner, count.id, silk).unwrap();
    let review = s.open_full_count().unwrap().unwrap().review(Some(true));
    assert_eq!((review.missing, review.fewer, review.qty_down, review.value_down), (2, 2, Qty(13_500), rs(2_550)));
    let r = s.post_full_count(&owner, count.id, Some(true), "").unwrap();
    assert_eq!(r.missing, 2);
    assert_eq!((on_hand(&s, silk), on_hand(&s, cotton), on_hand(&s, fabric), on_hand(&s, gift)), (Qty::units(2), Qty::ZERO, Qty::ZERO, Qty::units(4)));
    healthy(&s);
}

#[test]
fn an_item_sold_after_it_was_counted_is_counted_again() {
    let Shop { mut s, owner, kurti, .. } = shop();
    let count = s.start_full_count(&owner, &CountScope::Item("Kurti".into())).unwrap();
    for _ in 0..5 {
        s.count_piece(&owner, count.id, kurti).unwrap();
    }
    sell(&mut s, &owner, kurti, 1, false);

    let open = s.open_full_count().unwrap().unwrap();
    assert_eq!(open.items[0].state, CountState::Changed);
    assert_eq!(open.items[0].change(), None, "an out-of-date count says nothing about the shelf");
    let review = open.review(None);
    assert!(review.blocker(false).unwrap().contains("Count it again: Kurti · MAROON"), "{:?}", review.blocker(false));
    assert!(s.post_full_count(&owner, count.id, None, "").is_err());

    // Scanning starts the item again at one, against the app's new figure.
    let it = s.count_piece(&owner, count.id, kurti).unwrap();
    assert_eq!((it.state, it.counted, it.counted_against), (CountState::Counted, Some(Qty::ONE), Some(Qty::units(4))));
    s.set_count(&owner, count.id, kurti, Some(Qty::units(4))).unwrap();
    let r = s.post_full_count(&owner, count.id, None, "").unwrap();
    assert!(r.adjustment.is_none(), "4 on the shelf, 4 in the app");
    assert_eq!(on_hand(&s, kurti), Qty::units(4));
    healthy(&s);
}

#[test]
fn found_pieces_without_a_cost_and_stock_below_zero() {
    let Shop { mut s, owner, silk, .. } = shop();
    // Never bought, so it has no cost; and one sold before it was entered, so below zero.
    let new_saree = product(&mut s, &owner, "Saree", "Banarasi", ProductKind::Garment);
    let oversold = product(&mut s, &owner, "Saree", "Chiffon", ProductKind::Garment);
    sell(&mut s, &owner, oversold, 1, true);
    assert_eq!(on_hand(&s, oversold), Qty::units(-1));

    let count = s.start_full_count(&owner, &CountScope::Item("Saree".into())).unwrap();
    assert!(count.items.iter().any(|it| it.variant_id == oversold), "below zero is on the list");
    assert!(!count.items.iter().any(|it| it.variant_id == new_saree), "nothing expected of an item with no stock");
    s.count_piece(&owner, count.id, silk).unwrap();
    s.count_piece(&owner, count.id, new_saree).unwrap();
    let review = s.open_full_count().unwrap().unwrap().review(Some(true));
    assert_eq!(review.below_zero, 1);
    assert!(!review.lines.iter().any(|l| l.variant_id == oversold), "a count of zero would add a piece nobody saw");
    assert!(review.blocker(true).unwrap().contains("Saree BANARASI · MAROON has no cost price yet"));
    assert!(s.post_full_count(&owner, count.id, Some(true), "").is_err());

    // Taken off the count, the rest posts.
    s.set_count(&owner, count.id, new_saree, None).unwrap();
    let r = s.post_full_count(&owner, count.id, Some(true), "").unwrap();
    assert_eq!((r.missing, r.left), (2, 1));
    assert_eq!((on_hand(&s, silk), on_hand(&s, oversold)), (Qty::ONE, Qty::units(-1)));
    healthy(&s);
}

#[test]
fn one_count_at_a_time_and_it_survives_closing_the_app() {
    let dir = std::env::temp_dir().join(format!("lr-full-count-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("shop.db");
    let (owner, silk, id) = {
        let Shop { mut s, owner, silk, .. } = shop_in(Store::open(&path).unwrap());
        let count = s.start_full_count(&owner, &CountScope::Item("Saree".into())).unwrap();
        s.count_piece(&owner, count.id, silk).unwrap();
        (owner, silk, count.id)
    };
    let mut s = Store::open(&path).unwrap();
    let open = s.open_full_count().unwrap().expect("still open after closing the app");
    assert_eq!((open.id, open.scope.title(), open.started_by.as_str()), (id, "Saree".to_string(), "O"));
    assert_eq!(open.items.iter().find(|it| it.variant_id == silk).and_then(|it| it.counted), Some(Qty::ONE));

    let err = s.start_full_count(&owner, &CountScope::Shop).unwrap_err();
    assert!(err.to_string().contains("The count of Saree is still open"), "{err}");
    assert_eq!(s.discard_full_count(&owner, id).unwrap(), 1);
    assert!(s.open_full_count().unwrap().is_none());
    assert_eq!(on_hand(&s, silk), Qty::units(2), "discarding changes no stock");
    let err = s.count_piece(&owner, id, silk).unwrap_err();
    assert!(err.to_string().contains("no longer open"), "{err}");
    assert!(s.start_full_count(&owner, &CountScope::Shop).is_ok());
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn only_the_owner_counts_and_the_accountant_changes_nothing() {
    let Shop { mut s, owner, .. } = shop();
    let cid = s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = User { id: cid, name: "Ravi".into(), role: "cashier".into() };
    assert!(matches!(s.start_full_count(&cashier, &CountScope::Shop), Err(StoreError::NeedsApproval(_))));
    s.set_read_only(true);
    assert!(matches!(s.start_full_count(&owner, &CountScope::Shop), Err(StoreError::NeedsApproval(_))));
    s.set_read_only(false);
    let err = s.start_full_count(&owner, &CountScope::Item("Shirt".into())).unwrap_err();
    assert!(err.to_string().contains("nothing in stock in Shirt"), "{err}");
}
