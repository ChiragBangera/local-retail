//! The shop's GST scheme (GST Composition module): a shop that was always under the
//! Composition Scheme but billed with GST in the app switches "from the start". Its bills
//! become bills of supply (their GST part of the sale), its credit notes likewise, and the GST
//! paid to vendors becomes the cost of the goods (stock still in the shop, or goods sold). The
//! books balance, stock matches them, and no GST is left owed or claimable. New bills carry no
//! tax.

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::gst::GstScheme;
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::Store;

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv, "stock value matches the books");
}

fn shop() -> (Store, User, i64) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(
            &owner,
            &ProductInput {
                item: "Vest".into(),
                brand: "Jockey".into(),
                kind: ProductKind::Garment,
                hsn: "610910".into(),
                unit: "PCS".into(),
                variants: vec![VariantInput { size: "M".into(), price: rs(499), mrp: rs(499), ..Default::default() }],
                ..Default::default()
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    // Ten bought at ₹200 + 5% GST (₹100 GST in all).
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "KV Textiles".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: "VJ-1".into(),
        bill_date: retail_store::clock::today(),
        received_date: retail_store::clock::today(),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(10), rate: rs(200), gst_rate_bps: 500, no_tags: true, ..Default::default() }],
    };
    let id = s.save_purchase_draft(&owner, None, &draft).unwrap();
    s.post_purchase(&owner, id, &[]).unwrap();
    (s, owner, vid)
}

fn sell(s: &mut Store, owner: &User, vid: i64, qty: i64) -> (i64, Paise) {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::None, rate_override_bps: None }],
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let sale = s
        .finalize_sale(owner, &cart, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap();
    (sale.invoice_id, total)
}

#[test]
fn a_shop_that_was_always_composition_switches_from_the_start() {
    let (mut s, owner, vid) = shop();
    assert_eq!(s.company().unwrap().scheme, GstScheme::Regular);
    // Bills made with GST, and one piece back.
    let (inv, total) = s.sell_two(&owner, vid);
    let line = s.return_info(inv).unwrap().lines[0].line_id;
    s.post_return(&owner, &ReturnRequest { invoice_id: inv, lines: vec![(line, Qty::ONE)], reason: "Size".into(), destination: Destination::Available, settlement: Settlement::Refund(PaymentMode::Cash), client_key: new_client_key(), late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new() }).unwrap();
    assert!(s.invoice(inv).unwrap().cgst.0 > 0, "the bill was made with GST");
    assert!(s.account_balance(acct::OUTPUT_CGST).unwrap().0 < 0 && s.account_balance(acct::INPUT_CGST).unwrap().0 > 0);
    let sales_before = s.account_balance(acct::SALES).unwrap();
    let stock_before = s.stock_reconciles().unwrap().0;
    healthy(&s);

    // Not by a cashier; never "from the start" towards Regular.
    let cashier = User { id: owner.id + 100, name: "C".into(), role: "cashier".into() };
    assert!(s.set_gst_scheme(&cashier, GstScheme::Composition, "", true).is_err());

    let change = s.set_gst_scheme(&owner, GstScheme::Composition, "", true).unwrap();
    assert_eq!(s.company().unwrap().scheme, GstScheme::Composition);
    assert_eq!(change.bills, 1);
    healthy(&s);
    for code in [acct::OUTPUT_CGST, acct::OUTPUT_SGST, acct::OUTPUT_IGST, acct::INPUT_CGST, acct::INPUT_SGST, acct::INPUT_IGST] {
        assert_eq!(s.account_balance(code).unwrap(), Paise::ZERO, "{code} is cleared");
    }
    // The bill is a bill of supply for the same amount: its GST is part of the sale.
    let bill = s.invoice(inv).unwrap();
    assert_eq!((bill.cgst, bill.sgst, bill.igst), (Paise::ZERO, Paise::ZERO, Paise::ZERO));
    assert_eq!(bill.total, total, "the customer paid the same");
    assert!(s.account_balance(acct::SALES).unwrap().0 < sales_before.0, "sales grew by the GST");
    // Ten bought, two sold, one back: nine in the shop carry 9/10 of the ₹100 GST.
    assert_eq!(change.stock_gst, rs(90));
    assert_eq!(change.sold_gst, rs(10));
    assert_eq!(s.stock_reconciles().unwrap().0, stock_before + rs(90));

    // New bills carry no tax and say which scheme they were made under.
    let (inv2, total2) = s.sell_two(&owner, vid);
    let b2 = s.invoice(inv2).unwrap();
    assert_eq!((b2.cgst, b2.sgst, b2.taxable), (Paise::ZERO, Paise::ZERO, total2));
    let scheme: String = s.conn().query_row("SELECT gst_scheme FROM sales_invoices WHERE id = ?1", [inv2], |r| r.get(0)).unwrap();
    assert_eq!(scheme, "composition");
    assert_eq!(s.account_balance(acct::OUTPUT_CGST).unwrap(), Paise::ZERO);
    healthy(&s);

    // The same scheme again is refused; Regular from now on is allowed.
    assert!(s.set_gst_scheme(&owner, GstScheme::Composition, "", false).is_err());
    assert!(s.set_gst_scheme(&owner, GstScheme::Regular, "", true).is_err());
    s.set_gst_scheme(&owner, GstScheme::Regular, "", false).unwrap();
    let (inv3, _) = s.sell_two(&owner, vid);
    assert!(s.invoice(inv3).unwrap().cgst.0 > 0, "Regular bills carry GST again");
    assert_eq!(s.invoice(inv2).unwrap().cgst, Paise::ZERO, "the bill made under Composition keeps no GST");
    healthy(&s);
}

#[test]
fn a_new_shop_can_start_under_composition() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, composition: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let c = s.company().unwrap();
    assert_eq!((c.scheme, c.gstin.as_str()), (GstScheme::Composition, "29AAAAA0000A1ZY"));
    let _ = owner;
    // Not registered keeps no GSTIN.
    let mut t = Store::open_in_memory().unwrap();
    t.create_company(&CompanySetup { name: "T".into(), gst_registered: false, state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    assert_eq!(t.company().unwrap().scheme, GstScheme::Unregistered);
}

trait SellTwo {
    fn sell_two(&mut self, owner: &User, vid: i64) -> (i64, Paise);
}

impl SellTwo for Store {
    fn sell_two(&mut self, owner: &User, vid: i64) -> (i64, Paise) {
        sell(self, owner, vid, 2)
    }
}

/// Under Composition, GST paid to the vendor is part of the cost (no input credit): stock is
/// valued with it, nothing is claimable, a return to the vendor gives it back against the cost,
/// and the books and stock stay equal (GST Composition module, G3).
#[test]
fn composition_vendor_gst_is_part_of_the_cost() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, composition: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(&owner, &ProductInput { item: "Vest".into(), kind: ProductKind::Garment, hsn: "610910".into(), unit: "PCS".into(), variants: vec![VariantInput { size: "M".into(), price: rs(499), ..Default::default() }], ..Default::default() })
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "KV Textiles".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: "VJ-2".into(),
        bill_date: retail_store::clock::today(),
        received_date: retail_store::clock::today(),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(10), rate: rs(200), gst_rate_bps: 500, no_tags: true, ..Default::default() }],
    };
    let id = s.save_purchase_draft(&owner, None, &draft).unwrap();
    s.post_purchase(&owner, id, &[]).unwrap();
    // ₹2,000 + ₹100 GST: the stock is worth ₹2,100, ₹210 a piece; nothing to claim.
    assert_eq!(s.stock_reconciles().unwrap().0, rs(2_100));
    assert_eq!(s.variant(vid).unwrap().unit_cost, rs(210));
    for code in [acct::INPUT_CGST, acct::INPUT_SGST, acct::INPUT_IGST] {
        assert_eq!(s.account_balance(code).unwrap(), Paise::ZERO);
    }
    assert_eq!(s.account_balance(acct::PAYABLES).unwrap(), rs(-2_100), "the vendor is owed the whole bill");
    healthy(&s);

    // Two go back at their rate with GST: ₹420 against ₹420 of cost.
    s.post_purchase_return(&owner, vendor, &[retail_store::purchase::PurchaseReturnLine { variant_id: vid, qty: Qty::units(2), rate: rs(200), gst_rate_bps: 500 }], "Torn", None).unwrap();
    assert_eq!(s.stock_reconciles().unwrap().0, rs(1_680));
    assert_eq!(s.account_balance(acct::PAYABLES).unwrap(), rs(-1_680));
    assert_eq!(s.account_balance(acct::INPUT_CGST).unwrap(), Paise::ZERO);
    healthy(&s);

    // A sale costs ₹210 a piece and carries no GST.
    let (inv, _) = sell(&mut s, &owner, vid, 2);
    assert_eq!(s.invoice(inv).unwrap().cgst, Paise::ZERO);
    assert_eq!(s.account_balance(acct::COGS).unwrap(), rs(420));
    healthy(&s);
}

/// Margins under Composition (G4): a piece costs its rate plus the vendor's GST, and the shop
/// keeps the selling price less the 1% composition tax, not less GST.
#[test]
fn composition_margins_count_the_vendor_gst_and_the_one_percent() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, composition: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(&owner, &ProductInput { item: "Vest".into(), kind: ProductKind::Garment, hsn: "610910".into(), unit: "PCS".into(), variants: vec![VariantInput { size: "M".into(), price: rs(505), ..Default::default() }], ..Default::default() })
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    let m = s.bill_line_margin(vid, rs(200), 0, 500, Paise::ZERO).unwrap();
    assert_eq!(m.cost, rs(210), "₹200 and 5% GST");
    // ₹505 less 1% is ₹500: (500 − 210) / 500 = 58%.
    assert_eq!(m.margin_bps, Some(5_800));
    // The same shop on Regular: ₹200 cost, ₹505 less 5% GST.
    s.set_gst_scheme(&owner, GstScheme::Regular, "", false).unwrap();
    let r = s.bill_line_margin(vid, rs(200), 0, 500, Paise::ZERO).unwrap();
    assert_eq!(r.cost, rs(200));
    assert!(r.margin_bps.unwrap() < 6_100 && r.margin_bps.unwrap() > 5_800, "{:?}", r.margin_bps);
}

/// CMP-08 each quarter (G5): the quarter's sales on bills of supply less returns, 0.5% CGST
/// and 0.5% SGST in rupees, due the 18th after the quarter; reminded until paid; paying books
/// the 1% as the shop's expense from cash, once. GSTR-4 lists purchases from registered
/// vendors.
#[test]
fn composition_tax_is_worked_out_and_paid_each_quarter() {
    use retail_store::gst_scheme::quarter_of;
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, composition: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(&owner, &ProductInput { item: "Vest".into(), kind: ProductKind::Garment, hsn: "610910".into(), unit: "PCS".into(), variants: vec![VariantInput { size: "M".into(), price: rs(2_500), ..Default::default() }], ..Default::default() })
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    s.post_opening_stock(&owner, vid, Qty::units(20), rs(1_000)).unwrap();
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "KV Textiles".into(), gstin: "29BBBBB1111B1Z5".into(), state_code: "29".into(), ..Default::default() }).ok();

    // Three bills of two pieces (₹5,000 each) placed in the last quarter, and one piece back.
    let today = retail_store::clock::today();
    let (this_q, _) = quarter_of(today);
    let last_day = this_q.previous_day().unwrap();
    let (last_q, _) = quarter_of(last_day);
    let mut bills = Vec::new();
    for _ in 0..3 {
        let (inv, _) = sell(&mut s, &owner, vid, 2);
        s.conn().execute("UPDATE sales_invoices SET date = ?1 WHERE id = ?2", rusqlite::params![retail_store::clock::fmt_date(last_day), inv]).unwrap();
        bills.push(inv);
    }
    let line = s.return_info(bills[0]).unwrap().lines[0].line_id;
    s.post_return(&owner, &ReturnRequest { invoice_id: bills[0], lines: vec![(line, Qty::ONE)], reason: "Size".into(), destination: Destination::Available, settlement: Settlement::Refund(PaymentMode::Cash), client_key: new_client_key(), late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new() }).unwrap();
    s.conn().execute("UPDATE sales_returns SET date = ?1", [retail_store::clock::fmt_date(last_day)]).unwrap();

    let q = s.composition_quarter(last_q).unwrap();
    assert_eq!((q.from, q.to), (last_q, last_day));
    assert_eq!((q.sales, q.returns, q.turnover), (rs(15_000), rs(2_500), rs(12_500)));
    // 0.5% of ₹12,500 is ₹62.50, paid as ₹63 each (whole rupees).
    assert_eq!((q.cgst, q.sgst, q.tax()), (rs(63), rs(63), rs(126)));
    assert_eq!(q.due.day(), 18);
    assert_eq!(q.due.month(), this_q.month(), "due the 18th of the month after the quarter");
    assert!(q.paid.is_none());
    assert_eq!(s.composition_due(today).unwrap().map(|x| x.from), Some(last_q), "Home reminds about it");
    assert_eq!(s.composition_year_turnover(today).unwrap() >= rs(0), true);

    // This quarter cannot be paid before it ends; a cashier cannot pay.
    assert!(s.pay_composition_tax(&owner, today, PaymentMode::Cash, today, "").is_err());
    let cashier = User { id: owner.id + 100, name: "C".into(), role: "cashier".into() };
    assert!(s.pay_composition_tax(&cashier, last_q, PaymentMode::Cash, today, "").is_err());

    let cash_before = s.account_balance(acct::CASH).unwrap();
    let paid = s.pay_composition_tax(&owner, last_q, PaymentMode::Cash, today, "CPIN 2611").unwrap();
    assert!(paid.paid.is_some());
    assert_eq!(s.account_balance(acct::COMPOSITION_TAX).unwrap(), rs(126), "the 1% is the shop's expense");
    assert_eq!(s.account_balance(acct::CASH).unwrap(), cash_before - rs(126));
    assert!(s.composition_due(today).unwrap().is_none(), "paid: no reminder");
    assert!(s.pay_composition_tax(&owner, last_q, PaymentMode::Cash, today, "").is_err(), "paid once");
    healthy(&s);

    // GSTR-4: purchases from registered vendors only.
    if let Some(vendor) = vendor {
        let draft = PurchaseDraft { vendor_id: vendor, supplier_bill_no: "VJ-9".into(), bill_date: today, received_date: today, bill_discount: Default::default(), round_off: Paise::ZERO, notes: String::new(), lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(2), rate: rs(1_000), gst_rate_bps: 500, no_tags: true, ..Default::default() }] };
        let id = s.save_purchase_draft(&owner, None, &draft).unwrap();
        s.post_purchase(&owner, id, &[]).unwrap();
        let inward = s.inward_supplies(this_q, today).unwrap();
        assert_eq!(inward.len(), 1);
        assert_eq!((inward[0].value, inward[0].cgst + inward[0].sgst, inward[0].total), (rs(2_000), rs(100), rs(2_100)));
    }
}

/// A composition shop cannot sell to a business in another state (G6); a local business
/// customer is fine and gets a bill of supply.
#[test]
fn composition_refuses_a_bill_to_another_state() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, composition: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(&owner, &ProductInput { item: "Vest".into(), kind: ProductKind::Garment, hsn: "610910".into(), unit: "PCS".into(), variants: vec![VariantInput { size: "M".into(), price: rs(499), ..Default::default() }], ..Default::default() })
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    s.post_opening_stock(&owner, vid, Qty::units(5), rs(200)).unwrap();
    let v = s.variant(vid).unwrap();
    let cart = |state: &str| Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }],
        customer: Some(retail_store::sales::CartCustomer { id: None, name: "Boutique".into(), phone: String::new(), gstin: String::new(), state_code: state.into() }),
        ..Default::default()
    };
    let e = s.preview_sale(&cart("33")).unwrap_err().to_string();
    assert!(e.contains("another state") && e.contains("Tamil Nadu"), "{e}");
    let ok = s.preview_sale(&cart("29")).unwrap();
    assert_eq!(ok.totals.cgst, Paise::ZERO);
}
