//! Golden path through the whole shop loop using the fictional sample dataset.
//! Books must balance and stock value must equal the inventory account after every step.

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::details::Detail;
use retail_store::ownuse::OwnUseReason;
use retail_store::parties::{CustomerInput, VendorInput};
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::tailoring::{JobInput, OrderFilter, TailoringOrderInput};
use retail_store::{Store, StoreError};

mod common;
use common::SignInByPin;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn assert_healthy(s: &Store) {
    assert!(s.books_balance().unwrap(), "journals must balance");
    let (stock, inventory) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inventory, "stock value must equal the inventory account");
}

fn setup() -> (Store, User) {
    let mut s = Store::open_in_memory().unwrap();
    assert!(!s.is_setup().unwrap());
    let owner = s
        .create_company(&CompanySetup {
            name: "Demo Readymades".into(),
            gst_registered: true,
            gstin: "29AAAAA0000A1ZY".into(),
            state_code: "29".into(),
            owner_name: "Owner".into(),
            owner_pin: "1234".into(),
            ..Default::default()
        })
        .unwrap();
    (s, owner)
}

fn tshirt(s: &mut Store, owner: &User) -> Vec<i64> {
    let v = |size: &str, color: &str, bc: &str| VariantInput {
        size: size.into(),
        color: color.into(),
        barcode: bc.into(),
        mrp: rs(999),
        price: rs(799),
        ..Default::default()
    };
    for (d, v) in [(Detail::Brand, "Demo Basics"), (Detail::Section, "Menswear"), (Detail::Category, "T-Shirts"), (Detail::Model("Demo Basics".into()), "Everyday")] {
        let _ = s.add_detail_value(owner, d, v);
    }
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                sub_item: String::new(),
                item: "T-shirt".into(),
                model: "Everyday".into(),
                brand: "Demo Basics".into(),
                department: "Menswear".into(),
                category: "T-Shirts".into(),
                kind: ProductKind::Garment,
                hsn: "610910".into(),
                unit: "PCS".into(),
                reorder_level: 4,
                attributes: vec![],
                variants: vec![
                    v("S", "Black", "8901000000011"),
                    v("M", "Black", "8901000000028"),
                    v("L", "Black", "8901000000035"),
                    v("M", "Navy", "8901000000042"),
                ],
            },
        )
        .unwrap();
    s.product_variants(pid).unwrap().iter().map(|v| v.variant_id).collect()
}

fn cart_line(s: &Store, vid: i64, qty: i64, discount: CartDiscount) -> CartLine {
    let v = s.variant(vid).unwrap();
    CartLine {
        variant_id: Some(vid),
        description: v.display_name(),
        hsn: v.hsn,
        is_service: false,
        unit_price: v.price.0,
        qty: Qty::units(qty).0,
        discount,
        rate_override_bps: None,
    }
}

fn cash(amount: Paise) -> Checkout {
    Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, amount)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO }
}

#[test]
fn full_shop_loop() {
    let (mut s, owner) = setup();
    assert_eq!(s.sign_in_pin("1234").unwrap().id, owner.id);
    assert!(matches!(s.sign_in_pin("9917"), Err(StoreError::WrongPin)));

    let vids = tshirt(&mut s, &owner);
    assert_eq!(vids.len(), 4);
    assert_eq!(s.find_by_code("8901000000028").unwrap().unwrap().variant_id, vids[1]);

    // Duplicate barcode is rejected (S002).
    assert!(s.attach_barcode(&owner, vids[0], "8901000000028").is_err());

    let _ = s.add_detail_value(&owner, Detail::Section, "Sarees");
    let _ = s.add_detail_value(&owner, Detail::Category, "Silk");
    let _ = s.add_detail_value(&owner, Detail::Model(String::new()), "Mysore silk");
    // Saree: one-of-a-kind piece with a generated in-store barcode.
    let saree = s
        .create_product_listed(
            &owner,
            &ProductInput {
                sub_item: String::new(),
                item: "Saree".into(),
                model: "Mysore silk".into(),
                brand: String::new(),
                department: "Sarees".into(),
                category: "Silk".into(),
                kind: ProductKind::Saree,
                hsn: "5007".into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![("Fabric".into(), "Silk".into()), ("Blouse piece".into(), "Included".into())],
                variants: vec![VariantInput { color: "Maroon".into(), price: rs(4_500), mrp: rs(4_500), ..Default::default() }],
            },
        )
        .unwrap();
    let saree_vid = s.product_variants(saree).unwrap()[0].variant_id;
    let saree_code = s.variant(saree_vid).unwrap().barcode;
    assert!(saree_code.starts_with('2') && saree_code.len() == 13);

    let v1 = s
        .save_vendor(&owner, None, &VendorInput { name: "Metro Apparel Wholesale".into(), state_code: "29".into(), gstin: "29BBBBB0000B1ZP".into(), payment_terms_days: 30, ..Default::default() })
        .unwrap();

    // PB001 as a draft: no stock, money, or journal effect (S004).
    let line = |vid: i64, q: i64, r: i64| PurchaseLineDraft { variant_id: vid, qty: Qty::units(q), rate: rs(r), discount_bps: 0, gst_rate_bps: 500, ..Default::default() };
    let draft = PurchaseDraft {
        vendor_id: v1,
        supplier_bill_no: "MAW-2604-014".into(),
        bill_date: time::macros::date!(2026 - 04 - 05),
        received_date: time::macros::date!(2026 - 04 - 06),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![line(vids[0], 8, 420), line(vids[1], 12, 420), line(vids[2], 8, 420), line(vids[3], 6, 430), line(saree_vid, 1, 3_000)],
    };
    let bill = s.save_purchase_draft(&owner, None, &draft).unwrap();
    assert_eq!(s.variant(vids[1]).unwrap().on_hand, Qty::ZERO);
    assert_eq!(s.account_balance(acct::INVENTORY).unwrap(), Paise::ZERO);

    s.post_purchase(&owner, bill, &[]).unwrap();
    assert_eq!(s.variant(vids[1]).unwrap().on_hand, Qty::units(12));
    assert_eq!(s.account_balance(acct::INVENTORY).unwrap(), rs(17_340));
    assert_eq!(s.account_balance(acct::INPUT_CGST).unwrap() + s.account_balance(acct::INPUT_SGST).unwrap(), rs(867));
    assert_eq!(s.vendor(v1).unwrap().payable, rs(18_207));
    assert!(s.post_purchase(&owner, bill, &[]).is_err(), "posting twice must fail");
    assert_healthy(&s);

    // S005: 2 x 799 with a 10% negotiation discount, paid in cash.
    let cart = Cart { lines: vec![cart_line(&s, vids[1], 2, CartDiscount::Percent(1_000))], discount_reason: "Customer negotiation".into(), ..Default::default() };
    let preview = s.preview_sale(&cart).unwrap();
    assert_eq!(preview.totals.grand_total, rs(1_438));
    let co = cash(rs(1_438));
    let sale = s.finalize_sale(&owner, &cart, &co).unwrap();
    assert_eq!(sale.number, format!("INV/{}/0001", retail_domain::numbering::financial_year(retail_store::clock::today(), time::Month::April).0));
    assert_eq!(s.variant(vids[1]).unwrap().on_hand, Qty::units(10));
    assert_eq!(s.account_balance(acct::COGS).unwrap(), rs(840));
    assert_healthy(&s);

    // S034: retrying the same checkout returns the same bill and changes nothing.
    let again = s.finalize_sale(&owner, &cart, &co).unwrap();
    assert!(again.was_duplicate);
    assert_eq!(again.invoice_id, sale.invoice_id);
    assert_eq!(s.variant(vids[1]).unwrap().on_hand, Qty::units(10));

    // S008: selling more than stock needs the owner's PIN and a reason.
    let big = Cart { lines: vec![cart_line(&s, vids[3], 7, CartDiscount::None)], ..Default::default() };
    let total = s.preview_sale(&big).unwrap().totals.grand_total;
    assert!(matches!(s.finalize_sale(&owner, &big, &cash(total)), Err(StoreError::NeedsApproval(_))));
    let mut co = cash(total);
    co.stock_override = Some(OwnerOverride { owner: owner.clone(), reason: "Stock arrived, bill not entered yet".into() });
    s.finalize_sale(&owner, &big, &co).unwrap();
    assert_eq!(s.variant(vids[3]).unwrap().on_hand, Qty::units(-1));
    assert_healthy(&s);

    // Dues need a named customer; then the customer pays later.
    let due_cart = Cart { lines: vec![cart_line(&s, vids[0], 1, CartDiscount::None)], ..Default::default() };
    assert!(s.finalize_sale(&owner, &due_cart, &cash(rs(300))).is_err());
    let due_cart = Cart { customer: Some(CartCustomer { name: "Lakshmi".into(), phone: "98450 12345".into(), ..Default::default() }), ..due_cart };
    let due_sale = s.finalize_sale(&owner, &due_cart, &cash(rs(300))).unwrap();
    assert_eq!(due_sale.due, rs(499));
    let lakshmi = s.customer_by_phone("+91 9845012345").unwrap().unwrap();
    assert_eq!(lakshmi.dues, rs(499));
    s.receive_due(&owner, lakshmi.id, PaymentMode::Upi, rs(499), "").unwrap();
    assert_eq!(s.customer(lakshmi.id).unwrap().dues, Paise::ZERO);
    assert_eq!(s.account_balance(acct::RECEIVABLES).unwrap(), Paise::ZERO);
    assert_healthy(&s);

    // Inter-state customer pays IGST.
    let other = s.save_customer(&owner, None, &CustomerInput { name: "Pune Boutique".into(), phone: "9822012345".into(), gstin: "27AAPFU0939F1ZV".into(), ..Default::default() }).unwrap();
    let c = s.customer(other).unwrap();
    let igst_cart = Cart {
        lines: vec![cart_line(&s, saree_vid, 1, CartDiscount::None)],
        customer: Some(CartCustomer { id: Some(c.id), name: c.name, phone: c.phone, gstin: c.gstin, state_code: c.state_code }),
        ..Default::default()
    };
    let p = s.preview_sale(&igst_cart).unwrap();
    assert_eq!(p.totals.igst + p.totals.taxable, rs(4_500));
    assert_eq!(p.totals.cgst, Paise::ZERO);
    s.finalize_sale(&owner, &igst_cart, &cash(rs(4_500))).unwrap();
    assert_healthy(&s);

    // Held bill round trip.
    let held = Cart { lines: vec![cart_line(&s, vids[2], 1, CartDiscount::None)], ..Default::default() };
    let hid = s.hold_bill(&owner, "", &held).unwrap();
    let list = s.held_bills().unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].by == owner.name && !list[0].at_lock);
    assert_eq!(list[0].label, "Bill with 1 item");
    let (ticket, peek) = s.held_cart(hid).unwrap();
    assert_eq!(peek, held);
    assert_eq!(s.held_bills().unwrap().len(), 1);
    assert_eq!(s.resume_bill(hid).unwrap(), held);
    let next = s.hold_bill(&owner, "", &igst_cart).unwrap();
    assert_ne!(ticket, s.held_cart(next).unwrap().0);
    assert_eq!(s.resume_bill(next).unwrap(), igst_cart);
    assert!(s.held_bills().unwrap().is_empty());

    // Tailoring: blouse with ₹200 advance; outside cutter ₹150 and tailor ₹250.
    let cutter = s.save_worker(&owner, None, "Ravi (cutting master)", "", "cutter").unwrap();
    let karigar = s.save_worker(&owner, None, "Salim (karigar)", "", "tailor").unwrap();
    let (oid, _num) = s
        .create_tailoring_order(
            &owner,
            &TailoringOrderInput {
                customer: CartCustomer { name: "Lakshmi".into(), phone: "9845012345".into(), ..Default::default() },
                own_use: false,
                due_on: Some(retail_store::clock::today() + time::Duration::days(5)),
                trial_on: None,
                notes: String::new(),
                jobs: vec![JobInput {
                    job_type: "Blouse".into(),
                    description: "From maroon saree blouse piece".into(),
                    fabric_source: "shop".into(),
                    measurements: vec![("Bust".into(), "34".into()), ("Waist".into(), "30".into())],
                    instructions: "Boat neck, lining".into(),
                    charge: rs(600),
                    pieces: 1,
                }],
                advance: vec![(PaymentMode::Cash, rs(200))],
                upi_id: None,
            },
        )
        .unwrap();
    assert_eq!(s.customer(lakshmi.id).unwrap().advance, rs(200), "advance held for the customer");
    assert_eq!(s.last_measurements(lakshmi.id, "Blouse").unwrap().unwrap().1[0], ("Bust".to_string(), "34".to_string()));
    let job = s.tailoring_order(oid).unwrap().jobs[0].id;
    s.assign_workers(&owner, job, Some((cutter, rs(150))), Some((karigar, rs(250)))).unwrap();
    s.set_tailoring_status(&owner, oid, "with_cutter", "").unwrap();
    s.set_tailoring_status(&owner, oid, "with_tailor", "").unwrap();
    s.set_tailoring_status(&owner, oid, "ready", "").unwrap();
    assert_eq!(s.tailoring_orders(OrderFilter::Ready, "").unwrap().len(), 1);
    assert_eq!(s.tailoring_balance(acct::WORKER_PAYABLES).unwrap(), rs(-400), "owed to the tailors, in the tailoring book");
    let delivered = s.deliver_tailoring_order(&owner, oid, &[(PaymentMode::Cash, rs(400))], &new_client_key()).unwrap().unwrap();
    assert_eq!(delivered.total, rs(600));
    let delivered_number = delivered.number.clone();
    let inv = s.invoice(delivered.invoice_id).unwrap();
    assert_eq!(inv.advance_applied, rs(200));
    assert_eq!(inv.cgst + inv.sgst + inv.igst, Paise::ZERO, "no GST on a stitching bill (Tailoring §9)");
    assert_eq!(s.tailoring_balance(acct::CUSTOMER_ADVANCES).unwrap(), Paise::ZERO);
    assert_eq!((s.customer(lakshmi.id).unwrap().dues, s.customer(lakshmi.id).unwrap().advance), (Paise::ZERO, Paise::ZERO));
    let ravi = s.workers().unwrap().into_iter().find(|w| w.id == cutter).unwrap();
    assert_eq!(ravi.payable, rs(150));
    s.pay_worker(&owner, cutter, PaymentMode::Cash, rs(150), "").unwrap();
    assert_healthy(&s);

    // Own use: family takes a T-shirt. No invoice; stock and drawings move at cost.
    let before_bills = s.invoices("", None, None, 100).unwrap().len();
    let ou = s.post_own_use(&owner, &[(vids[2], Qty::ONE)], OwnUseReason::OwnUse, "For son").unwrap();
    assert_eq!(ou.total_cost, rs(420));
    assert_eq!(ou.itc_to_reverse, rs(21));
    assert_eq!(s.invoices("", None, None, 100).unwrap().len(), before_bills);
    assert_eq!(s.account_balance(acct::OWNER_DRAWINGS).unwrap(), rs(420));
    assert_healthy(&s);

    // Backup is written and verified.
    let dir = std::env::temp_dir().join(format!("lr-backup-test-{}", std::process::id()));
    let mut file_store = Store::open(&dir.join("shop.sqlite3")).unwrap();
    file_store.create_company(&CompanySetup { name: "Backup test".into(), gst_registered: false, state_code: "29".into(), owner_name: "O".into(), owner_pin: "4321".into(), ..Default::default() }).unwrap();
    let rec = file_store.backup_now(&dir.join("backups"), "first").unwrap();
    assert!(rec.verified, "{}", rec.error);
    assert!(file_store.last_verified_backup().unwrap().is_some());
    let _ = std::fs::remove_dir_all(&dir);

    // The stitching bill has its own series and stays out of the shop's day (Tailoring §9).
    assert!(delivered_number.starts_with("TL/"));
    let today = s.today_summary().unwrap();
    assert!(today.bills >= 4);
}

#[test]
fn dues_and_advance_are_separate() {
    let (mut s, owner) = setup();
    let vids = tshirt(&mut s, &owner);
    s.post_opening_stock(&owner, vids[0], Qty::units(5), rs(400)).unwrap();
    let cart = Cart {
        lines: vec![cart_line(&s, vids[0], 1, CartDiscount::None)],
        customer: Some(CartCustomer { name: "Asha".into(), phone: "9900990099".into(), ..Default::default() }),
        ..Default::default()
    };
    s.finalize_sale(&owner, &cart, &cash(rs(99))).unwrap(); // ₹700 left due
    let asha = s.customer_by_phone("9900990099").unwrap().unwrap();
    s.create_tailoring_order(
        &owner,
        &TailoringOrderInput {
            customer: CartCustomer { id: Some(asha.id), ..Default::default() },
            due_on: Some(retail_store::clock::today() + time::Duration::days(2)),
            jobs: vec![JobInput { job_type: "Blouse".into(), fabric_source: "customer".into(), charge: rs(600), ..Default::default() }],
            advance: vec![(PaymentMode::Cash, rs(300))],
            ..Default::default()
        },
    )
    .unwrap();
    let a = s.customer(asha.id).unwrap();
    assert_eq!((a.dues, a.advance), (rs(700), rs(300)));
    // The full due can be collected even though an advance is held.
    s.receive_due(&owner, asha.id, PaymentMode::Cash, rs(700), "").unwrap();
    assert_eq!(s.customer(asha.id).unwrap().dues, Paise::ZERO);
    assert_eq!(s.customers("", true).unwrap().len(), 0);
    assert!(s.books_balance().unwrap());
}

#[test]
fn csv_import_template_and_errors() {
    let (mut s, owner) = setup();
    let bad = s.import_products_csv(&owner, "item,price\nKurti,\n,100\n", true).unwrap();
    assert_eq!(bad.errors.len(), 2);
    assert!(s.products("").unwrap().is_empty(), "nothing imported when a row is wrong");
    let r = s.import_products_csv(&owner, retail_store::import::TEMPLATE, true).unwrap();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!((r.products_created, r.variants_created, r.stock_lines), (4, 5, 5));
    let fabric = s.search_variants("dress material", 1).unwrap().remove(0);
    assert_eq!(fabric.on_hand, Qty(25_500));
    assert_eq!(fabric.unit, "MTR");
    // Importing again adds nothing new.
    let again = s.import_products_csv(&owner, retail_store::import::TEMPLATE, false).unwrap();
    assert_eq!(again.variants_created, 0);
    assert_eq!(again.skipped.len(), 5);
    assert_healthy(&s);
}

#[test]
fn purchase_return_reduces_stock_payable_and_input_gst() {
    let (mut s, owner) = setup();
    let vids = tshirt(&mut s, &owner);
    let v1 = s.save_vendor(&owner, None, &VendorInput { name: "Metro".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let bill = s
        .save_purchase_draft(
            &owner,
            None,
            &PurchaseDraft {
                vendor_id: v1,
                supplier_bill_no: "M-1".into(),
                bill_date: retail_store::clock::today(),
                received_date: retail_store::clock::today(),
                bill_discount: Default::default(),
                round_off: Paise::ZERO,
                notes: String::new(),
                lines: vec![PurchaseLineDraft { variant_id: vids[0], qty: Qty::units(10), rate: rs(400), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
            },
        )
        .unwrap();
    s.post_purchase(&owner, bill, &[]).unwrap();
    assert_eq!(s.vendor(v1).unwrap().payable, rs(4_200));
    let (rate, gst) = s.last_purchase_rate(vids[0]).unwrap().unwrap();
    let r = s
        .post_purchase_return(&owner, v1, &[retail_store::purchase::PurchaseReturnLine { variant_id: vids[0], qty: Qty::units(2), rate, gst_rate_bps: gst }], "Stitching defect", None)
        .unwrap();
    assert_eq!(r.total, rs(840));
    assert_eq!(s.variant(vids[0]).unwrap().on_hand, Qty::units(8));
    assert_eq!(s.vendor(v1).unwrap().payable, rs(3_360));
    assert_eq!(s.account_balance(acct::INPUT_CGST).unwrap() + s.account_balance(acct::INPUT_SGST).unwrap(), rs(160));
    // Cannot send back more than is in stock.
    assert!(s.post_purchase_return(&owner, v1, &[retail_store::purchase::PurchaseReturnLine { variant_id: vids[0], qty: Qty::units(9), rate, gst_rate_bps: gst }], "x", None).is_err());
    assert_healthy(&s);
}

#[test]
fn free_alteration_is_handed_over_without_a_bill() {
    let (mut s, owner) = setup();
    let karigar = s.save_worker(&owner, None, "Salim", "", "tailor").unwrap();
    let (oid, _) = s
        .create_tailoring_order(
            &owner,
            &TailoringOrderInput {
                customer: CartCustomer { name: "Kavya".into(), phone: "9845099887".into(), ..Default::default() },
                due_on: Some(retail_store::clock::today()),
                jobs: vec![JobInput { job_type: "Alteration".into(), description: "Shorten sleeves".into(), fabric_source: "shop".into(), charge: Paise::ZERO, ..Default::default() }],
                ..Default::default()
            },
        )
        .unwrap();
    let job = s.tailoring_order(oid).unwrap().jobs[0].id;
    s.assign_workers(&owner, job, None, Some((karigar, rs(50)))).unwrap();
    let before = s.invoices("", None, None, 100).unwrap().len();
    assert!(s.deliver_tailoring_order(&owner, oid, &[], &new_client_key()).unwrap().is_none());
    assert_eq!(s.invoices("", None, None, 100).unwrap().len(), before);
    assert_eq!(s.tailoring_order(oid).unwrap().summary.status, "delivered");
    assert_eq!(s.tailoring_balance(acct::STITCHING_COST).unwrap(), rs(50));
    assert_healthy(&s);
}

#[test]
fn discount_below_safe_price_needs_owner() {
    let (mut s, owner) = setup();
    let vids = tshirt(&mut s, &owner);
    s.post_opening_stock(&owner, vids[0], Qty::units(5), rs(520)).unwrap();
    // 10% off ₹799 stays above the floor (₹520 / 0.9 + 5% GST ≈ ₹606.67).
    let ok = Cart { lines: vec![cart_line(&s, vids[0], 1, CartDiscount::Percent(1_000))], ..Default::default() };
    assert!(s.below_floor(&ok).unwrap().is_empty());
    // An employee may give a discount only up to their allowance (Users and Access PRD §6.1).
    let kiran_id = s.add_cashier(&owner, "Kiran", "6082").unwrap();
    let kiran = s.sign_in_pin("6082").unwrap();
    let total = s.preview_sale(&ok).unwrap().totals.grand_total;
    assert!(matches!(s.finalize_sale(&kiran, &ok, &cash(total)), Err(StoreError::NeedsApproval(m)) if m == "Owner approval required"));
    let mut senior = retail_store::people::Allowances::SENIOR_STAFF;
    s.set_allowances(&owner, kiran_id, senior).unwrap();
    assert!(s.finalize_sale(&kiran, &ok, &cash(total)).is_err(), "5% is not enough for 10%");
    senior.discount_bps = 1_000;
    s.set_allowances(&owner, kiran_id, senior).unwrap();
    s.finalize_sale(&kiran, &ok, &cash(total)).unwrap();
    assert_eq!(retail_store::sales::discount_share(&Cart { bill_discount: 7_990, ..ok.clone() }), 2_000, "10% on the line and another ₹79.90 off the bill");
    // 25% off goes below it.
    let low = Cart { lines: vec![cart_line(&s, vids[0], 1, CartDiscount::Percent(2_500))], ..Default::default() };
    let b = s.below_floor(&low).unwrap();
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].floor, Paise(60_667));
    let total = s.preview_sale(&low).unwrap().totals.grand_total;
    assert!(matches!(s.finalize_sale(&owner, &low, &cash(total)), Err(StoreError::NeedsApproval(m)) if m.contains("safe price ₹606.67")));
    // At an employee's counter the owner is asked without the safe price being named
    // (Users and Access PRD §7, §15 Q6).
    s.set_counter_only(true);
    assert!(matches!(s.finalize_sale(&owner, &low, &cash(total)), Err(StoreError::NeedsApproval(m)) if m == "Owner approval required"));
    assert!(matches!(s.finalize_sale(&kiran, &low, &cash(total)), Err(StoreError::NeedsApproval(m)) if m == "Owner approval required"));
    s.set_counter_only(false);
    let mut co = cash(total);
    co.stock_override = Some(OwnerOverride { owner: owner.clone(), reason: "Old stock, regular customer".into() });
    s.finalize_sale(&owner, &low, &co).unwrap();
    assert_healthy(&s);
}

#[test]
fn signed_in_owner_can_finish_only_a_discount_exception() {
    let (mut s, owner) = setup();
    let id = tshirt(&mut s, &owner)[0];
    s.post_opening_stock(&owner, id, Qty::units(2), rs(520)).unwrap();
    let cart = |qty| Cart { lines: vec![cart_line(&s, id, qty, CartDiscount::Percent(3_000))], discount_reason: "Price match".into(), ..Default::default() };
    let low = cart(1);
    let short = cart(3);
    let co = cash(s.preview_sale(&low).unwrap().totals.grand_total);
    let more = cash(s.preview_sale(&short).unwrap().totals.grand_total);
    assert!(matches!(s.finish_counter_bill(&owner, &short, &more), Err(StoreError::NeedsApproval(_))));
    s.add_cashier(&owner, "Staff", "6082").unwrap();
    let staff = s.sign_in_pin("6082").unwrap();
    assert!(matches!(s.finish_counter_bill(&staff, &low, &co), Err(StoreError::NeedsApproval(m)) if m == "Owner approval required"));
    s.set_counter_only(true);
    assert!(matches!(s.finish_counter_bill(&owner, &low, &co), Err(StoreError::NeedsApproval(_))));
    s.set_counter_only(false);
    let sale = s.finish_counter_bill(&owner, &low, &co).unwrap();
    assert_eq!(s.finish_counter_bill(&owner, &low, &co).unwrap().invoice_id, sale.invoice_id);
    let log = s.activity(10).unwrap();
    assert_eq!(log.iter().filter(|(_, who, action, detail)| {
        who == &owner.name && action == "sale.below_floor_override" && detail.contains("Price match")
    }).count(), 1);
    assert_eq!(s.variant(id).unwrap().on_hand, Qty::ONE);
    assert_healthy(&s);
}

#[test]
fn switching_held_bills_is_atomic() {
    let (mut s, owner) = setup();
    let id = tshirt(&mut s, &owner)[0];
    let a = Cart { lines: vec![cart_line(&s, id, 1, CartDiscount::None)], ..Default::default() };
    let b = Cart { lines: vec![cart_line(&s, id, 2, CartDiscount::None)], ..Default::default() };
    let key = s.hold_counter_bill(&owner, &a).unwrap();
    assert!(s.switch_held_bill(&owner, key.id + 1, &b).is_err());
    assert_eq!(s.held_bills().unwrap().len(), 1);
    let (loaded, cart, held) = s.switch_held_bill(&owner, key.id, &b).unwrap();
    assert_eq!(loaded, key);
    assert_eq!(cart, a);
    assert_eq!(s.held_bills().unwrap().len(), 1);
    let held = held.unwrap();
    assert_eq!(s.held_bills().unwrap()[0].label, "Bill with 2 items");
    assert_eq!(s.held_cart(held.id).unwrap(), (held.token, b));
    assert_healthy(&s);
}

#[test]
fn old_dues_from_paper_ledger() {
    let (mut s, owner) = setup();
    let c = s.save_customer(&owner, None, &CustomerInput { name: "Old customer".into(), phone: "9000000001".into(), ..Default::default() }).unwrap();
    let v = s.save_vendor(&owner, None, &VendorInput { name: "Old vendor".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    s.add_opening_balance(&owner, "customer", c, rs(1_500), "From the khata").unwrap();
    s.add_opening_balance(&owner, "vendor", v, rs(8_000), "").unwrap();
    assert_eq!(s.customer(c).unwrap().dues, rs(1_500));
    assert_eq!(s.vendor(v).unwrap().payable, rs(8_000));
    s.receive_due(&owner, c, PaymentMode::Cash, rs(1_500), "").unwrap();
    s.pay_vendor(&owner, v, PaymentMode::Bank, rs(8_000), "").unwrap();
    assert_eq!(s.customer(c).unwrap().dues, Paise::ZERO);
    assert_eq!(s.vendor(v).unwrap().payable, Paise::ZERO);
    assert_eq!(s.account_balance(acct::RECEIVABLES).unwrap(), Paise::ZERO);
    assert_healthy(&s);
}

#[test]
fn cancelling_pays_only_for_work_done() {
    let (mut s, owner) = setup();
    let cutter = s.save_worker(&owner, None, "Ravi", "", "cutter").unwrap();
    let karigar = s.save_worker(&owner, None, "Salim", "", "tailor").unwrap();
    let book = |s: &mut Store| {
        s.create_tailoring_order(
            &owner,
            &TailoringOrderInput {
                customer: CartCustomer { name: "Asha".into(), phone: "9900990011".into(), ..Default::default() },
                due_on: Some(retail_store::clock::today() + time::Duration::days(3)),
                jobs: vec![JobInput { job_type: "Blouse".into(), fabric_source: "customer".into(), charge: rs(600), ..Default::default() }],
                ..Default::default()
            },
        )
        .unwrap()
        .0
    };
    // Cancelled while the cloth is with the cutter: only the cutter is owed.
    let o1 = book(&mut s);
    let j1 = s.tailoring_order(o1).unwrap().jobs[0].id;
    s.assign_workers(&owner, j1, Some((cutter, rs(120))), Some((karigar, rs(280)))).unwrap();
    s.set_tailoring_status(&owner, o1, "with_cutter", "").unwrap();
    s.cancel_tailoring_order(&owner, o1, "Customer changed mind", PaymentMode::Cash).unwrap();
    let pay = |s: &Store, id: i64| s.workers().unwrap().into_iter().find(|w| w.id == id).unwrap().payable;
    assert_eq!((pay(&s, cutter), pay(&s, karigar)), (rs(120), Paise::ZERO));
    // Cancelled before anyone touched it: nobody is owed.
    let o2 = book(&mut s);
    let j2 = s.tailoring_order(o2).unwrap().jobs[0].id;
    s.assign_workers(&owner, j2, Some((cutter, rs(120))), Some((karigar, rs(280)))).unwrap();
    s.cancel_tailoring_order(&owner, o2, "Booked by mistake", PaymentMode::Cash).unwrap();
    assert_eq!((pay(&s, cutter), pay(&s, karigar)), (rs(120), Paise::ZERO));
    assert_healthy(&s);
}

#[test]
fn an_order_ready_for_today_counts_as_due_today() {
    let (mut s, owner) = setup();
    let order = |s: &mut Store, phone: &str| {
        s.create_tailoring_order(
            &owner,
            &TailoringOrderInput {
                customer: CartCustomer { name: "Lakshmi".into(), phone: phone.into(), ..Default::default() },
                own_use: false,
                due_on: Some(retail_store::clock::today()),
                trial_on: None,
                notes: String::new(),
                jobs: vec![JobInput { job_type: "Blouse".into(), description: String::new(), fabric_source: "customer".into(), measurements: vec![], instructions: String::new(), charge: rs(600), pieces: 1 }],
                advance: vec![],
                upi_id: None,
            },
        )
        .unwrap()
        .0
    };
    let _waiting = order(&mut s, "9845012345");
    let ready = order(&mut s, "9845012346");
    s.set_tailoring_status(&owner, ready, "ready", "").unwrap();
    let day = s.today_summary().unwrap();
    assert_eq!((day.tailoring_due_today, day.tailoring_ready_today, day.tailoring_ready), (1, 1, 1));
    // Tailoring's "due today" is both, the same as its Due today tab.
    assert_eq!(s.tailoring_orders(OrderFilter::DueToday, "").unwrap().len() as i64, day.tailoring_due_today + day.tailoring_ready_today);
    assert!(s.tailoring_orders(OrderFilter::Overdue, "").unwrap().is_empty());
}

#[test]
fn owner_margins_follow_the_actual_discounted_preview_and_approval_floor() {
    use retail_store::sales::SaleMargin;
    let (mut s, owner) = setup();
    let ids = tshirt(&mut s, &owner);
    s.post_opening_stock(&owner, ids[0], Qty::units(5), rs(520)).unwrap();
    let mut cart = Cart { lines: vec![cart_line(&s, ids[0], 2, CartDiscount::None)], ..Default::default() };
    let policy = s.sale_pricing().unwrap();
    let line = |cart: &Cart| {
        let sale = s.preview_sale(cart).unwrap();
        policy.line(&cart.lines[0], &sale.lines[0], rs(520)).unwrap()
    };
    let full = line(&cart);
    assert_eq!((full.selling, full.floor, full.below), (rs(799), Paise(60_667), false));
    cart.bill_discount = rs(758).0;
    let loss = line(&cart);
    assert_eq!((loss.selling, loss.margin_bps(), loss.below), (rs(420), Some(-3000), true));
    assert_eq!(loss.floor, s.below_floor(&cart).unwrap()[0].floor);
    assert_eq!(SaleMargin::combined_bps(&[Some(full), Some(loss)]), Some(1042));
    assert_eq!(SaleMargin::combined_bps(&[Some(full),None]), None);
    let result = s.preview_sale(&cart).unwrap();
    assert!(policy.line(&cart.lines[0], &result.lines[0], Paise::ZERO).is_none());
    cart.lines[0].is_service = true;
    assert!(policy.line(&cart.lines[0], &result.lines[0], rs(520)).is_none());
    cart.lines[0].is_service = false;
    cart.bill_discount = 0;
    cart.lines[0].qty = 1500;
    cart.lines[0].unit_price = rs(630).0;
    s.set_setting("pricing.allowance_paise", "2000").unwrap();
    let preview = s.preview_sale(&cart).unwrap();
    let margin = s.sale_pricing().unwrap().line(&cart.lines[0], &preview.lines[0], rs(520)).unwrap();
    assert_eq!((margin.floor, margin.margin_bps(), margin.below), (rs(630), Some(1000), false));
    assert_healthy(&s);
}

#[test]
fn phone_review_is_bound_to_the_bill_tender_and_active_owner() {
    use std::time::{Duration, Instant};
    let (mut s, owner) = setup();
    let id = tshirt(&mut s, &owner)[0];
    s.post_opening_stock(&owner, id, Qty::units(6), rs(400)).unwrap();
    let staff_id = s.add_cashier(&owner, "Staff", "5173").unwrap();
    let staff = s.sign_in(staff_id, "5173").unwrap();
    s.change_own_pin(&staff, "5173", "6082").unwrap();
    s.pair_phone(&owner, "Demo phone", 4101, &[4; 64], false).unwrap();
    let phone = s.paired_phones().unwrap().remove(0);
    let cart = Cart { lines: vec![cart_line(&s, id, 2, CartDiscount::Percent(1000))], discount_reason: "Price match".into(), ..Default::default() };
    let co = cash(s.preview_sale(&cart).unwrap().totals.grand_total);
    let quote = |s: &Store| s.quote_for_phone(&staff, &cart, &co).unwrap();
    assert!(matches!(s.finalize_sale(&staff, &cart, &co), Err(StoreError::NeedsApproval(_))));
    assert_eq!(quote(&s).alerts().len(), 1);
    let until = Instant::now() + Duration::from_secs(240);
    let approve = |s: &mut Store| s.decide_review(quote(s), &phone, true, "Price match", until).unwrap().unwrap();
    assert!(s.decide_review(quote(&s), &phone, true, "Expired", Instant::now()).is_err());
    assert!(s.decide_review(quote(&s), &phone, true, "", until).is_err());
    assert!(s.phone_decisions(&phone, None).unwrap().is_empty());
    assert!(s.decide_review(quote(&s), &phone, false, "Check price", until).unwrap().is_none());
    let decisions = s.phone_decisions(&phone, None).unwrap();
    assert_eq!(decisions.len(), 1);
    let declined = decisions[0].id;
    assert!(!decisions[0].approved);
    assert_eq!(decisions[0].cashier, staff.name);
    assert_eq!(decisions[0].total, co.payments[0].1);
    assert!(s.phone_decision(&phone, -1).unwrap().is_none());
    let mut changed = cart.clone();
    changed.lines[0].discount = CartDiscount::Amount(15_980);
    let grant = approve(&mut s);
    assert!(s.finish_reviewed(&staff, &changed, &co, grant).is_err());
    let mut card = co.clone();
    card.payments[0].0 = PaymentMode::Card;
    let grant = approve(&mut s);
    assert!(s.finish_reviewed(&staff, &cart, &card, grant).is_err());
    assert!(s.invoices("", None, None, 1).unwrap().is_empty());
    assert_eq!(s.variant(id).unwrap().on_hand, Qty::units(6));
    let grant = approve(&mut s);
    let sale = s.finish_reviewed(&staff, &cart, &co, grant).unwrap();
    assert_eq!(s.invoice(sale.invoice_id).unwrap().cashier, staff.name);
    let decisions = s.phone_decisions(&phone, None).unwrap();
    assert_eq!(decisions.len(), 4);
    assert!(decisions[0].approved);
    assert_eq!(decisions[0].invoice_number.as_ref(), Some(&sale.number));
    assert!(decisions[1..].iter().all(|row| row.invoice_number.is_none()));
    let older = s.phone_decisions(&phone, Some(decisions[2].id)).unwrap();
    assert_eq!(older.len(), 1);
    assert_eq!(older[0].id, declined);
    let (row, receipt) = s.phone_decision(&phone, declined).unwrap().unwrap();
    assert_eq!(row.reason, "Check price");
    assert_eq!(receipt.lines.len(), 1);
    assert_eq!(receipt.lines[0].qty, Qty::units(2).0);
    assert_eq!(receipt.lines[0].price, rs(799).0);
    assert_eq!(receipt.lines[0].discount, 15_980);
    assert_eq!(receipt.amounts, quote(&s).amounts());
    let other = s.add_second_owner(&owner, "Partner", "6391").unwrap();
    let partner = s.sign_in(other, "6391").unwrap();
    s.change_own_pin(&partner, "6391", "7419").unwrap();
    s.pair_phone(&partner, "B", 3220, &[8; 64], false).unwrap();
    let other_phone = s.paired_phones().unwrap().into_iter().find(|p| p.owner_id == other).unwrap();
    assert!(s.phone_decisions(&other_phone, None).unwrap().is_empty());
    assert!(s.phone_decision(&other_phone, declined).unwrap().is_none());
    let by: i64 = s.conn().query_row("SELECT override_by FROM sales_invoices WHERE id=?1 AND override_reason LIKE '%Price match%'", [sale.invoice_id], |r| r.get(0)).unwrap();
    assert_eq!(by, owner.id);
    let applied: i64 = s.conn().query_row(
        "SELECT count(*) FROM audit_events WHERE action='sale.phone_applied' AND entity_id=?1 AND user_id=?2",
        [sale.invoice_id, owner.id], |r| r.get(0),
    ).unwrap();
    assert_eq!(applied, 1);
    let next = cash(co.payments[0].1);
    let q = s.quote_for_phone(&staff, &cart, &next).unwrap();
    let grant = s.decide_review(q, &phone, true, "Match", until).unwrap().unwrap();
    s.remove_phone(&owner, owner.id).unwrap();
    assert!(s.phone_decisions(&phone, None).is_err());
    assert!(s.phone_decision(&phone, declined).is_err());
    assert!(s.finish_reviewed(&staff, &cart, &next, grant).is_err());
    assert_eq!(s.variant(id).unwrap().on_hand, Qty::units(4));
    assert_healthy(&s);
}
