//! Vendor quality claims: a defective piece a customer returned is claimed from the vendor
//! bill it came on, waits without moving money, and is settled by a debit note, a new piece,
//! or a refusal that puts it back among the held items.

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::claims::ClaimOutcome;
use retail_store::held::{HeldAction, HeldState};
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, new_client_key};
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

fn setup() -> (Store, User, i64, i64, i64) {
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
    let metro = s.save_vendor(&owner, None, &VendorInput { name: "METRO APPAREL".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let kanchi = s.save_vendor(&owner, None, &VendorInput { name: "KANCHI SILKS".into(), state_code: "33".into(), ..Default::default() }).unwrap();
    let draft = PurchaseDraft {
        vendor_id: metro,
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
    (s, owner, vid, metro, kanchi)
}

/// Sells `qty` and takes them all back as damaged.
fn sell_and_return_damaged(s: &mut Store, owner: &User, vid: i64, qty: i64) {
    let v = s.variant(vid).unwrap();
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::None, rate_override_bps: None }],
        ..Default::default()
    };
    let total = s.preview_sale(&cart).unwrap().totals.grand_total;
    let sale = s
        .finalize_sale(owner, &cart, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap();
    let line = s.return_info(sale.invoice_id).unwrap().lines[0].line_id;
    s.post_return(
        owner,
        &ReturnRequest {
            invoice_id: sale.invoice_id,
            lines: vec![(line, Qty::units(qty))],
            reason: "Manufacturing defect".into(),
            destination: Destination::Damaged,
            settlement: Settlement::Refund(PaymentMode::Cash),
            client_key: new_client_key(),
            late_override: None,
            condition: "Damaged or defective".into(),
            responsibility: "Maker or vendor quality".into(),
            claim: String::new(),
        },
    )
    .unwrap();
}

#[test]
fn claims_wait_then_settle_by_debit_note_new_piece_or_refusal() {
    let (mut s, owner, vid, metro, kanchi) = setup();
    sell_and_return_damaged(&mut s, &owner, vid, 3);
    let held = s.held_items().unwrap();
    assert_eq!((held[0].qty, held[0].value, held[0].state), (Qty::units(3), rs(1_560), HeldState::Damaged));
    let damaged = held[0].id;

    // Where it can go: Metro's bill first, then each vendor with the bill not known.
    let sources = s.claim_sources(vid).unwrap();
    assert_eq!(sources[0].bill_id.is_some(), true);
    assert!(sources[0].label.starts_with("METRO APPAREL · bill MA-1 of "), "{}", sources[0].label);
    assert_eq!((sources[0].rate, sources[0].gst_rate_bps), (rs(520), 500));
    assert_eq!(sources[1..].iter().map(|x| x.label.as_str()).collect::<Vec<_>>(), ["KANCHI SILKS (bill not known)", "METRO APPAREL (bill not known)"]);
    let bill = sources[0].bill_id;

    // Checks: owner only, a problem, the bill must be that vendor's and have the item.
    s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = s.sign_in_pin("1357").unwrap();
    assert!(matches!(s.open_vendor_claim(&cashier, damaged, Qty::units(2), metro, bill, "Seam opens"), Err(StoreError::NeedsApproval(_))));
    assert!(s.open_vendor_claim(&owner, damaged, Qty::units(2), metro, bill, "  ").is_err());
    assert!(s.open_vendor_claim(&owner, damaged, Qty::units(2), kanchi, bill, "Seam opens").is_err());

    // Two of the three are claimed: they wait for the vendor, and no money moves.
    let held_before = s.account_balance(acct::STOCK_HELD).unwrap();
    let payable_before = s.vendor(metro).unwrap().payable;
    let vc1 = s.open_vendor_claim(&owner, damaged, Qty::units(2), metro, bill, "Seam opens at the side").unwrap();
    assert!(vc1.starts_with("VC/"), "{vc1}");
    assert_eq!(s.account_balance(acct::STOCK_HELD).unwrap(), held_before);
    assert_eq!(s.vendor(metro).unwrap().payable, payable_before);
    healthy(&s);
    let held = s.held_items().unwrap();
    let waiting = held.iter().find(|h| h.state == HeldState::Vendor).unwrap().clone();
    assert_eq!((waiting.qty, waiting.value), (Qty::units(2), rs(1_040)));
    assert_eq!(held.iter().find(|h| h.id == damaged).unwrap().qty, Qty::ONE);
    // Waiting pieces cannot be decided or claimed again until the vendor answers.
    assert!(s.decide_held(&owner, waiting.id, Qty::ONE, HeldAction::WriteOff, "Thrown").is_err());
    assert!(s.open_vendor_claim(&owner, waiting.id, Qty::ONE, metro, bill, "Again").is_err());
    let open = s.vendor_claims(true).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!((open[0].number.as_str(), open[0].vendor.as_str(), open[0].qty, open[0].value, open[0].days), (vc1.as_str(), "METRO APPAREL", Qty::units(2), rs(1_040), 0));
    assert!(open[0].bill.starts_with("MA-1 of "), "{}", open[0].bill);

    // Metro takes them back: a debit note at the bill's rate with 5% GST, off what is owed.
    assert!(matches!(s.resolve_vendor_claim(&cashier, open[0].id, ClaimOutcome::Replaced, ""), Err(StoreError::NeedsApproval(_))));
    let input_gst = s.account_balance(acct::INPUT_CGST).unwrap() + s.account_balance(acct::INPUT_SGST).unwrap();
    let msg = s.resolve_vendor_claim(&owner, open[0].id, ClaimOutcome::DebitNote { rate: rs(520), gst_rate_bps: 500, refund: None }, "Collected by their salesman").unwrap();
    assert!(msg.contains("debit note DN/"), "{msg}");
    assert_eq!(s.vendor(metro).unwrap().payable, payable_before - rs(1_092));
    assert_eq!(s.account_balance(acct::STOCK_HELD).unwrap(), held_before - rs(1_040));
    assert_eq!(s.account_balance(acct::INPUT_CGST).unwrap() + s.account_balance(acct::INPUT_SGST).unwrap(), input_gst - rs(52));
    healthy(&s);
    let done = s.vendor_claim(open[0].id).unwrap();
    assert_eq!(done.status, "debit_note");
    assert!(done.debit_note.starts_with("DN/"));
    assert!(s.resolve_vendor_claim(&owner, done.id, ClaimOutcome::Replaced, "").is_err(), "settled once");
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(7), "the pieces went back to the vendor, not to the shelf");

    // The last piece, bill not known: Metro sends a new one, which goes on sale at the
    // defective piece's cost.
    let vc2 = s.open_vendor_claim(&owner, damaged, Qty::ONE, metro, None, "Colour ran in the first wash").unwrap();
    let c2 = s.vendor_claims(true).unwrap().into_iter().find(|c| c.number == vc2).unwrap();
    assert_eq!(c2.bill, "");
    s.resolve_vendor_claim(&owner, c2.id, ClaimOutcome::Replaced, "").unwrap();
    assert_eq!(s.variant(vid).unwrap().on_hand, Qty::units(8));
    assert_eq!(s.account_balance(acct::STOCK_HELD).unwrap(), Paise::ZERO);
    healthy(&s);

    // A refusal needs what the vendor said and puts the piece back among the held items.
    sell_and_return_damaged(&mut s, &owner, vid, 1);
    let h = s.held_items().unwrap()[0].id;
    let vc3 = s.open_vendor_claim(&owner, h, Qty::ONE, metro, bill, "Button missing").unwrap();
    let c3 = s.vendor_claims(true).unwrap().into_iter().find(|c| c.number == vc3).unwrap();
    assert!(s.resolve_vendor_claim(&owner, c3.id, ClaimOutcome::Refused, "").is_err());
    s.resolve_vendor_claim(&owner, c3.id, ClaimOutcome::Refused, "Says it was fine when sent").unwrap();
    let back = s.held_items().unwrap();
    assert_eq!((back.len(), back[0].state), (1, HeldState::Damaged));
    assert_eq!(s.vendor_claim(c3.id).unwrap().status, "rejected");
    assert!(s.vendor_claims(true).unwrap().is_empty());
    healthy(&s);

    // The accountant's session changes nothing.
    s.set_read_only(true);
    assert!(s.open_vendor_claim(&owner, back[0].id, Qty::ONE, metro, None, "x").is_err());
    s.set_read_only(false);
    let events: i64 = s.conn().query_row("SELECT COUNT(*) FROM audit_events WHERE action LIKE 'vendor_claim.%'", [], |r| r.get(0)).unwrap();
    assert_eq!(events, 6);
}
