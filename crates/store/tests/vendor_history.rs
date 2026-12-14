//! Vendor history and comparison (Stock and Vendor Intelligence PRD §15 Stage A): what each
//! vendor supplied, sent back, claimed, the margin it is expected to make, and how rates moved;
//! items bought from more than one vendor side by side; and the vendor's terms.

use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft, PurchaseReturnLine};
use retail_store::setup::{CompanySetup, User};
use retail_store::vendor_history::VendorTerms;
use retail_store::{Store, StoreError};
use time::{Date, Duration};

mod common;
use common::SignInByPin;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn bill(s: &mut Store, owner: &User, vendor_id: i64, no: &str, day: Date, lines: &[(i64, i64, i64)], post: bool) {
    let d = PurchaseDraft {
        vendor_id,
        supplier_bill_no: no.into(),
        bill_date: day,
        received_date: day,
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: lines.iter().map(|&(v, q, r)| PurchaseLineDraft { variant_id: v, qty: Qty::units(q), rate: rs(r), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }).collect(),
    };
    let id = s.save_purchase_draft(owner, None, &d).unwrap();
    if post {
        s.post_purchase(owner, id, &[]).unwrap();
    }
}

#[test]
fn a_vendors_history_and_the_comparison() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(
            &owner,
            &ProductInput {
                sub_item: String::new(),
                item: "Kurti".into(),
                model: String::new(),
                brand: String::new(),
                department: String::new(),
                category: String::new(),
                kind: ProductKind::Garment,
                hsn: "620444".into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![],
                variants: vec![
                    VariantInput { size: "M".into(), color: "Teal".into(), price: rs(1_050), mrp: rs(1_199), ..Default::default() },
                    VariantInput { size: "L".into(), color: "Teal".into(), price: rs(1_050), mrp: rs(1_199), ..Default::default() },
                ],
            },
        )
        .unwrap();
    let v = s.product_variants(pid).unwrap();
    let (m, l) = (v[0].variant_id, v[1].variant_id);
    let metro = s.save_vendor(&owner, None, &VendorInput { name: "METRO APPAREL".into(), state_code: "29".into(), payment_terms_days: 30, ..Default::default() }).unwrap();
    let kanchi = s.save_vendor(&owner, None, &VendorInput { name: "KANCHI SILKS".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let t = retail_store::clock::today();

    bill(&mut s, &owner, metro, "MA-1", t - Duration::days(60), &[(m, 10, 500), (l, 10, 500)], true);
    bill(&mut s, &owner, metro, "MA-2", t - Duration::days(10), &[(m, 5, 540), (l, 5, 520)], true);
    bill(&mut s, &owner, kanchi, "KS-1", t - Duration::days(5), &[(m, 4, 480)], true);
    // A draft changes nothing until it is checked and posted.
    bill(&mut s, &owner, metro, "MA-3", t, &[(m, 50, 100)], false);
    s.post_purchase_return(&owner, metro, &[PurchaseReturnLine { variant_id: m, qty: Qty::units(2), rate: rs(540), gst_rate_bps: 500 }], "Colour runs", None).unwrap();

    // The last 30 days: only the second Metro bill.
    let month = s.vendor_history(metro, t - Duration::days(30), t).unwrap();
    assert_eq!((month.bills, month.bought), (1, rs(5_300)));
    assert_eq!((month.returns, month.sent_back), (1, rs(1_080)));
    assert_eq!(month.sent_back_bps(), Some(2_038));
    assert_eq!(month.terms.credit_days, 30);
    // Sold at ₹1,050 with 5% GST, ₹1,000 before GST: ₹10,000 against ₹5,300.
    assert_eq!(month.margin_bps, Some(4_700));
    assert_eq!((month.went_up, month.went_down), (1, 0));
    let k = &month.items[0];
    assert_eq!((k.qty, k.bills, k.last_low, k.last_high), (Qty::units(10), 1, rs(520), rs(540)));
    // M went from ₹500 to ₹540 (8%), on a bill before the period.
    assert_eq!((k.change_bps, k.was), (Some(800), rs(500)));
    assert_eq!(k.sent_back, Qty::units(2));

    let quarter = s.vendor_history(metro, t - Duration::days(90), t).unwrap();
    assert_eq!((quarter.bills, quarter.bought), (2, rs(15_300)));
    assert_eq!(quarter.items[0].bills, 2);

    // Kanchi's only bill has nothing to compare with.
    let ks = s.vendor_history(kanchi, t - Duration::days(30), t).unwrap();
    assert_eq!((ks.items[0].change_bps, ks.went_up), (None, 0));

    // Side by side: Kanchi at ₹480 a piece against Metro's ₹530 on average.
    let cmp = s.vendor_comparison(t - Duration::days(30), t).unwrap();
    assert_eq!(cmp.len(), 1);
    let c = &cmp[0];
    assert_eq!(c.vendors.iter().map(|v| (v.vendor.as_str(), v.avg_rate)).collect::<Vec<_>>(), [("KANCHI SILKS", rs(480)), ("METRO APPAREL", rs(530))]);
    assert_eq!(c.gap_bps, 1_042);
    assert_eq!(c.vendors[1].sent_back, Qty::units(2));
    // Before Kanchi's bill only Metro supplied it.
    assert!(s.vendor_comparison(t - Duration::days(90), t - Duration::days(6)).unwrap().is_empty());

    // Terms: the owner notes them; nobody else can.
    s.set_vendor_terms(&owner, metro, VendorTerms { credit_days: 45, lead_days: 7, min_order: rs(10_000) }).unwrap();
    assert_eq!(s.vendor_terms(metro).unwrap(), VendorTerms { credit_days: 45, lead_days: 7, min_order: rs(10_000) });
    assert_eq!(s.vendor(metro).unwrap().payment_terms_days, 45);
    assert!(s.set_vendor_terms(&owner, metro, VendorTerms { lead_days: 400, ..Default::default() }).is_err());
    let ravi_id = s.add_cashier(&owner, "Ravi", "5173").unwrap();
    let ravi = s.sign_in_pin("5173").unwrap();
    assert_eq!(ravi.id, ravi_id);
    assert!(s.set_vendor_terms(&ravi, metro, VendorTerms::default()).is_err());

    // Costs are for the owner and the accountant.
    s.set_counter_only(true);
    assert!(matches!(s.vendor_history(metro, t, t), Err(StoreError::NeedsApproval(_))));
    assert!(s.vendor_comparison(t, t).is_err());
    s.set_counter_only(false);
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}
