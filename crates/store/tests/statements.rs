//! Profit and loss and balance sheet for the accountant (PRD §19.2), read from the journals,
//! Discount Watch (PRD §12), read from bill lines, and an item's stock history (PRD §10.1).

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::Store;
use retail_store::adjust::{AdjustReason, CountLine};
use retail_store::cuts::ItemCut;
use retail_store::reports::DiscountGroup;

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

fn product(s: &mut Store, owner: &User, name: &str, kind: ProductKind) -> i64 {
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
                hsn: "620444".into(),
                unit: if kind == ProductKind::Fabric { "MTR".into() } else { "PCS".into() },
                reorder_level: 0,
                attributes: vec![],
                variants: vec![VariantInput { size: "M".into(), color: "Teal".into(), price: rs(949), mrp: rs(1_199), ..Default::default() }],
            },
        )
        .unwrap();
    s.product_variants(pid).unwrap()[0].variant_id
}

/// A shop with 10 kurtis bought on a vendor bill at ₹520 + 5% GST.
fn setup() -> (Store, User, i64) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let vid = product(&mut s, &owner, "Kurti", ProductKind::Garment);
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "METRO APPAREL".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: "MA-1".into(),
        bill_date: retail_store::clock::today(),
        received_date: retail_store::clock::today(),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(10), rate: rs(520), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
    };
    let bill = s.save_purchase_draft(&owner, None, &draft).unwrap();
    s.post_purchase(&owner, bill, &[]).unwrap();
    (s, owner, vid)
}

fn sell(s: &mut Store, owner: &User, vid: i64, qty: i64, allow_short: bool) {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::None, rate_override_bps: None }],
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let stock_override = allow_short.then(|| OwnerOverride { owner: owner.clone(), reason: "Stock on the shelf, not counted yet".into() });
    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override, tailoring_order_id: None, advance_applied: Paise::ZERO };
    s.finalize_sale(owner, &cart, &co).unwrap();
}

fn amount(lines: &[retail_store::reports::StatementLine], code: &str) -> Paise {
    lines.iter().find(|l| l.code == code).map(|l| l.amount).unwrap_or_default()
}

#[test]
fn profit_is_sales_less_cost_and_expenses() {
    let (mut s, owner, vid) = setup();
    sell(&mut s, &owner, vid, 2, false);
    s.record_expense(&owner, acct::PACKING, PaymentMode::Cash, rs(150), "Carry bags").unwrap();
    healthy(&s);

    let pl = s.profit_and_loss(today(), today()).unwrap();
    let sales = -s.account_balance(acct::SALES).unwrap();
    assert!(sales.0 > 0);
    assert_eq!(amount(&pl.income, acct::SALES), sales);
    assert_eq!(amount(&pl.expenses, acct::COGS), rs(1_040), "2 kurtis at ₹520 cost");
    assert_eq!(amount(&pl.expenses, acct::PACKING), rs(150));
    assert_eq!(pl.total_expenses, rs(1_190));
    assert_eq!(pl.profit, pl.total_income - rs(1_190));
    // No GST, stock, or cash accounts on the profit and loss.
    assert!(pl.income.iter().chain(&pl.expenses).all(|l| l.code.starts_with(['4', '5', '6'])));

    // A period with no journals is empty.
    let yesterday = today().previous_day().unwrap();
    let before = s.profit_and_loss(yesterday, yesterday).unwrap();
    assert!(before.income.is_empty() && before.expenses.is_empty() && before.profit.is_zero());
}

#[test]
fn balance_sheet_balances_with_profit_to_date() {
    let (mut s, owner, vid) = setup();
    let bs = s.balance_sheet(today()).unwrap();
    assert!(bs.balances());
    assert_eq!(amount(&bs.assets, acct::INVENTORY), rs(5_200));
    assert!(amount(&bs.liabilities, acct::PAYABLES).0 > 0, "vendor not paid yet");

    sell(&mut s, &owner, vid, 3, false);
    s.record_expense(&owner, acct::RENT, PaymentMode::Cash, rs(400), "").unwrap();
    let bs = s.balance_sheet(today()).unwrap();
    assert!(bs.balances(), "assets {} vs liabilities {} + owner {}", bs.total_assets, bs.total_liabilities, bs.total_equity);
    assert_eq!(bs.profit_to_date, s.profit_and_loss(today(), today()).unwrap().profit);
    assert_eq!(amount(&bs.assets, acct::INVENTORY), rs(3_640));
    assert_eq!(bs.total_assets, bs.assets.iter().map(|l| l.amount).sum());
    // No income or expense lines on the balance sheet itself.
    assert!(bs.assets.iter().chain(&bs.liabilities).chain(&bs.equity).all(|l| l.code.starts_with(['1', '2', '3'])));

    // Before the shop started there is nothing.
    let empty = s.balance_sheet(today().previous_day().unwrap()).unwrap();
    assert!(empty.assets.is_empty() && empty.total_assets.is_zero() && empty.balances());
}

/// Sells `qty` with ₹`off` off the bill for `reason`; returns the bill id.
fn sell_with_discount(s: &mut Store, owner: &User, vid: i64, qty: i64, off: i64, reason: &str) -> i64 {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::None, rate_override_bps: None }],
        bill_discount: rs(off).0,
        discount_reason: reason.into(),
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    s.finalize_sale(owner, &cart, &co).unwrap().invoice_id
}

#[test]
fn discount_watch_groups_by_reason_cashier_and_category() {
    let (mut s, owner, vid) = setup();
    sell(&mut s, &owner, vid, 1, false); // ₹949, no discount
    sell_with_discount(&mut s, &owner, vid, 2, 98, "Regular customer"); // ₹1,898 less ₹98
    let cancelled = sell_with_discount(&mut s, &owner, vid, 1, 49, "Clearance");
    s.cancel_bill(&owner, cancelled, &OwnerOverride { owner: owner.clone(), reason: "Wrong item".into() }).unwrap();
    healthy(&s);

    let t = today();
    let all = s.discount_totals(t, t).unwrap();
    assert_eq!((all.bills, all.gross, all.discount), (2, rs(2_847), rs(98)), "cancelled bill left out");
    assert_eq!(all.rate_bps(), 344, "₹98 of ₹2,847 is 3.44%");
    assert_eq!(all.cost, rs(1_560));
    assert_eq!(all.profit(), all.taxable - rs(1_560));

    let by_reason = s.discount_watch(t, t, DiscountGroup::Reason, None).unwrap();
    let labels: Vec<&str> = by_reason.iter().map(|r| r.label.as_str()).collect();
    assert_eq!(labels, ["Regular customer", "No discount"], "biggest discount first; no Clearance from the cancelled bill");
    assert_eq!((by_reason[0].gross, by_reason[0].discount, by_reason[0].rate_bps()), (rs(1_898), rs(98), 516));
    assert!(by_reason[1].discount.is_zero());

    for g in [DiscountGroup::Reason, DiscountGroup::Cashier, DiscountGroup::Cut(ItemCut::Category)] {
        let rows = s.discount_watch(t, t, g.clone(), None).unwrap();
        assert_eq!(rows.iter().map(|r| r.gross).sum::<Paise>(), all.gross, "{g:?} adds up");
        assert_eq!(rows.iter().map(|r| r.discount).sum::<Paise>(), all.discount);
        assert_eq!(rows.iter().map(|r| r.taxable - r.cost).sum::<Paise>(), all.profit());
    }
    let by_cashier = s.discount_watch(t, t, DiscountGroup::Cashier, None).unwrap();
    assert_eq!((by_cashier.len(), by_cashier[0].label.as_str()), (1, "O"));
    let by_category = s.discount_watch(t, t, DiscountGroup::Cut(ItemCut::Category), None).unwrap();
    assert_eq!(by_category[0].label, "No category");
}

#[test]
fn stock_history_lists_every_movement_with_a_running_balance() {
    let (mut s, owner, vid) = setup();
    sell(&mut s, &owner, vid, 2, false);
    let bill = sell_with_discount(&mut s, &owner, vid, 1, 0, "");
    s.cancel_bill(&owner, bill, &OwnerOverride { owner: owner.clone(), reason: "Wrong size".into() }).unwrap();
    s.post_stock_adjustment(&owner, &[CountLine { variant_id: vid, expected: Qty::units(8), counted: Qty::units(7) }], AdjustReason::Count, "").unwrap();
    healthy(&s);

    let h = s.stock_history(vid).unwrap();
    let kinds: Vec<&str> = h.iter().map(|m| m.kind.as_str()).collect();
    assert_eq!(kinds, ["purchase", "sale", "sale", "sale_cancel", "adjustment"]);
    let qty: Vec<i64> = h.iter().map(|m| m.qty.0 / 1000).collect();
    assert_eq!(qty, [10, -2, -1, 1, -1]);
    let bal: Vec<i64> = h.iter().map(|m| m.balance.0 / 1000).collect();
    assert_eq!(bal, [10, 8, 7, 8, 7]);
    assert_eq!(h.last().unwrap().balance, s.variant(vid).unwrap().on_hand);
    assert_eq!(h.iter().map(|m| m.value).sum::<Paise>(), s.account_balance(acct::INVENTORY).unwrap());

    assert_eq!((h[0].doc_number.as_str(), h[0].party.as_str()), ("MA-1", "METRO APPAREL"));
    assert!(h[1].doc_number.starts_with("INV/"));
    assert_eq!(h[3].doc_number, h[2].doc_number, "cancel points at the cancelled bill");
    assert!(h[4].doc_number.starts_with("ADJ/"));
    assert!(h.iter().all(|m| m.user == "O"));

    // Another item has no history.
    assert!(s.stock_history(vid + 999).unwrap().is_empty());
}

#[test]
fn day_book_and_cash_book_follow_the_journals() {
    let (mut s, owner, vid) = setup();
    let t = today();
    sell(&mut s, &owner, vid, 1, false); // ₹949 cash in
    s.record_expense(&owner, acct::PACKING, PaymentMode::Cash, rs(150), "Carry bags").unwrap();
    healthy(&s);

    let book = s.day_book(t, t).unwrap();
    let types: Vec<&str> = book.iter().map(|e| e.doc_type.as_str()).collect();
    assert_eq!(types, ["purchase_bill", "sale", "expense"]);
    for e in &book {
        let (d, c): (Paise, Paise) = e.lines.iter().fold((Paise::ZERO, Paise::ZERO), |(d, c), l| (d + l.1, c + l.2));
        assert_eq!((d, c), (e.amount, e.amount), "{} balances", e.doc_type);
        assert!(e.lines.first().unwrap().1.0 > 0, "debits listed first");
    }
    assert_eq!(book[2].amount, rs(150));
    assert_eq!(book[2].user, "O");

    let (opening, cash) = s.cash_book(acct::CASH, t, t).unwrap();
    assert!(opening.is_zero());
    assert_eq!(cash.len(), 2, "the vendor bill moved no cash");
    assert_eq!((cash[0].money_in, cash[0].money_out, cash[0].balance), (rs(949), Paise::ZERO, rs(949)));
    assert_eq!((cash[1].money_in, cash[1].money_out, cash[1].balance), (Paise::ZERO, rs(150), rs(799)));
    assert_eq!(cash[1].balance, s.account_balance(acct::CASH).unwrap());

    // Tomorrow's book opens with today's closing cash and has nothing in it.
    let tomorrow = t.next_day().unwrap();
    let (opening, lines) = s.cash_book(acct::CASH, tomorrow, tomorrow).unwrap();
    assert_eq!((opening, lines.len()), (rs(799), 0));
    assert!(s.day_book(tomorrow, tomorrow).unwrap().is_empty());
}

fn vendor_bill(s: &mut Store, owner: &User, vendor: i64, vid: i64, no: &str, days_ago: i64, qty: i64) {
    let day = today() - time::Duration::days(days_ago);
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: no.into(),
        bill_date: day,
        received_date: day,
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(qty), rate: rs(100), discount_bps: 0, gst_rate_bps: 0, ..Default::default() }],
    };
    let id = s.save_purchase_draft(owner, None, &draft).unwrap();
    s.post_purchase(owner, id, &[]).unwrap();
}

#[test]
fn dues_ageing_clears_oldest_bills_first() {
    let (mut s, owner, vid) = setup();
    let v = s.save_vendor(&owner, None, &VendorInput { name: "SILK HOUSE".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    vendor_bill(&mut s, &owner, v, vid, "SH-1", 100, 10); // ₹1,000
    vendor_bill(&mut s, &owner, v, vid, "SH-2", 40, 5); // ₹500
    vendor_bill(&mut s, &owner, v, vid, "SH-3", 5, 3); // ₹300
    s.pay_vendor(&owner, v, PaymentMode::Cash, rs(1_200), "").unwrap();
    healthy(&s);

    let rows = s.dues_ageing(true, today()).unwrap();
    let silk = rows.iter().find(|r| r.party_id == v).unwrap();
    // ₹1,200 paid clears SH-1 and ₹200 of SH-2.
    assert_eq!(silk.total, rs(600));
    assert_eq!(silk.buckets, [rs(300), rs(300), Paise::ZERO, Paise::ZERO]);
    assert_eq!(silk.oldest_days, 40);
    assert_eq!(silk.total, s.vendor(v).unwrap().payable, "matches the vendor's dues");
    // The setup's unpaid ₹5,460 bill from today is the other row; oldest first.
    assert_eq!(rows[0].party_id, v);
    assert_eq!(rows.iter().map(|r| r.total).sum::<Paise>(), -s.account_balance(acct::PAYABLES).unwrap());

    // Customer dues: a ₹949 bill with ₹500 paid, then ₹200 collected later.
    let cust = s.save_customer(&owner, None, &retail_store::parties::CustomerInput { name: "Asha".into(), phone: "9876543210".into(), ..Default::default() }).unwrap();
    let v2 = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v2.display_name(), hsn: v2.hsn, is_service: false, unit_price: v2.price.0, qty: Qty::units(1).0, discount: CartDiscount::None, rate_override_bps: None }],
        customer: Some(retail_store::sales::CartCustomer { id: Some(cust), name: "Asha".into(), phone: "9876543210".into(), ..Default::default() }),
        ..Default::default()
    };
    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, rs(500))], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    s.finalize_sale(&owner, &cart, &co).unwrap();
    s.receive_due(&owner, cust, PaymentMode::Cash, rs(200), "").unwrap();
    healthy(&s);
    let later = today() + time::Duration::days(45);
    let c = s.dues_ageing(false, later).unwrap();
    assert_eq!(c.len(), 1);
    assert_eq!((c[0].name.as_str(), c[0].total, c[0].buckets[1], c[0].oldest_days), ("Asha", rs(249), rs(249), 45));
    assert_eq!(c[0].total, s.account_balance(acct::RECEIVABLES).unwrap());
}

#[test]
fn item_sales_net_returns_and_rank_best_first() {
    let (mut s, owner, vid) = setup();
    s.add_detail_value(&owner, retail_store::details::Detail::Category, "Sarees").unwrap();
    let saree = {
        let pid = s
            .create_product_listed(
                &owner,
                &ProductInput {
                    sub_item: String::new(),
                    item: "Saree".into(), model: String::new(),
                    brand: String::new(),
                    department: String::new(),
                    category: "Sarees".into(),
                    kind: ProductKind::Saree,
                    hsn: "5007".into(),
                    unit: "PCS".into(),
                    reorder_level: 0,
                    attributes: vec![],
                    variants: vec![VariantInput { size: String::new(), color: "Red".into(), price: rs(4_200), mrp: rs(4_500), ..Default::default() }],
                },
            )
            .unwrap();
        s.product_variants(pid).unwrap()[0].variant_id
    };
    sell(&mut s, &owner, vid, 3, false);
    sell(&mut s, &owner, saree, 1, true);
    healthy(&s);
    let t = today();
    let rows = s.item_sales(t, t, ItemCut::Item, None).unwrap();
    assert_eq!(rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Saree", "Kurti"], "best first by sales");
    let kurti = &rows[1];
    assert_eq!((kurti.sold, kurti.returned, kurti.cost), (Qty::units(3), Qty::ZERO, rs(1_560)));
    let by_v = s.item_sales(t, t, ItemCut::Variant, None).unwrap();
    assert_eq!(by_v[1].detail, "M TEAL");
    // Totals agree with the profit and loss.
    let pl = s.profit_and_loss(t, t).unwrap();
    assert_eq!(rows.iter().map(|r| r.sales).sum::<Paise>(), -s.account_balance(acct::SALES).unwrap());
    assert_eq!(rows.iter().map(|r| r.cost).sum::<Paise>(), pl.expenses.iter().find(|l| l.code == acct::COGS).unwrap().amount);
}

#[test]
fn purchases_by_vendor_match_input_gst() {
    let (mut s, owner, vid) = setup();
    let v = s.save_vendor(&owner, None, &VendorInput { name: "SILK HOUSE".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    vendor_bill(&mut s, &owner, v, vid, "SH-1", 0, 10); // ₹1,000, no GST
    vendor_bill(&mut s, &owner, v, vid, "SH-0", 400, 1); // outside the period
    s.pay_vendor(&owner, v, PaymentMode::Cash, rs(300), "").unwrap();
    healthy(&s);
    let t = today();
    let rows = s.purchases_by_vendor(t, t).unwrap();
    assert_eq!(rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["METRO APPAREL", "SILK HOUSE"]);
    let silk = &rows[1];
    assert_eq!((silk.bills, silk.taxable, silk.tax, silk.total, silk.paid), (1, rs(1_000), Paise::ZERO, rs(1_000), rs(300)));
    let metro = &rows[0];
    assert_eq!((metro.bills, metro.taxable, metro.tax), (1, rs(5_200), rs(260)));
    let (taxable, tax) = s.purchase_gst(t, t).unwrap();
    assert_eq!((rows.iter().map(|r| r.taxable).sum::<Paise>(), rows.iter().map(|r| r.tax).sum::<Paise>()), (taxable, tax));
}

#[test]
fn returns_and_cancellations_are_listed_apart() {
    use retail_store::returns::{Destination, ReturnRequest, Settlement};
    let (mut s, owner, vid) = setup();
    sell(&mut s, &owner, vid, 2, false);
    let kept = s.invoices("", Some(today()), None, 1).unwrap()[0].id;
    let line = s.return_info(kept).unwrap().lines[0].line_id;
    s.post_return(
        &owner,
        &ReturnRequest {
            invoice_id: kept,
            lines: vec![(line, Qty::units(1))],
            reason: "Size does not fit".into(),
            destination: Destination::Available,
            settlement: Settlement::Refund(PaymentMode::Cash),
            client_key: new_client_key(),
            late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
        },
    )
    .unwrap();
    let bill = sell_with_discount(&mut s, &owner, vid, 1, 0, "");
    s.cancel_bill(&owner, bill, &OwnerOverride { owner: owner.clone(), reason: "Wrong colour".into() }).unwrap();
    let vendor = s.vendors("Metro").unwrap()[0].id;
    s.post_purchase_return(&owner, vendor, &[retail_store::purchase::PurchaseReturnLine { variant_id: vid, qty: Qty::units(1), rate: rs(520), gst_rate_bps: 500 }], "Torn seam", None).unwrap();
    healthy(&s);

    let t = today();
    let mut ev = s.returns_and_cancellations(t, t).unwrap();
    // Newest first; these all happened within the same second, so sort by kind to compare.
    ev.sort_by(|a, b| b.kind.cmp(&a.kind));
    let kinds: Vec<&str> = ev.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, ["vendor_return", "return", "cancel"]);
    ev.swap(1, 2);
    assert_eq!((ev[0].party.as_str(), ev[0].reason.as_str(), ev[0].settlement.as_str()), ("METRO APPAREL", "Torn seam", "reduce_payable"));
    assert_eq!((ev[1].reason.as_str(), ev[1].settlement.as_str()), ("Wrong colour", "cash"));
    assert_eq!(ev[1].amount, rs(949));
    assert!(ev[2].number.starts_with("CN/") || !ev[2].number.is_empty());
    assert!(ev[2].against.starts_with("INV/"));
    assert_eq!(ev[2].reason, "Size does not fit");
    assert!(ev.iter().all(|e| e.user == "O"));
    assert!(s.returns_and_cancellations(t.next_day().unwrap(), t.next_day().unwrap()).unwrap().is_empty());
}

#[test]
fn expenses_and_payments_by_mode() {
    let (mut s, owner, vid) = setup();
    sell(&mut s, &owner, vid, 1, false); // ₹949 cash
    s.record_expense(&owner, acct::RENT, PaymentMode::Bank, rs(8_000), "November").unwrap();
    s.record_expense(&owner, acct::PACKING, PaymentMode::Cash, rs(150), "Bags").unwrap();
    s.record_expense(&owner, acct::PACKING, PaymentMode::Cash, rs(50), "Tape").unwrap();
    healthy(&s);
    let t = today();
    let ex = s.expenses_by_head(t, t).unwrap();
    assert_eq!(ex, vec![("Rent".to_string(), 1, rs(8_000)), ("Packing material".to_string(), 2, rs(200))]);

    let modes = s.payments_by_mode(t, t).unwrap();
    let cash = modes.iter().find(|m| m.mode == "cash").unwrap();
    assert_eq!((cash.money_in, cash.money_out), (rs(949), rs(200)));
    assert_eq!(cash.money_in - cash.money_out, s.account_balance(acct::CASH).unwrap());
    let bank = modes.iter().find(|m| m.mode == "bank").unwrap();
    assert_eq!((bank.money_in, bank.money_out, bank.parts.len()), (Paise::ZERO, rs(8_000), 1));
    assert!(modes.iter().all(|m| m.mode != "card"), "unused modes left out");
}

#[test]
fn stock_corrections_and_own_use_are_listed_with_items_and_cost() {
    let (mut s, owner, vid) = setup();
    let dupatta = product(&mut s, &owner, "Dupatta", ProductKind::Garment);
    let counted = s
        .post_stock_adjustment(
            &owner,
            &[CountLine { variant_id: vid, expected: Qty::units(10), counted: Qty::units(9) }, CountLine { variant_id: dupatta, expected: Qty::ZERO, counted: Qty::ZERO }],
            AdjustReason::Damaged,
            "Torn",
        ).unwrap();
    let gift = s.post_own_use(&owner, &[(vid, Qty::units(2))], retail_store::ownuse::OwnUseReason::Gift, "Diwali gift").unwrap();
    healthy(&s);

    let mut list = s.stock_write_offs(today(), today()).unwrap();
    assert_eq!(list.len(), 2);
    // Both were made in the same second; put the gift first to check each.
    list.sort_by_key(|d| d.is_correction());
    assert_eq!(list[0].number, gift.number);
    assert_eq!(list[0].kind, "gift");
    assert!(!list[0].is_correction());
    assert_eq!(list[0].note, "Diwali gift");
    assert_eq!(list[0].items, vec![("Kurti · M · TEAL".to_string(), Qty::units(-2))]);
    assert_eq!(list[0].value_down, rs(1_040));
    assert_eq!(list[0].user, "O");

    assert_eq!(list[1].number, counted.number);
    assert_eq!(list[1].kind, "damaged");
    assert!(list[1].is_correction());
    assert_eq!(list[1].items, vec![("Kurti · M · TEAL".to_string(), Qty::units(-1))]);
    assert_eq!(list[1].value_down, counted.value_down);
    assert_eq!(list[1].value_down, rs(520));
    assert_eq!(list[1].itc_to_reverse, counted.itc_to_reverse);

    // The dupatta's count did not change, so it is left out. Other days are not listed.
    let yesterday = today() - time::Duration::days(1);
    assert!(s.stock_write_offs(yesterday, yesterday).unwrap().is_empty());
}

#[test]
fn vendor_cost_history_lists_each_rate_paid_newest_first() {
    let (mut s, owner, vid) = setup();
    let other = s.save_vendor(&owner, None, &VendorInput { name: "SURAT TEXTILES".into(), state_code: "24".into(), ..Default::default() }).unwrap();
    let day = today() - time::Duration::days(3);
    let draft = PurchaseDraft {
        vendor_id: other,
        supplier_bill_no: "ST-9".into(),
        bill_date: day,
        received_date: day,
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(4), rate: rs(500), discount_bps: 1_000, gst_rate_bps: 500, ..Default::default() }],
    };
    let id = s.save_purchase_draft(&owner, None, &draft).unwrap();
    s.post_purchase(&owner, id, &[]).unwrap();
    // A draft bill is not a cost paid yet.
    let mut d2 = draft.clone();
    d2.supplier_bill_no = "ST-10".into();
    s.save_purchase_draft(&owner, None, &d2).unwrap();
    healthy(&s);

    let h = s.vendor_cost_history(vid).unwrap();
    assert_eq!(h.len(), 2);
    assert_eq!(h[0].vendor, "METRO APPAREL");
    assert_eq!(h[0].net_rate, rs(520));
    assert_eq!(h[0].qty, Qty::units(10));
    assert_eq!(h[1].vendor, "SURAT TEXTILES");
    assert_eq!(h[1].supplier_bill_no, "ST-9");
    assert_eq!(h[1].rate, rs(500));
    assert_eq!(h[1].discount_bps, 1_000);
    assert_eq!(h[1].net_rate, rs(450));
    assert_eq!(h[1].gst_rate_bps, 500);
}

#[test]
fn customer_and_vendor_statements_run_to_their_dues() {
    use retail_store::returns::{Destination, ReturnRequest, Settlement};
    let (mut s, owner, vid) = setup();
    // Vendor: an older ₹1,000 bill and old dues of ₹300, today's ₹5,460 bill from the setup,
    // ₹1,200 paid, and one kurti (₹546 with GST) sent back.
    let metro = s.vendors("Metro").unwrap()[0].id;
    vendor_bill(&mut s, &owner, metro, vid, "MA-0", 20, 10);
    s.add_opening_balance(&owner, "vendor", metro, rs(300), "2025 khata").unwrap();
    s.pay_vendor(&owner, metro, PaymentMode::Bank, rs(1_200), "Cheque 4411").unwrap();
    s.post_purchase_return(&owner, metro, &[retail_store::purchase::PurchaseReturnLine { variant_id: vid, qty: Qty::units(1), rate: rs(520), gst_rate_bps: 500 }], "Torn seam", None).unwrap();

    // Customer: old dues ₹100, a ₹1,898 bill with ₹500 paid, ₹200 collected, one kurti returned against dues.
    let cust = s.save_customer(&owner, None, &retail_store::parties::CustomerInput { name: "Asha".into(), phone: "9876543210".into(), ..Default::default() }).unwrap();
    s.add_opening_balance(&owner, "customer", cust, rs(100), "").unwrap();
    let v2 = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v2.display_name(), hsn: v2.hsn, is_service: false, unit_price: v2.price.0, qty: Qty::units(2).0, discount: CartDiscount::None, rate_override_bps: None }],
        customer: Some(retail_store::sales::CartCustomer { id: Some(cust), name: "Asha".into(), phone: "9876543210".into(), ..Default::default() }),
        ..Default::default()
    };
    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Upi, rs(500))], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    let sale = s.finalize_sale(&owner, &cart, &co).unwrap();
    s.receive_due(&owner, cust, PaymentMode::Cash, rs(200), "").unwrap();
    let bill = s.invoices("", Some(today()), None, 1).unwrap()[0].id;
    let line = s.return_info(bill).unwrap().lines[0].line_id;
    s.post_return(
        &owner,
        &ReturnRequest {
            invoice_id: bill,
            lines: vec![(line, Qty::units(1))],
            reason: "Size does not fit".into(),
            destination: Destination::Available,
            settlement: Settlement::ReduceDues,
            client_key: new_client_key(),
            late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
        },
    )
    .unwrap();
    healthy(&s);
    let _ = sale;

    let t = today();
    let year_ago = t - time::Duration::days(365);
    let c = s.party_statement(false, cust, year_ago, t).unwrap();
    assert_eq!(c.opening, Paise::ZERO);
    let kinds: Vec<&str> = c.entries.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, ["opening", "bill", "payment", "return"]);
    assert_eq!((c.entries[1].charged, c.entries[1].paid), (rs(1_898), rs(500)));
    assert_eq!(c.entries[1].detail, "upi");
    assert!(c.entries[3].number.starts_with("CN"));
    assert_eq!(c.entries[3].paid, rs(949));
    assert_eq!(c.entries[3].balance, c.closing);
    assert_eq!(c.closing, rs(100 + 1_898 - 500 - 200 - 949));
    assert_eq!(c.closing, s.customer(cust).unwrap().dues, "matches the customer's dues");

    let v = s.party_statement(true, metro, year_ago, t).unwrap();
    assert_eq!(v.entries.first().map(|e| e.number.as_str()), Some("MA-0"), "the older bill comes first");
    assert_eq!(v.closing, s.vendor(metro).unwrap().payable, "matches the vendor's dues");
    assert_eq!(v.closing, rs(1_000 + 5_460 + 300 - 1_200 - 546));
    let pay = v.entries.iter().find(|e| e.kind == "payment").unwrap();
    assert_eq!((pay.paid, pay.detail.as_str()), (rs(1_200), "bank · Cheque 4411"));
    let ret = v.entries.iter().find(|e| e.kind == "return").unwrap();
    assert_eq!((ret.paid, ret.detail.as_str()), (rs(546), "Torn seam"));

    // From today only: the older bill is carried into the opening balance.
    let today_only = s.party_statement(true, metro, t, t).unwrap();
    assert_eq!(today_only.opening, rs(1_000));
    assert_eq!(today_only.closing, v.closing);
    assert!(today_only.entries.iter().all(|e| e.date == retail_store::clock::fmt_date(t)));
}

#[test]
fn dues_collected_count_as_takings_but_returns_against_dues_do_not() {
    use retail_store::returns::{Destination, ReturnRequest, Settlement};
    let (mut s, owner, vid) = setup();
    let cust = s.save_customer(&owner, None, &retail_store::parties::CustomerInput { name: "Asha".into(), phone: "9876543210".into(), ..Default::default() }).unwrap();
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(2).0, discount: CartDiscount::None, rate_override_bps: None }],
        customer: Some(retail_store::sales::CartCustomer { id: Some(cust), name: "Asha".into(), phone: "9876543210".into(), ..Default::default() }),
        ..Default::default()
    };
    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    s.finalize_sale(&owner, &cart, &co).unwrap();
    s.receive_due(&owner, cust, PaymentMode::Upi, rs(300), "").unwrap();
    let bill = s.invoices("", Some(today()), None, 1).unwrap()[0].id;
    let line = s.return_info(bill).unwrap().lines[0].line_id;
    let req = ReturnRequest {
        invoice_id: bill,
        lines: vec![(line, Qty::units(1))],
        reason: "Size".into(),
        destination: Destination::Available,
        settlement: Settlement::ReduceDues,
        client_key: new_client_key(),
        late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
    };
    s.post_return(&owner, &req).unwrap();
    healthy(&s);

    let day = s.day_summary(today()).unwrap();
    assert_eq!(day.due_collected, rs(300), "the ₹300 collected, not the ₹949 return");
    assert_eq!(day.upi, rs(300));
    assert_eq!(day.cash, Paise::ZERO, "the return set against dues moved no cash");
    let modes = s.payments_by_mode(today(), today()).unwrap();
    let upi = modes.iter().find(|m| m.mode == "upi").unwrap();
    assert_eq!(upi.money_in, rs(300));
    assert!(modes.iter().all(|m| m.mode != "cash" || m.money_in.is_zero()), "no cash came in");
}

#[test]
fn trial_balance_adds_up_and_each_ledger_runs_to_its_balance() {
    let (mut s, owner, vid) = setup();
    let metro = s.vendors("Metro").unwrap()[0].id;
    vendor_bill(&mut s, &owner, metro, vid, "MA-0", 10, 4); // ₹400, ten days ago
    sell(&mut s, &owner, vid, 2, false);
    s.record_expense(&owner, acct::RENT, PaymentMode::Bank, rs(12_000), "November rent").unwrap();
    s.pay_vendor(&owner, metro, PaymentMode::Cash, rs(1_000), "").unwrap();
    healthy(&s);

    let t = today();
    let tb = s.trial_balance(t).unwrap();
    let dr: Paise = tb.iter().map(|l| l.debit).sum();
    let cr: Paise = tb.iter().map(|l| l.credit).sum();
    assert_eq!(dr, cr, "debits equal credits");
    assert!(dr.0 > 0);
    for l in &tb {
        assert!(l.debit.is_zero() != l.credit.is_zero(), "{} sits in one column", l.code);
        assert_eq!(l.debit - l.credit, s.account_balance(&l.code).unwrap(), "{} matches its balance", l.code);
    }
    let codes: Vec<&str> = tb.iter().map(|l| l.code.as_str()).collect();
    assert!(codes.windows(2).all(|w| w[0] < w[1]), "by account code");
    let payables = tb.iter().find(|l| l.code == acct::PAYABLES).unwrap();
    assert_eq!(payables.credit, rs(5_460 + 400 - 1_000));
    assert!(tb.iter().any(|l| l.code == acct::RENT && l.debit == rs(12_000)));

    // Ten days ago only the older bill was in the books.
    let before = s.trial_balance(t - time::Duration::days(10)).unwrap();
    assert_eq!(before.iter().find(|l| l.code == acct::PAYABLES).map(|l| l.credit), Some(rs(400)));
    assert!(!before.iter().any(|l| l.code == acct::RENT));

    // Vendor dues ledger for today: the older bill is in the opening balance.
    let (opening, lines) = s.account_ledger(acct::PAYABLES, t, t).unwrap();
    assert_eq!(opening, -rs(400));
    assert_eq!(lines.len(), 2, "today's bill and the payment");
    assert_eq!((lines[0].doc_type.as_str(), lines[0].number.as_str(), lines[0].credit), ("purchase_bill", "MA-1", rs(5_460)));
    assert_eq!((lines[1].doc_type.as_str(), lines[1].debit, lines[1].user.as_str()), ("vendor_payment", rs(1_000), "O"));
    assert_eq!(lines[1].balance, s.account_balance(acct::PAYABLES).unwrap());

    // Sales ledger shows the bill number.
    let (_, sales) = s.account_ledger(acct::SALES, t, t).unwrap();
    assert_eq!(sales.len(), 1);
    assert!(sales[0].number.starts_with("INV"));
    assert!(sales[0].credit.0 > 0);
}
