//! Clearing old stock (Promotion PRD §5.7, §11.1–§11.2): Slow stock's items as candidates, each
//! with the most off that keeps it at or above its safe price (or "do not discount yet"); a
//! sale on the chosen sizes and colours with a review day; each item's own share at the
//! counter; how much of the old stock has gone; and going deeper as a new version.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::campaigns::{SaleItem, SaleOff, SaleScope, SaleTerms};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::{display_date, fmt_date, today};
use retail_store::cuts::ItemCut;
use retail_store::details::Detail;
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::{Store, StoreError};
use time::{Date, Duration};

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn days_ago(n: i64) -> Date {
    today() - Duration::days(n)
}

/// A product with one size per entry of `sizes`, all at `price`; returns the variant ids.
fn product(s: &mut Store, owner: &User, name: &str, brand: &str, price: i64, sizes: &[&str]) -> Vec<i64> {
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                sub_item: String::new(),
                item: name.into(), model: String::new(),
                brand: brand.into(),
                department: String::new(),
                category: String::new(),
                kind: ProductKind::Garment,
                hsn: "620520".into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![],
                variants: sizes.iter().map(|z| VariantInput { size: (*z).into(), price: rs(price), mrp: rs(price), ..Default::default() }).collect(),
            },
        )
        .unwrap();
    s.product_variants(pid).unwrap().into_iter().map(|v| v.variant_id).collect()
}

fn vendor_bill(s: &mut Store, owner: &User, vendor: i64, no: &str, dated: Date, lines: &[(i64, i64, i64)]) {
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: no.into(),
        bill_date: dated,
        received_date: dated,
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: lines.iter().map(|&(vid, qty, rate)| PurchaseLineDraft { variant_id: vid, qty: Qty::units(qty), rate: rs(rate), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }).collect(),
    };
    let bill = s.save_purchase_draft(owner, None, &draft).unwrap();
    s.post_purchase(owner, bill, &[]).unwrap();
}

fn cart(s: &Store, vid: i64) -> Cart {
    let v = s.variant(vid).unwrap();
    Cart { lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }], ..Default::default() }
}

fn sell(s: &mut Store, owner: &User, vid: i64) -> i64 {
    let c = cart(s, vid);
    let total = s.preview_sale(&c).unwrap().totals.grand_total;
    s.finalize_sale(owner, &c, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO }).unwrap().invoice_id
}

fn line_sale(s: &Store, invoice: i64) -> (Option<i64>, Option<i64>, i64) {
    s.conn().query_row("SELECT campaign_id, campaign_version, campaign_discount FROM sales_lines WHERE invoice_id = ?1", [invoice], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap()
}

fn clearance(items: Vec<SaleItem>, review: Option<Date>) -> SaleTerms {
    SaleTerms { name: "Clearance sale".into(), starts: today(), ends: today() + Duration::days(29), off: SaleOff::Percent(4_000), scope: SaleScope::Items(items), stack: false, review, min_pieces: 1, min_spend: retail_domain::Paise::ZERO, plan: Default::default() }
}

#[test]
fn old_stock_is_cleared_safely_item_by_item_and_its_progress_is_kept() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.add_detail_value(&owner, Detail::Brand, "Raymond").unwrap();
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "Old mills".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    // Linen shirts (₹1,000, cost ₹600) in M and XL, checked shirts (₹2,000, cost ₹1,100), and
    // a polo bought dear (₹1,000, cost ₹850), all in the shop 120 days with no sale; a new
    // arrival and one that sold ten days ago are not old stock.
    let linen = product(&mut s, &owner, "Linen shirt", "Raymond", 1_000, &["M", "XL"]);
    let checked = product(&mut s, &owner, "Checked shirt", "", 2_000, &["L"])[0];
    let polo = product(&mut s, &owner, "Polo", "", 1_000, &["M"])[0];
    let fresh = product(&mut s, &owner, "New tee", "", 800, &["M"])[0];
    let moving = product(&mut s, &owner, "Chinos", "", 1_500, &["32"])[0];
    vendor_bill(&mut s, &owner, vendor, "OLD-1", days_ago(120), &[(linen[0], 2, 600), (linen[1], 1, 600), (checked, 3, 1_100), (polo, 2, 850), (moving, 3, 700)]);
    vendor_bill(&mut s, &owner, vendor, "NEW-1", today(), &[(fresh, 4, 400)]);
    let inv = sell(&mut s, &owner, moving);
    s.conn().execute("UPDATE sales_invoices SET date = ?1 WHERE id = ?2", rusqlite::params![fmt_date(days_ago(10)), inv]).unwrap();

    // Candidates at most 40% off: the deepest 5% step at or above the safe price (cost plus
    // the 10% margin and 5% GST: ₹700 for the linen, ₹1,283.33 for the checked shirt), and
    // the polo held as only 0.8% above its safe price.
    let list = s.clearance_candidates(today(), 90, None, 4_000).unwrap();
    let by = |vid: i64| list.iter().find(|c| c.variant_id == vid).cloned().unwrap();
    assert_eq!(list.len(), 4, "the new tee and the chinos are not old stock: {list:?}");
    assert_eq!(list[0].variant_id, checked, "biggest value at cost first");
    assert_eq!((by(checked).off_bps, by(checked).sale_price), (3_500, rs(1_300)));
    assert_eq!((by(linen[0]).off_bps, by(linen[0]).sale_price, by(linen[0]).safe), (3_000, rs(700), rs(700)));
    assert_eq!((by(linen[1]).off_bps, by(linen[1]).qty, by(linen[1]).days_unsold, by(linen[1]).never_sold), (3_000, Qty::ONE, 120, true));
    assert_eq!(by(polo).off_bps, 0);
    assert!(by(polo).hold.starts_with("Do not discount yet: only less than 1% above its safe price"), "{}", by(polo).hold);
    // A lower most caps each one; only Raymond's when the report is opened at that brand.
    let capped = s.clearance_candidates(today(), 90, None, 2_200).unwrap();
    assert!(capped.iter().filter(|c| c.variant_id != polo).all(|c| c.off_bps == 2_200));
    let raymond = s.clearance_candidates(today(), 90, Some((ItemCut::Brand, "p:raymond")), 4_000).unwrap();
    assert_eq!(raymond.iter().map(|c| c.variant_id).collect::<Vec<_>>(), linen);

    // Checks before approval: something ticked, each share between 1% and 90%, a review day
    // inside the sale's days, and a share off (not rupees).
    let pick: Vec<SaleItem> = list.iter().filter(|c| c.off_bps > 0).map(|c| SaleItem { variant_id: c.variant_id, off_bps: c.off_bps }).collect();
    let bad = |t: SaleTerms| matches!(s.check_sale(&t), Err(StoreError::Invalid(_)));
    assert!(bad(clearance(vec![], None)));
    assert!(bad(clearance(vec![pick[0], pick[0]], None)));
    assert!(bad(clearance(vec![SaleItem { variant_id: checked, off_bps: 9_500 }], None)));
    assert!(bad(clearance(pick.clone(), Some(today() + Duration::days(40)))));
    assert!(bad(SaleTerms { off: SaleOff::Amount(rs(100)), ..clearance(pick.clone(), None) }));
    let check = s.check_sale(&clearance(pick.clone(), None)).unwrap();
    assert_eq!((check.pieces, check.at_cost, check.listed), (Qty::units(6), rs(5_100), rs(9_000)));
    assert!(check.below_safe.is_empty());
    assert_eq!(check.off_if_all_sold, rs(2_100 + 900));

    // Approved with a review day in two weeks: the words say "up to" the deepest share.
    let review = today() + Duration::days(14);
    let id = s.approve_sale(&owner, &clearance(pick.clone(), Some(review))).unwrap();
    let c = s.sale_campaign(id).unwrap();
    assert_eq!(c.words, format!("Up to 35% off 2 items of old stock, {} to {}; no other discount on these items", display_date(today()), display_date(today() + Duration::days(29))));
    assert_eq!((c.terms.off, c.terms.review, c.review_due()), (SaleOff::Percent(3_500), Some(review), false));
    let start = s.clearance_progress(id).unwrap().unwrap();
    assert_eq!((start.start_qty, start.start_value, start.left_value, start.cleared_bps()), (Qty::units(6), rs(5_100), rs(5_100), 0));

    // At the counter each item takes its own share; items not in it are untouched.
    assert_eq!(s.sales_on_bill(&cart(&s, linen[0])).unwrap()[0].note, "Clearance sale: 30% off");
    assert!(s.sales_on_bill(&cart(&s, polo)).unwrap()[0].applied.is_none());
    let bill = sell(&mut s, &owner, checked);
    assert_eq!(line_sale(&s, bill), (Some(id), Some(1), rs(700).0));
    assert_eq!(s.invoice(bill).unwrap().total, rs(1_300));
    let done = s.clearance_progress(id).unwrap().unwrap();
    assert_eq!((done.left_qty, done.left_value, done.cleared_bps()), (Qty::units(5), rs(4_000), 2_156));

    // Going deeper: the items still in the shop, suggested again at most 50%, as version 2.
    // The linen cannot go below ₹700, so it stays at 30%; the bill already made keeps
    // version 1.
    let deeper = s.clearance_for_sale(id, 5_000).unwrap();
    assert_eq!(deeper.iter().map(|d| (d.variant_id, d.off_bps)).collect::<Vec<_>>(), vec![(checked, 3_500), (linen[0], 3_000), (linen[1], 3_000)]);
    assert_eq!(deeper[0].days_unsold, 0, "the checked shirt just sold");
    let items: Vec<SaleItem> = deeper.iter().map(|d| SaleItem { variant_id: d.variant_id, off_bps: d.off_bps }).collect();
    assert_eq!(s.change_sale(&owner, id, &clearance(items, Some(review))).unwrap(), 2);
    assert_eq!(line_sale(&s, bill).1, Some(1));
    let snap: i64 = s.conn().query_row("SELECT COUNT(*) FROM campaign_items WHERE campaign_id = ?1 AND version = 2", [id], |r| r.get(0)).unwrap();
    assert_eq!(snap, 3);
    assert_eq!(s.clearance_progress(id).unwrap().unwrap().start_value, rs(5_100), "progress counts from the stock when the sale began");

    // Other sales have no items to clear.
    let other = s.approve_sale(&owner, &SaleTerms { name: "Week".into(), starts: today(), ends: today(), off: SaleOff::Percent(500), scope: SaleScope::All, stack: false, review: None, min_pieces: 1, min_spend: retail_domain::Paise::ZERO, plan: Default::default() }).unwrap();
    assert!(s.clearance_progress(other).unwrap().is_none() && s.clearance_for_sale(other, 2_000).unwrap().is_empty());

    assert!(s.books_balance().unwrap());
    let (stock, books) = s.stock_reconciles().unwrap();
    assert_eq!(stock, books);
}

#[test]
fn the_review_day_comes_due_while_the_sale_is_on() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    let vid = product(&mut s, &owner, "Kurta", "", 1_000, &["M"])[0];
    s.post_opening_stock(&owner, vid, Qty::units(2), rs(500)).unwrap();
    let items = vec![SaleItem { variant_id: vid, off_bps: 2_000 }];
    let id = s.approve_sale(&owner, &SaleTerms { starts: days_ago(3), ..clearance(items, Some(today())) }).unwrap();
    let c = s.sale_campaign(id).unwrap();
    assert!(c.review_due());
    assert_eq!(c.words, format!("20% off 1 item of old stock, {} to {}; no other discount on these items", display_date(c.terms.starts), display_date(c.terms.ends)));
    s.pause_sale(&owner, id, true).unwrap();
    assert!(!s.sale_campaign(id).unwrap().review_due(), "a paused sale waits until it is on again");
    s.pause_sale(&owner, id, false).unwrap();
    // Kept as it is: no more asking, until a change sets a later review day.
    s.keep_sale(&owner, id).unwrap();
    let c = s.sale_campaign(id).unwrap();
    assert!(!c.review_due() && c.reviewed_on == Some(today()));
    let later = SaleTerms { review: Some(today() + Duration::days(7)), ..c.terms.clone() };
    assert_eq!(s.change_sale(&owner, id, &later).unwrap(), 2);
    assert!(!s.sale_campaign(id).unwrap().review_due());
}

fn plain_shop() -> (Store, User, i64) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "Old mills".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    (s, owner, vendor)
}

/// Promotion PRD §11.2: a markdown planned ahead goes deeper by itself on its day, each item
/// to the most that keeps it safe; §5.7: approving it can stop reordering its products.
#[test]
fn a_clearance_sale_goes_deeper_on_its_planned_day_and_can_stop_reordering() {
    let (mut s, owner, vendor) = plain_shop();
    let shirt = product(&mut s, &owner, "Linen shirt", "", 1_000, &["M"])[0];
    // Cost ₹400: safe at 40% off (₹600 against a safe price of about ₹467).
    vendor_bill(&mut s, &owner, vendor, "OM-1", days_ago(150), &[(shirt, 4, 400)]);
    let pid = s.variant(shirt).unwrap().product_id;
    s.conn().execute("UPDATE products SET reorder_level = 5 WHERE id = ?1", [pid]).unwrap();
    assert!(s.reorder_suggestions().unwrap().iter().any(|l| l.variant_id == shirt), "running low before");

    let later = today() + Duration::days(7);
    let mut t = clearance(vec![SaleItem { variant_id: shirt, off_bps: 2_000 }], None);
    t.off = SaleOff::Percent(2_000);
    t.plan.step = Some(retail_store::campaigns::MarkdownStep { from: today(), most_bps: 4_000 });
    assert!(s.approve_sale(&owner, &t).is_err(), "deeper only after the first day");
    t.plan.step = Some(retail_store::campaigns::MarkdownStep { from: later, most_bps: 1_500 });
    assert!(s.approve_sale(&owner, &t).is_err(), "deeper means more off");
    let mut not_clearance = t.clone();
    not_clearance.scope = SaleScope::All;
    not_clearance.plan.step = Some(retail_store::campaigns::MarkdownStep { from: later, most_bps: 4_000 });
    assert!(s.approve_sale(&owner, &not_clearance).is_err(), "only clearance sales step");

    t.plan.step = Some(retail_store::campaigns::MarkdownStep { from: later, most_bps: 4_000 });
    t.plan.stop_reorder = true;
    let check = s.check_sale(&t).unwrap();
    assert_eq!(check.step_deeper, 1);
    assert_eq!(check.step_off_if_all_sold, rs(1_600));
    let id = s.approve_sale(&owner, &t).unwrap();
    let sale = s.sale_campaign(id).unwrap();
    assert!(sale.words.contains(&format!("then up to 40% from {}", display_date(later))), "{}", sale.words);
    assert_eq!(sale.terms.plan.step.unwrap().most_bps, 4_000);

    let c = cart(&s, shirt);
    let now = s.sales_on_bill(&c).unwrap()[0].applied.clone().unwrap();
    assert_eq!(now.amount, rs(200));
    let then = s.sales_on_bill_on(&c, later).unwrap()[0].applied.clone().unwrap();
    assert_eq!(then.amount, rs(400));
    assert_eq!(s.sales_on_bill_on(&c, later - Duration::days(1)).unwrap()[0].applied.clone().unwrap().amount, rs(200));

    // Reordering stopped with it; started again by hand.
    assert!(s.stops_reorder(pid).unwrap());
    assert!(!s.reorder_suggestions().unwrap().iter().any(|l| l.variant_id == shirt));
    s.set_stop_reorder(&owner, pid, false).unwrap();
    assert!(s.reorder_suggestions().unwrap().iter().any(|l| l.variant_id == shirt));
    let _ = fmt_date(today());
}

/// Promotion PRD §5.7, §8: broken sizes (a third or fewer of a product's sizes left) and
/// seconds are candidates; pieces still held as damaged are shown but cannot be ticked.
#[test]
fn broken_sizes_and_seconds_are_candidates_for_clearance() {
    use retail_store::held::HeldAction;
    use retail_store::returns::{Destination, ReturnRequest, Settlement};
    let (mut s, owner, vendor) = plain_shop();
    // Kurta in S, M, L, XL with only XL left; tee in S, M, L, XL with M and L left.
    let kurta = product(&mut s, &owner, "Kurta", "", 1_200, &["S", "M", "L", "XL"]);
    let tee = product(&mut s, &owner, "Tee", "", 600, &["S", "M", "L", "XL"]);
    vendor_bill(&mut s, &owner, vendor, "OM-2", days_ago(40), &[(kurta[3], 2, 500), (tee[1], 2, 250), (tee[2], 2, 250), (tee[0], 3, 250)]);
    let broken = s.broken_size_candidates(today(), 3_000).unwrap();
    let ids: Vec<i64> = broken.iter().map(|b| b.variant_id).collect();
    assert_eq!(ids, [kurta[3]], "only the kurta's XL: the tee has three of four sizes");
    assert_eq!(broken[0].off_bps, 3_000);

    // A tee sold and brought back: one piece back on sale as seconds, one held as damaged.
    let bill = sell(&mut s, &owner, tee[0]);
    let line: i64 = s.conn().query_row("SELECT id FROM sales_lines WHERE invoice_id = ?1", [bill], |r| r.get(0)).unwrap();
    let ret = |s: &mut Store, d: Destination| {
        s.post_return(&owner, &ReturnRequest { invoice_id: bill, lines: vec![(line, Qty::ONE)], reason: "Torn".into(), destination: d, settlement: Settlement::Refund(PaymentMode::Cash), client_key: new_client_key(), late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new() }).unwrap();
    };
    ret(&mut s, Destination::Repair);
    let held = s.held_items().unwrap()[0].id;
    s.decide_held(&owner, held, Qty::ONE, HeldAction::Seconds(rs(100)), "Small stain").unwrap();
    let bill2 = sell(&mut s, &owner, tee[1]);
    let line2: i64 = s.conn().query_row("SELECT id FROM sales_lines WHERE invoice_id = ?1", [bill2], |r| r.get(0)).unwrap();
    s.post_return(&owner, &ReturnRequest { invoice_id: bill2, lines: vec![(line2, Qty::ONE)], reason: "Torn".into(), destination: Destination::Damaged, settlement: Settlement::Refund(PaymentMode::Cash), client_key: new_client_key(), late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new() }).unwrap();
    let seconds = s.seconds_candidates(today(), 3_000).unwrap();
    assert!(seconds.iter().any(|c| c.variant_id == tee[0] && c.off_bps > 0 && c.hold.is_empty()), "{seconds:?}");
    assert!(seconds.iter().any(|c| c.variant_id == tee[1] && c.off_bps == 0 && c.hold.starts_with("Still held as damaged")), "{seconds:?}");
    assert!(s.books_balance().unwrap());
}
