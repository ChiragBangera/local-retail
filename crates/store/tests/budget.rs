//! The yearly discount budget (PRD §12): the discount used is this year's bills' discount
//! less the part on goods since returned, cancelled bills left out; the pace follows last
//! year's sales when the shop has a whole year of them; the owner's warning marks are
//! reached in order and seen once; a year without its own budget carries the last one over.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::budget::{DiscountBudget, year_of};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::{fmt_date, today};
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::{Store, StoreError};
use time::{Date, Duration};

mod common;
use common::SignInByPin;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}

/// A shop with one kurti at ₹2,000 (cost ₹500) and 60 in stock bought long ago.
fn shop() -> (Store, User, i64) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(
            &owner,
            &ProductInput {
                sub_item: String::new(),
                item: "Kurti".into(), model: String::new(),
                brand: String::new(),
                department: String::new(),
                category: String::new(),
                kind: ProductKind::Garment,
                hsn: "620444".into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![],
                variants: vec![VariantInput { size: "M".into(), color: "Teal".into(), price: rs(2_000), mrp: rs(2_199), ..Default::default() }],
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "Metro Apparel".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let long_ago = today() - Duration::days(800);
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: "MA-1".into(),
        bill_date: long_ago,
        received_date: long_ago,
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(60), rate: rs(500), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
    };
    let bill = s.save_purchase_draft(&owner, None, &draft).unwrap();
    s.post_purchase(&owner, bill, &[]).unwrap();
    (s, owner, vid)
}

/// Sells `qty` kurtis with `line_off` rupees off the line and `bill_off` off the bill.
fn sell(s: &mut Store, owner: &User, vid: i64, qty: i64, line_off: i64, bill_off: i64) -> i64 {
    let v = s.variant(vid).unwrap();
    let discount = if line_off == 0 { CartDiscount::None } else { CartDiscount::Amount(rs(line_off).0) };
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount, rate_override_bps: None }],
        bill_discount: rs(bill_off).0,
        discount_reason: if line_off + bill_off > 0 { "Regular customer".into() } else { String::new() },
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let co = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    s.finalize_sale(owner, &cart, &co).unwrap().invoice_id
}

/// Moves a bill, with its payments and journal, to an earlier day.
fn sold_on(s: &Store, invoice_id: i64, day: Date) {
    let d = fmt_date(day);
    let c = s.conn();
    assert_eq!(c.execute("UPDATE sales_invoices SET date = ?1 WHERE id = ?2", rusqlite::params![d, invoice_id]).unwrap(), 1);
    c.execute("UPDATE payments SET date = ?1 WHERE doc_type = 'sale' AND doc_id = ?2", rusqlite::params![d, invoice_id]).unwrap();
    assert!(c.execute("UPDATE journals SET date = ?1 WHERE doc_type = 'sale' AND doc_id = ?2", rusqlite::params![d, invoice_id]).unwrap() > 0);
}

fn budget(amount: i64, pct_bps: i64, warn_at: &[u8]) -> DiscountBudget {
    DiscountBudget { amount: rs(amount), pct_bps, warn_at: warn_at.to_vec() }
}

#[test]
fn the_budget_counts_this_years_discount_less_returns_and_warns_at_each_mark() {
    let (mut s, owner, vid) = shop();
    let t = today();
    let (label, start, end) = year_of(s.conn(), t).unwrap();

    // No budget yet: the discount is still counted, nothing warns.
    let st = s.discount_budget_status(t).unwrap();
    assert!(!st.budget.is_set());
    assert_eq!((st.used(), st.mark(), st.used_bps(), st.carried_from.clone()), (Paise::ZERO, 0, None, None));
    assert_eq!((st.label.as_str(), st.year_start, st.year_end), (label.as_str(), start, end));

    // Only the owner sets it, and never in the accountant's session.
    s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = s.sign_in_pin("1357").unwrap();
    assert!(matches!(s.set_discount_budget(&cashier, &budget(1_000, 0, &[75, 90, 100])), Err(StoreError::NeedsApproval(_))));
    s.set_read_only(true);
    assert!(s.set_discount_budget(&owner, &budget(1_000, 0, &[75, 90, 100])).is_err());
    s.set_read_only(false);
    assert!(s.set_discount_budget(&owner, &budget(-5, 0, &[75])).is_err());
    assert!(s.set_discount_budget(&owner, &budget(0, 5_001, &[75])).is_err(), "at most half of sales");
    assert!(s.set_discount_budget(&owner, &budget(1_000, 0, &[80])).is_err(), "marks are 75, 90, 100");
    assert_eq!(s.set_discount_budget(&owner, &budget(1_000, 0, &[100, 75, 90, 90])).unwrap(), label);
    let (b, carried) = s.discount_budget(start).unwrap();
    assert_eq!((b.amount, b.warn_at.clone(), carried), (rs(1_000), vec![75, 90, 100], None));

    // ₹300 off two pieces: 30% of the budget, below the first mark.
    let first = sell(&mut s, &owner, vid, 2, 300, 0);
    let st = s.discount_budget_status(t).unwrap();
    assert_eq!((st.given, st.used(), st.gross), (rs(300), rs(300), rs(4_000)));
    assert_eq!((st.amount_used_bps(), st.mark(), st.left()), (Some(3_000), 0, Some(rs(700))));

    // ₹500 off the next bill as a whole: 80%, past 75%.
    sell(&mut s, &owner, vid, 1, 0, 500);
    let st = s.discount_budget_status(t).unwrap();
    assert_eq!((st.used(), st.mark()), (rs(800), 75));
    assert_eq!(s.discount_totals(start, t).unwrap().discount, st.given, "the same discount Discount Watch shows for the year");

    // Home shows the mark once; the owner having seen it is kept per year.
    assert_eq!(s.budget_mark_seen(start), 0);
    assert!(s.see_budget_mark(&cashier, start, 75).is_err());
    s.see_budget_mark(&owner, start, 75).unwrap();
    s.see_budget_mark(&owner, start, 0).unwrap();
    assert_eq!(s.budget_mark_seen(start), 75, "seeing a lower mark never lowers it");

    // A cancelled bill is left out.
    let gone = sell(&mut s, &owner, vid, 1, 400, 0);
    s.cancel_bill(&owner, gone, &OwnerOverride { owner: owner.clone(), reason: "Wrong items scanned".into() }).unwrap();
    assert_eq!(s.discount_budget_status(t).unwrap().used(), rs(800));

    // One of the first bill's two pieces comes back: half its ₹300 discount returns too.
    let line = s.return_info(first).unwrap().lines[0].line_id;
    s.post_return(&owner, &ReturnRequest { invoice_id: first, lines: vec![(line, Qty::ONE)], reason: "Size does not fit".into(), destination: Destination::Available, settlement: Settlement::Refund(PaymentMode::Cash), client_key: new_client_key(), late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new() })
        .unwrap();
    let st = s.discount_budget_status(t).unwrap();
    assert_eq!((st.given, st.returned, st.used(), st.gross), (rs(800), rs(150), rs(650), rs(4_000)));
    assert_eq!((st.mark(), st.rate_bps()), (0, 1_625));

    // Over the budget: past every mark, and the left amount goes below zero. Sales go on.
    sell(&mut s, &owner, vid, 2, 500, 0);
    let st = s.discount_budget_status(t).unwrap();
    assert_eq!((st.used(), st.mark(), st.left()), (rs(1_150), 100, Some(rs(-150))));

    // Changing the budget starts Home's warnings again, and only the ticked marks warn.
    s.set_discount_budget(&owner, &budget(2_000, 0, &[90])).unwrap();
    assert_eq!(s.budget_mark_seen(start), 0);
    assert_eq!(s.discount_budget_status(t).unwrap().mark(), 0, "57% is short of the only mark, 90%");

    // A share of sales instead: at most 5% of ₹8,000 at listed price allows ₹400.
    s.set_discount_budget(&owner, &budget(0, 500, &[75, 90, 100])).unwrap();
    let st = s.discount_budget_status(t).unwrap();
    assert_eq!((st.gross, st.allowed_so_far(), st.amount_used_bps(), st.left(), st.expected()), (rs(8_000), Some(rs(400)), None, None, None));
    assert_eq!((st.rate_bps(), st.pct_used_bps(), st.mark()), (1_438, Some(28_760), 100));

    // Both: the fuller one decides the warnings.
    s.set_discount_budget(&owner, &budget(10_000, 2_000, &[75, 90, 100])).unwrap();
    let st = s.discount_budget_status(t).unwrap();
    assert_eq!((st.amount_used_bps(), st.pct_used_bps(), st.used_bps(), st.mark()), (Some(1_150), Some(7_190), Some(7_190), 0));

    // Clearing both means no budget this year.
    s.set_discount_budget(&owner, &budget(0, 0, &[75, 90, 100])).unwrap();
    assert!(!s.discount_budget_status(t).unwrap().budget.is_set());
    healthy(&s);
}

#[test]
fn a_year_without_its_own_budget_carries_the_last_one_over() {
    let (mut s, owner, _) = shop();
    let t = today();
    let (label, start, end) = year_of(s.conn(), t).unwrap();
    s.set_discount_budget(&owner, &budget(50_000, 0, &[90, 100])).unwrap();

    // Next year has no budget of its own: this year's carries over, named.
    let next_day = end + Duration::days(1);
    let st = s.discount_budget_status(next_day).unwrap();
    assert_eq!((st.year_start, st.budget.amount, st.budget.warn_at.clone()), (next_day, rs(50_000), vec![90, 100]));
    assert_eq!(st.carried_from, Some(label.clone()));
    assert_eq!(s.discount_budget(next_day).unwrap().1, Some(start));

    // A year with none of its own before any budget was set has none.
    let before = start - Duration::days(1);
    assert!(!s.discount_budget_status(before).unwrap().budget.is_set());

    // An empty budget set for next year stops the carry-over.
    s.conn()
        .execute("INSERT INTO discount_budgets(year_start, amount, pct_bps, warn_at, set_at) VALUES (?1, 0, 0, '75,90,100', '')", [fmt_date(next_day)])
        .unwrap();
    let st = s.discount_budget_status(next_day).unwrap();
    assert!(!st.budget.is_set());
    assert_eq!(st.carried_from, None);
}

#[test]
fn the_pace_follows_last_years_sales_when_the_shop_has_a_whole_year_of_them() {
    let (mut s, owner, vid) = shop();
    let t = today();
    let (_, start, end) = year_of(s.conn(), t).unwrap();
    let days = (end - start).whole_days() + 1;
    let passed = (t - start).whole_days() + 1;
    s.set_discount_budget(&owner, &budget(10_000, 0, &[75, 90, 100])).unwrap();

    // No earlier bills: the pace is the share of the year's days passed.
    let st = s.discount_budget_status(t).unwrap();
    assert!(!st.season_from_last_year);
    assert_eq!(st.season_bps, retail_domain::money::div_round(passed as i128 * 10_000, days as i128));
    assert_eq!(st.expected(), Some(rs(10_000).mul_bps(st.season_bps)));

    // Bills over last year, starting on its first day: one piece before this day last
    // year's date, three on its last day. A quarter of last year's sales were made by
    // today's date (on a year's last day, all of them were).
    if t == end {
        return;
    }
    let last_start = Date::from_calendar_date(start.year() - 1, start.month(), 1).unwrap();
    let a = sell(&mut s, &owner, vid, 1, 0, 0);
    sold_on(&s, a, last_start);
    let b = sell(&mut s, &owner, vid, 3, 0, 0);
    sold_on(&s, b, start - Duration::days(1));
    let st = s.discount_budget_status(t).unwrap();
    assert!(st.season_from_last_year);
    assert_eq!(st.season_bps, 2_500);
    assert_eq!(st.expected(), Some(rs(2_500)));

    // ₹1,000 off so far at a quarter of the year's sales: the year ends near ₹4,000.
    sell(&mut s, &owner, vid, 2, 1_000, 0);
    let st = s.discount_budget_status(t).unwrap();
    assert_eq!((st.used(), st.projected(), st.heading_over()), (rs(1_000), Some(rs(4_000)), false));
    s.set_discount_budget(&owner, &budget(3_000, 0, &[75, 90, 100])).unwrap();
    assert!(s.discount_budget_status(t).unwrap().heading_over());

    // A shop that started partway through last year uses days passed instead.
    sold_on(&s, a, last_start + Duration::days(40));
    let st = s.discount_budget_status(t).unwrap();
    assert!(!st.season_from_last_year);
    healthy(&s);
}

/// Item budgets (PRD §12; per category until section and category were dropped on
/// 2026-11-21): only for items on the list and only by the owner; the discount counts on the
/// item's products only, less returns; marks are the shop budget's, seen once per item;
/// carried over to next year; cleared means none.
#[test]
fn item_budgets_count_their_own_products() {
    use retail_store::details::Detail;
    let (mut s, owner, kurti) = shop();
    s.add_detail_value(&owner, Detail::Item, "Lehenga skirt").unwrap();
    let pid = s
        .create_product_listed(
            &owner,
            &ProductInput {
                sub_item: String::new(),
                item: "Saree".into(), model: "Silk".into(),
                brand: String::new(),
                department: String::new(),
                category: String::new(),
                kind: ProductKind::Saree,
                hsn: "5007".into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![],
                variants: vec![VariantInput { color: "Maroon".into(), price: rs(5_000), mrp: rs(5_500), ..Default::default() }],
            },
        )
        .unwrap();
    let saree = s.product_variants(pid).unwrap()[0].variant_id;
    s.post_opening_stock(&owner, saree, Qty::units(5), rs(3_000)).unwrap();
    s.set_discount_budget(&owner, &budget(10_000, 0, &[75, 90, 100])).unwrap();

    // Only the owner, and only an item on the list.
    s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = s.sign_in_pin("1357").unwrap();
    assert!(matches!(s.set_category_budget(&cashier, "Saree", rs(1_000), 0), Err(StoreError::NeedsApproval(_))));
    assert!(matches!(s.set_category_budget(&owner, "Lehengas and more", rs(1_000), 0), Err(StoreError::Invalid(_))));
    assert!(s.set_category_budget(&owner, "Saree", rs(1_000), 6_000).is_err(), "at most half of sales");
    assert_eq!(s.set_category_budget(&owner, " saree ", rs(1_000), 0).unwrap(), "Saree");

    // ₹300 off a saree and ₹500 off a kurti: Saree uses ₹300 of ₹1,000.
    let inv = sell(&mut s, &owner, saree, 1, 300, 0);
    sell(&mut s, &owner, kurti, 1, 500, 0);
    let cats = s.category_budgets(today()).unwrap();
    assert_eq!(cats.len(), 1);
    let sarees = &cats[0];
    assert_eq!((sarees.category.as_str(), sarees.status.used(), sarees.status.gross), ("Saree", rs(300), rs(5_000)));
    assert_eq!(sarees.status.amount_used_bps(), Some(3_000));
    assert_eq!(sarees.status.mark(), 0);
    assert_eq!(s.discount_budget_status(today()).unwrap().used(), rs(800), "the shop budget counts both");

    // ₹600 more off another saree: 90% used, the 90 mark; seen once.
    sell(&mut s, &owner, saree, 1, 600, 0);
    let sarees = s.category_budgets(today()).unwrap().remove(0);
    assert_eq!((sarees.status.used(), sarees.status.mark()), (rs(900), 90));
    let start = sarees.status.year_start;
    assert_eq!(s.category_mark_seen(start, &sarees.key), 0);
    s.see_category_mark(&owner, start, &sarees.key, 90).unwrap();
    assert_eq!(s.category_mark_seen(start, &sarees.key), 90);

    // The first saree comes back: its ₹300 is taken off.
    let line = s.return_info(inv).unwrap().lines[0].line_id;
    s.post_return(&owner, &ReturnRequest { invoice_id: inv, lines: vec![(line, Qty::ONE)], reason: "Changed mind".into(), destination: Destination::Available, settlement: Settlement::Refund(PaymentMode::Cash), client_key: new_client_key(), late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new() }).unwrap();
    let sarees = s.category_budgets(today()).unwrap().remove(0);
    assert_eq!((sarees.status.used(), sarees.status.gross), (rs(600), rs(5_000)));

    // A share of sales too: 12% of ₹5,000 used against 10% allowed.
    s.set_category_budget(&owner, "Saree", rs(1_000), 1_000).unwrap();
    let sarees = s.category_budgets(today()).unwrap().remove(0);
    assert_eq!(sarees.status.pct_used_bps(), Some(12_000));
    assert_eq!(s.category_mark_seen(start, &sarees.key), 0, "changing the budget starts the marks again");

    // Carried over to next year, and cleared means none.
    let (_, _, end) = year_of(s.conn(), today()).unwrap();
    let next = s.category_budgets(end + Duration::days(1)).unwrap();
    assert_eq!(next.len(), 1);
    assert!(next[0].status.carried_from.is_some() && next[0].status.used() == Paise::ZERO);
    s.set_category_budget(&owner, "Saree", Paise::ZERO, 0).unwrap();
    assert!(s.category_budgets(today()).unwrap().is_empty());
    healthy(&s);
}
