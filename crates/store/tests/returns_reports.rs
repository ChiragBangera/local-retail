//! Returns insight reports: reasons, conditions, and responsibility counted apart; items
//! with their return rate; settlements by way; and the exceptions with who approved them.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::held::HeldAction;
use retail_store::nobill::{NoBillPolicy, NoBillRequest};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::Store;

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn sell(s: &mut Store, owner: &User, vid: i64, qty: i64) -> (i64, i64) {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::None, rate_override_bps: None }],
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let sale = s
        .finalize_sale(owner, &cart, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap();
    (sale.invoice_id, s.return_info(sale.invoice_id).unwrap().lines[0].line_id)
}

#[allow(clippy::too_many_arguments)]
fn back(s: &mut Store, owner: &User, inv: i64, line: i64, reason: &str, condition: &str, resp: &str, dest: Destination, mode: PaymentMode) {
    s.post_return(
        owner,
        &ReturnRequest {
            invoice_id: inv,
            lines: vec![(line, Qty::ONE)],
            reason: reason.into(),
            destination: dest,
            settlement: Settlement::Refund(mode),
            client_key: new_client_key(),
            late_override: None,
            condition: condition.into(),
            responsibility: resp.into(),
            claim: String::new(),
        },
    )
    .unwrap();
}

#[test]
fn returns_reports_count_reasons_items_settlements_and_exceptions() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "Ramesh".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(
            &owner,
            &ProductInput {
                sub_item: String::new(),
                item: "Kurti".into(), model: String::new(),
                brand: "Biba".into(),
                department: String::new(),
                category: String::new(),
                kind: ProductKind::Garment,
                hsn: "620444".into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![],
                variants: vec![VariantInput { size: "M".into(), color: "Teal".into(), price: rs(949), mrp: rs(1_199), ..Default::default() }],
            },
        );
    // The brand must be on the list first; add it and try again.
    let pid = match pid {
        Ok(p) => p,
        Err(_) => {
            s.add_detail_value(&owner, retail_store::details::Detail::Brand, "Biba").unwrap();
            s.create_product_listed(
                &owner,
                &ProductInput {
                    sub_item: String::new(),
                    item: "Kurti".into(), model: String::new(),
                    brand: "Biba".into(),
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
            .unwrap()
        }
    };
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    s.post_opening_stock(&owner, vid, Qty::units(20), rs(520)).unwrap();
    let (a, la) = sell(&mut s, &owner, vid, 3);
    let (b, lb) = sell(&mut s, &owner, vid, 1);
    back(&mut s, &owner, a, la, "Size too small", "New, with tags", "Not sure, check later", Destination::Available, PaymentMode::Cash);
    back(&mut s, &owner, b, lb, "Manufacturing defect", "Damaged or defective", "Maker or vendor quality", Destination::Damaged, PaymentMode::Card);
    let t = today();

    let r = s.return_reasons(t, t).unwrap();
    assert_eq!((r.pieces, r.returns, r.value, r.sold), (Qty::units(2), 2, rs(1_898), Qty::units(4)));
    assert_eq!(r.by_reason.iter().map(|l| (l.name.as_str(), l.pieces)).collect::<Vec<_>>(), [("Manufacturing defect", Qty::ONE), ("Size too small", Qty::ONE)]);
    assert!(r.by_condition.iter().any(|l| l.name == "Damaged or defective"));
    assert!(r.by_responsibility.iter().any(|l| l.name == "Maker or vendor quality"));

    let items = s.returns_by_item(t, t).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!((items[0].brand.as_str(), items[0].sold, items[0].returned, items[0].rate_bps()), ("Biba", Qty::units(4), Qty::units(2), Some(5_000)));
    assert_eq!(items[0].reasons.len(), 2);

    // The damaged piece is written off; a return without a bill and a claim after the window.
    let held = s.held_items().unwrap()[0].id;
    s.decide_held(&owner, held, Qty::ONE, HeldAction::WriteOff, "Torn, thrown away").unwrap();
    s.set_no_bill_policy(&owner, NoBillPolicy::ExchangeOnly).unwrap();
    s.post_no_bill_return(
        &owner,
        &OwnerOverride { owner: owner.clone(), reason: "Regular customer".into() },
        &NoBillRequest { variant_id: vid, qty: Qty::ONE, destination: Destination::Available, reason: "Changed mind".into(), condition: "New, with tags".into(), customer_name: String::new(), customer_phone: String::new(), client_key: new_client_key() },
    )
    .unwrap();
    let (c, lc) = sell(&mut s, &owner, vid, 1);
    s.conn().execute("UPDATE sales_invoices SET return_by = '2000-01-01', exchange_by = '2000-01-01' WHERE id = ?1", [c]).unwrap();
    s.post_return(
        &owner,
        &ReturnRequest {
            invoice_id: c,
            lines: vec![(lc, Qty::ONE)],
            reason: "Stitching or fabric problem".into(),
            destination: Destination::Repair,
            settlement: Settlement::ExchangeCredit,
            client_key: new_client_key(),
            late_override: Some(OwnerOverride { owner: owner.clone(), reason: "Seam opened".into() }),
            condition: "Needs repair or alteration".into(),
            responsibility: "Maker or vendor quality".into(),
            claim: "Stitching or fabric problem".into(),
        },
    )
    .unwrap();

    let settle = s.return_settlements(t, t).unwrap();
    let find = |how: &str| settle.iter().find(|l| l.how == how).map(|l| (l.returns, l.amount));
    assert_eq!(find("refund cash"), Some((1, rs(949))));
    assert_eq!(find("refund card"), Some((1, rs(949))));
    assert_eq!(find("exchange_credit"), Some((1, rs(949))));
    assert_eq!(find("no_bill"), Some((1, rs(949))));

    let ex = s.return_exceptions(t, t).unwrap();
    let kinds: Vec<&str> = ex.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, ["claim", "no_bill", "written_off"], "newest first");
    assert_eq!((ex[0].detail.as_str(), ex[0].by.as_str()), ("Stitching or fabric problem: Seam opened", "Ramesh"));
    assert!(ex[1].detail.ends_with("Regular customer") && ex[1].what.starts_with("Biba Kurti"));
    assert_eq!((ex[2].amount, ex[2].detail.as_str()), (rs(520), "Torn, thrown away"));
}
