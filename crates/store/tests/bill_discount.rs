//! A discount on the whole vendor bill (the user, 2026-12-06), besides each line's own: it
//! comes off the value before GST, shared over the lines by value, is kept with the draft as
//! typed, and the stock's cost and the books are after it.

use retail_domain::purchase::BillDiscount;
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::setup::{CompanySetup, User};

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn shop() -> (Store, User, i64, Vec<i64>) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(
            &owner,
            &ProductInput {
                item: "Jeans".into(),
                kind: ProductKind::Garment,
                hsn: "6203".into(),
                unit: "PCS".into(),
                variants: ["32", "34"].iter().map(|z| VariantInput { size: (*z).into(), price: rs(1_699), mrp: rs(1_999), ..Default::default() }).collect(),
                ..Default::default()
            },
        )
        .unwrap();
    let vids = s.product_variants(pid).unwrap().iter().map(|v| v.variant_id).collect();
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "Denim House".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    (s, owner, vendor, vids)
}

fn draft(vendor_id: i64, vids: &[i64], off: BillDiscount) -> PurchaseDraft {
    PurchaseDraft {
        vendor_id,
        supplier_bill_no: "DH-170".into(),
        bill_date: today(),
        received_date: today(),
        bill_discount: off,
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![
            PurchaseLineDraft { variant_id: vids[0], qty: Qty::units(3), rate: rs(810), gst_rate_bps: 500, no_tags: false, ..Default::default() },
            PurchaseLineDraft { variant_id: vids[1], qty: Qty::units(3), rate: rs(840), discount_bps: 1_000, gst_rate_bps: 500, no_tags: false, ..Default::default() },
        ],
    }
}

#[test]
fn a_discount_on_the_whole_bill_is_kept_and_costs_the_stock_after_it() {
    let (mut s, owner, vendor, vids) = shop();
    // Before GST: 2,430 + (2,520 less 10%) 2,268 = 4,698; 2% off is ₹93.96.
    let id = s.save_purchase_draft(&owner, None, &draft(vendor, &vids, BillDiscount::Percent(200))).unwrap();
    assert_eq!(s.purchase_draft(id).unwrap().bill_discount, BillDiscount::Percent(200), "kept as typed");
    let v = s.purchase_bill_view(id).unwrap();
    assert_eq!((v.bill_discount_typed.as_str(), v.bill_discount, v.taxable), ("2%", Paise(9_396), Paise(469_800 - 9_396)));

    // Changed to ₹100 off, on the same draft.
    s.save_purchase_draft(&owner, Some(id), &draft(vendor, &vids, BillDiscount::Amount(rs(100)))).unwrap();
    assert_eq!(s.purchase_draft(id).unwrap().bill_discount, BillDiscount::Amount(rs(100)));
    let v = s.purchase_bill_view(id).unwrap();
    assert_eq!((v.bill_discount, v.taxable), (rs(100), rs(4_598)));
    assert_eq!(v.total, v.taxable + v.gst);
    // ₹100 shared by value: 2,430 of 4,698 is ₹51.72 on the first line, ₹48.28 on the second.
    assert_eq!(v.lines[0].our_cost, Paise(div3(243_000 - 5_172)), "our cost is after the bill's discount");

    // More than the bill is refused.
    assert!(s.save_purchase_draft(&owner, Some(id), &draft(vendor, &vids, BillDiscount::Amount(rs(4_699)))).is_err());

    s.post_purchase(&owner, id, &[]).unwrap();
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
    assert_eq!(inv, rs(4_598), "the stock is worth what was paid before GST, after the bill's discount");
    let owed = s.vendors("").unwrap()[0].payable;
    assert_eq!(owed, s.purchase_bill_view(id).unwrap().total);
}

fn div3(paise: i64) -> i64 {
    (paise * 10 + 15) / 30
}
