//! Returns and exchanges: exact reversal, duplicates, damaged stock, policy windows.

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::{Store, StoreError};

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

fn setup() -> (Store, User, i64) {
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
                variants: vec![VariantInput { size: "M".into(), color: "Teal".into(), price: rs(949), mrp: rs(1_199), ..Default::default() }],
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    s.post_opening_stock(&owner, vid, Qty::units(10), rs(520)).unwrap();
    (s, owner, vid)
}

fn sell(s: &mut Store, owner: &User, vid: i64, qty: i64) -> (i64, i64, Paise) {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::Percent(1_000), rate_override_bps: None }],
        discount_reason: "Regular customer".into(),
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let sale = s
        .finalize_sale(owner, &cart, &Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap();
    let line = s.return_info(sale.invoice_id).unwrap().lines[0].line_id;
    (sale.invoice_id, line, total)
}

fn req(invoice_id: i64, line: i64, qty: i64, dest: Destination, settlement: Settlement) -> ReturnRequest {
    ReturnRequest { invoice_id, lines: vec![(line, Qty::units(qty))], reason: "Size does not fit".into(), destination: dest, settlement, client_key: new_client_key(), late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new() }
}

#[test]
fn partial_then_full_return_gives_back_exactly_what_was_paid() {
    let (mut s, owner, vid) = setup();
    let (inv, line, paid) = sell(&mut s, &owner, vid, 3);
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(7));

    let r1 = req(inv, line, 1, Destination::Available, Settlement::Refund(PaymentMode::Cash));
    let first = s.post_return(&owner, &r1).unwrap();
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(8));
    healthy(&s);

    // Retrying the same return changes nothing (S034).
    let again = s.post_return(&owner, &r1).unwrap();
    assert!(again.was_duplicate);
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(8));

    // Cannot return more than is left.
    assert!(s.post_return(&owner, &req(inv, line, 3, Destination::Available, Settlement::Refund(PaymentMode::Cash))).is_err());

    let second = s.post_return(&owner, &req(inv, line, 2, Destination::Available, Settlement::Refund(PaymentMode::Upi))).unwrap();
    assert_eq!(first.amount + second.amount, paid, "full return refunds exactly the bill total");
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(10));
    // All output GST from this bill is reversed.
    assert_eq!(s.account_balance(acct::OUTPUT_CGST).unwrap() + s.account_balance(acct::OUTPUT_SGST).unwrap(), Paise::ZERO);
    assert_eq!(s.account_balance(acct::COGS).unwrap(), Paise::ZERO);
    healthy(&s);
}

#[test]
fn damaged_returns_are_held_not_sellable() {
    let (mut s, owner, vid) = setup();
    let (inv, line, _) = sell(&mut s, &owner, vid, 1);
    s.post_return(&owner, &req(inv, line, 1, Destination::Damaged, Settlement::Refund(PaymentMode::Cash))).unwrap();
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(9), "damaged item must not be back on sale");
    let held = s.held_items().unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(s.account_balance(acct::STOCK_HELD).unwrap(), rs(520));
    healthy(&s);
    s.decide_held(&owner, held[0].id, Qty::ONE, retail_store::held::HeldAction::WriteOff, "Torn, thrown away").unwrap();
    assert_eq!(s.account_balance(acct::STOCK_HELD).unwrap(), Paise::ZERO);
    assert!(s.held_items().unwrap().is_empty());
    healthy(&s);
}

#[test]
fn exchange_credit_pays_for_the_new_bill() {
    let (mut s, owner, vid) = setup();
    let (inv, line, paid) = sell(&mut s, &owner, vid, 1);
    let r = s.post_return(&owner, &req(inv, line, 1, Destination::Available, Settlement::ExchangeCredit)).unwrap();
    assert_eq!(r.amount, paid);
    assert_eq!(s.account_balance(acct::CUSTOMER_ADVANCES).unwrap(), -paid);
    // New bill for 2 pieces, using the credit and paying the difference.
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(2).0, discount: CartDiscount::None, rate_override_bps: None }],
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    s.finalize_sale(&owner, &cart, &Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, total - paid)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: paid })
        .unwrap();
    assert_eq!(s.account_balance(acct::CUSTOMER_ADVANCES).unwrap(), Paise::ZERO);
    healthy(&s);
}

#[test]
fn policy_windows_day_7_and_day_30() {
    let (mut s, owner, vid) = setup();
    let (inv, line, _) = sell(&mut s, &owner, vid, 2);
    let today = retail_store::clock::today();
    let set_sale_day = |s: &Store, days_ago: i64| {
        let d = today - time::Duration::days(days_ago);
        s.conn()
            .execute(
                "UPDATE sales_invoices SET date = ?1, return_by = ?2, exchange_by = ?3 WHERE id = ?4",
                (retail_store::clock::fmt_date(d), retail_store::clock::fmt_date(d + time::Duration::days(7)), retail_store::clock::fmt_date(d + time::Duration::days(30)), inv),
            )
            .unwrap();
    };
    set_sale_day(&s, 7);
    s.post_return(&owner, &req(inv, line, 1, Destination::Available, Settlement::Refund(PaymentMode::Cash))).expect("day 7 return allowed");
    set_sale_day(&s, 8);
    let late = s.post_return(&owner, &req(inv, line, 1, Destination::Available, Settlement::Refund(PaymentMode::Cash)));
    assert!(matches!(late, Err(StoreError::NeedsApproval(m)) if m.contains("exchange is still possible")));
    set_sale_day(&s, 31);
    assert!(matches!(s.post_return(&owner, &req(inv, line, 1, Destination::Available, Settlement::ExchangeCredit)), Err(StoreError::NeedsApproval(_))));
    set_sale_day(&s, 30);
    let mut ok = req(inv, line, 1, Destination::Available, Settlement::ExchangeCredit);
    ok.late_override = None;
    s.post_return(&owner, &ok).expect("day 30 exchange allowed");
    // After the window it is a defect or service claim: the owner's approval and what was
    // found are not enough without saying what kind of claim it is (Returns PRD §5.3).
    let (inv2, line2, _) = sell(&mut s, &owner, vid, 1);
    s.conn().execute("UPDATE sales_invoices SET return_by = '2000-01-01', exchange_by = '2000-01-01' WHERE id = ?1", [inv2]).unwrap();
    let mut late = req(inv2, line2, 1, Destination::Damaged, Settlement::Refund(PaymentMode::Cash));
    late.late_override = Some(OwnerOverride { owner: owner.clone(), reason: "Stitching defect found after a month".into() });
    assert!(matches!(s.post_return(&owner, &late), Err(StoreError::NeedsApproval(m)) if m.contains("defect or service claim")));
    late.claim = "Stitching or fabric problem".into();
    let claim = s.post_return(&owner, &late).unwrap();
    let kind: String = s.conn().query_row("SELECT claim_kind FROM sales_returns WHERE id = ?1", [claim.id], |r| r.get(0)).unwrap();
    assert_eq!(kind, "Stitching or fabric problem");
    let audit: String = s.conn().query_row("SELECT detail FROM audit_events WHERE action = 'sale.return_outside_window'", [], |r| r.get(0)).unwrap();
    assert_eq!(audit, "Stitching or fabric problem claim: Stitching defect found after a month");
    healthy(&s);
}

#[test]
fn refund_never_exceeds_what_was_paid() {
    let (mut s, owner, vid) = setup();
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(1).0, discount: CartDiscount::None, rate_override_bps: None }],
        customer: Some(retail_store::sales::CartCustomer { name: "Ravi".into(), phone: "9811122233".into(), ..Default::default() }),
        ..Default::default()
    };
    let sale = s
        .finalize_sale(&owner, &cart, &Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, rs(300))], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap();
    assert_eq!(sale.due, rs(649));
    let line = s.return_info(sale.invoice_id).unwrap().lines[0].line_id;
    let r = s.post_return(&owner, &req(sale.invoice_id, line, 1, Destination::Available, Settlement::Refund(PaymentMode::Cash))).unwrap();
    assert_eq!(r.amount, rs(949));
    assert_eq!(r.dues_reduced, rs(649), "unpaid part is cancelled, not refunded");
    let cust = s.customer_by_phone("9811122233").unwrap().unwrap();
    assert_eq!(cust.dues, Paise::ZERO);
    assert_eq!(s.account_balance(acct::RECEIVABLES).unwrap(), Paise::ZERO);
    // Cash in the drawer: +300 from the sale, −300 refunded.
    let cash_from_sale_and_refund = s.account_balance(acct::CASH).unwrap();
    assert_eq!(cash_from_sale_and_refund, Paise::ZERO);
    healthy(&s);
}

#[test]
fn hsn_summary_nets_returns() {
    let (mut s, owner, vid) = setup();
    let (inv, line, _) = sell(&mut s, &owner, vid, 3);
    s.post_return(&owner, &req(inv, line, 1, Destination::Available, Settlement::Refund(PaymentMode::Cash))).unwrap();
    let t = retail_store::clock::today();
    let rows = s.hsn_summary(t, t).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].hsn, "620444");
    assert_eq!(rows[0].qty, Qty::units(2));
    let (sales_taxable, ret_taxable): (i64, i64) = s
        .conn()
        .query_row("SELECT (SELECT SUM(taxable) FROM sales_lines), (SELECT SUM(taxable) FROM sales_return_lines)", [], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap();
    assert_eq!(rows[0].taxable, Paise(sales_taxable - ret_taxable));
}

#[test]
fn gst_report_nets_credit_notes() {
    let (mut s, owner, vid) = setup();
    let (inv, line, _) = sell(&mut s, &owner, vid, 2);
    let t = retail_store::clock::today();
    let before: Paise = s.gst_summary(t, t).unwrap().iter().map(|r| r.cgst + r.sgst + r.igst).sum();
    s.post_return(&owner, &req(inv, line, 2, Destination::Available, Settlement::Refund(PaymentMode::Cash))).unwrap();
    let after: Paise = s.gst_summary(t, t).unwrap().iter().map(|r| r.cgst + r.sgst + r.igst).sum();
    assert!(before.0 > 0);
    assert_eq!(after, Paise::ZERO, "a full return cancels the output GST in the report");
    // The report agrees with the accounts.
    assert_eq!(after, -(s.account_balance(acct::OUTPUT_CGST).unwrap() + s.account_balance(acct::OUTPUT_SGST).unwrap() + s.account_balance(acct::OUTPUT_IGST).unwrap()));
}

/// Returns PRD §10–§11: the reason, condition, and responsibility are kept apart, and held
/// pieces are moved, put back on sale (in full or as seconds), or written off, some or all.
#[test]
fn held_items_are_decided_piece_by_piece() {
    use retail_store::held::{HeldAction, HeldState};
    let (mut s, owner, vid) = setup();
    let (inv, line, _) = sell(&mut s, &owner, vid, 3);
    let mut r = req(inv, line, 3, Destination::Repair, Settlement::Refund(PaymentMode::Cash));
    r.reason = "Stitching or fabric problem".into();
    r.condition = "Needs repair or alteration".into();
    r.responsibility = "Maker or vendor quality".into();
    let cn = s.post_return(&owner, &r).unwrap();
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(7));
    let (dest, cond, resp): (String, String, String) = s.conn().query_row("SELECT destination, condition, responsibility FROM sales_returns WHERE id = ?1", [cn.id], |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?))).unwrap();
    assert_eq!((dest.as_str(), cond.as_str(), resp.as_str()), ("inspection", "Needs repair or alteration", "Maker or vendor quality"));
    let held = s.held_items().unwrap();
    assert_eq!(held.len(), 1);
    let h = &held[0];
    assert_eq!((h.state, h.qty, h.value), (HeldState::Repair, Qty::units(3), rs(1_560)));
    assert_eq!((h.return_number.as_str(), h.reason.as_str(), h.condition.as_str()), (cn.number.as_str(), "Stitching or fabric problem", "Needs repair or alteration"));
    let repair = h.id;

    // Only the owner; not more than is held; not to the same state; the vendor needs a claim.
    s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = s.sign_in_pin("1357").unwrap();
    assert!(matches!(s.decide_held(&cashier, repair, Qty::ONE, HeldAction::BackOnSale, ""), Err(StoreError::NeedsApproval(_))));
    assert!(s.decide_held(&owner, repair, Qty::units(4), HeldAction::BackOnSale, "").is_err());
    assert!(s.decide_held(&owner, repair, Qty::ONE, HeldAction::Move(HeldState::Repair), "").is_err());
    assert!(s.decide_held(&owner, repair, Qty::ONE, HeldAction::Move(HeldState::Vendor), "").is_err());

    // One piece only needs pressing: it is split off with its share of the value.
    s.decide_held(&owner, repair, Qty::ONE, HeldAction::Move(HeldState::Cleaning), "Just creased").unwrap();
    let held = s.held_items().unwrap();
    assert_eq!(held.len(), 2);
    let cleaning = held.iter().find(|x| x.state == HeldState::Cleaning).unwrap();
    assert_eq!((cleaning.qty, cleaning.value, cleaning.note.as_str()), (Qty::ONE, rs(520), "Just creased"));
    let rest = held.iter().find(|x| x.id == repair).unwrap();
    assert_eq!((rest.qty, rest.value), (Qty::units(2), rs(1_040)));
    assert_eq!(s.account_balance(acct::STOCK_HELD).unwrap(), rs(1_560), "moving between held states moves no money");
    healthy(&s);

    // Pressed and back on sale at the full value.
    s.decide_held(&owner, cleaning.id, Qty::ONE, HeldAction::BackOnSale, "").unwrap();
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(8));
    assert_eq!(s.account_balance(acct::STOCK_HELD).unwrap(), rs(1_040));
    healthy(&s);

    // One repaired piece goes back as seconds at ₹300: ₹220 is written down.
    let loss_before = s.account_balance(acct::STOCK_ADJUSTMENT).unwrap();
    assert!(s.decide_held(&owner, repair, Qty::ONE, HeldAction::Seconds(rs(300)), "").is_err(), "seconds need a note");
    assert!(s.decide_held(&owner, repair, Qty::ONE, HeldAction::Seconds(rs(520)), "Stain").is_err(), "seconds are worth less");
    assert!(s.decide_held(&owner, repair, Qty::ONE, HeldAction::Seconds(Paise::ZERO), "Stain").is_err());
    s.decide_held(&owner, repair, Qty::ONE, HeldAction::Seconds(rs(300)), "Small stain on the sleeve").unwrap();
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(9));
    assert_eq!(s.account_balance(acct::STOCK_ADJUSTMENT).unwrap() - loss_before, rs(220));
    assert_eq!(s.account_balance(acct::STOCK_HELD).unwrap(), rs(520));
    healthy(&s);

    // The last piece cannot be saved: written off with what happened to it.
    assert!(s.decide_held(&owner, repair, Qty::ONE, HeldAction::WriteOff, " ").is_err());
    s.decide_held(&owner, repair, Qty::ONE, HeldAction::WriteOff, "Torn beyond repair, thrown away").unwrap();
    assert!(s.held_items().unwrap().is_empty());
    assert_eq!(s.account_balance(acct::STOCK_HELD).unwrap(), Paise::ZERO);
    assert_eq!(s.account_balance(acct::STOCK_ADJUSTMENT).unwrap() - loss_before, rs(740));
    healthy(&s);

    let moves: Vec<(String, i64, i64)> = {
        let mut st = s.conn().prepare("SELECT action, value, new_value FROM held_stock_moves ORDER BY id").unwrap();
        st.query_map([], |x| Ok((x.get(0)?, x.get(1)?, x.get(2)?))).unwrap().collect::<Result<_, _>>().unwrap()
    };
    assert_eq!(moves, [("move".into(), 52_000, 0), ("to_stock".into(), 52_000, 52_000), ("seconds".into(), 52_000, 30_000), ("written_off".into(), 52_000, 0)]);
}

#[test]
fn no_returns_policy_offers_exchange_only() {
    let (mut s, owner, vid) = setup();
    // A shop set up before the choice existed keeps refunds within 7 days.
    assert!(s.refund_returns().unwrap());
    let cashier = User { id: owner.id + 100, name: "C".into(), role: "cashier".into() };
    assert!(s.set_refund_returns(&cashier, false).is_err(), "only the owner chooses");
    let (old, old_line, _) = sell(&mut s, &owner, vid, 1);
    s.set_refund_returns(&owner, false).unwrap();
    assert!(!s.refund_returns().unwrap());

    // A bill sold under no returns has only an exchange date.
    let (inv, line, _) = sell(&mut s, &owner, vid, 2);
    let info = s.return_info(inv).unwrap();
    assert_eq!(info.return_by, None);
    assert!(!info.can_return(retail_store::clock::today()) && info.can_exchange(retail_store::clock::today()));
    assert_eq!(s.invoice(inv).unwrap().return_by, None);

    // A refund is refused with the reason; an exchange is taken.
    let refund = req(inv, line, 1, Destination::Available, Settlement::Refund(PaymentMode::Cash));
    assert!(matches!(s.post_return(&owner, &refund), Err(StoreError::NeedsApproval(m)) if m.contains("sold with no returns") && m.contains("An exchange is possible until")));
    s.post_return(&owner, &req(inv, line, 1, Destination::Available, Settlement::ExchangeCredit)).expect("exchange allowed");

    // A faulty piece can still be refunded, as a claim the owner approves.
    let mut claim = req(inv, line, 1, Destination::Damaged, Settlement::Refund(PaymentMode::Cash));
    claim.late_override = Some(OwnerOverride { owner: owner.clone(), reason: "Seam opened".into() });
    claim.claim = "Manufacturing defect".into();
    s.post_return(&owner, &claim).expect("owner-approved defect refund");

    // The bill sold before the change keeps its printed return date.
    assert!(s.return_info(old).unwrap().return_by.is_some());
    s.post_return(&owner, &req(old, old_line, 1, Destination::Available, Settlement::Refund(PaymentMode::Cash))).expect("old bill still refundable");

    s.set_refund_returns(&owner, true).unwrap();
    let (inv3, _, _) = sell(&mut s, &owner, vid, 1);
    assert!(s.return_info(inv3).unwrap().return_by.is_some());
    healthy(&s);
}

#[test]
fn a_mobile_number_finds_the_customers_bills_though_it_looks_like_a_bill_code() {
    // Ten digits are also an even-length scanned bill code (`26270001…`); the mobile must
    // still find the bill in Returns and on Bills.
    let (mut s, owner, vid) = setup();
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }],
        customer: Some(retail_store::sales::CartCustomer { name: "Lakshmi Rao".into(), phone: "9845012345".into(), ..Default::default() }),
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let sale = s
        .finalize_sale(&owner, &cart, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap();
    let found = s.find_bills_for_return("9845012345").unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].invoice_id, sale.invoice_id);
    assert_eq!(found[0].hint, "Customer mobile");
    assert_eq!(s.invoices("9845012345", None, None, 10).unwrap().len(), 1);
    // The bill's own scanned code still finds it.
    let code = retail_domain::numbering::bill_scan_code(&sale.number).unwrap();
    assert_eq!(s.find_bills_for_return(&code).unwrap()[0].hint, "Bill number");
    assert_eq!(s.invoices(&code, None, None, 10).unwrap().len(), 1);
}

/// The shop's own windows (the user, 2026-11-26: 2 or 7 days, not a fixed 30): the owner
/// types the refund and exchange days; new bills print dates from them; a refund window longer
/// than the exchange window, or a number out of range, is refused; bills already made keep
/// their dates.
#[test]
fn the_owner_sets_the_refund_and_exchange_days() {
    let (mut s, owner, vid) = setup();
    assert_eq!(s.return_policy().unwrap(), (7, 30), "the starting windows");
    let (before, _, _) = sell(&mut s, &owner, vid, 1);
    let cashier = User { id: owner.id + 100, name: "C".into(), role: "cashier".into() };
    assert!(s.set_return_policy(&cashier, 2, 7).is_err(), "only the owner chooses");
    assert!(s.set_return_policy(&owner, 8, 7).unwrap_err().to_string().contains("more than the exchange days"));
    assert!(s.set_return_policy(&owner, 2, 0).is_err());
    assert!(s.set_return_policy(&owner, 2, 400).is_err());
    assert!(s.set_return_policy(&owner, -1, 7).is_err());

    s.set_return_policy(&owner, 2, 7).unwrap();
    assert_eq!(s.return_policy().unwrap(), (2, 7));
    let today = retail_store::clock::today();
    let (inv, _, _) = sell(&mut s, &owner, vid, 1);
    let info = s.return_info(inv).unwrap();
    assert_eq!(info.return_by, Some(today + time::Duration::days(2)));
    assert_eq!(info.exchange_by, today + time::Duration::days(7));
    // The bill made before keeps its 7 and 30 days.
    let old = s.return_info(before).unwrap();
    assert_eq!((old.return_by, old.exchange_by), (Some(today + time::Duration::days(7)), today + time::Duration::days(30)));

    // No returns, exchange within 2 days.
    s.set_return_policy(&owner, 0, 2).unwrap();
    assert!(!s.refund_returns().unwrap());
    let (inv, _, _) = sell(&mut s, &owner, vid, 1);
    let info = s.return_info(inv).unwrap();
    assert_eq!((info.return_by, info.exchange_by), (None, today + time::Duration::days(2)));
    healthy(&s);
}
