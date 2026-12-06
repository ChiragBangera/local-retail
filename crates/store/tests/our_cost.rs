//! The price on the vendor's bill and our cost (PRD §9.3a; the owner, 2026-11-29: "the cost
//! price in the bill is 260, the cost price for us is 273, that the system should calculate").
//! Under Composition the vendor's GST cannot be claimed back, so it is part of what a piece
//! costs the shop, wherever the piece comes in. A new vendor bill line starts at the price on
//! the item's last bill, never at our cost, or the GST would be added again ("I added 260, it
//! is showing 273").

use retail_domain::gst::GstScheme;
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft, PurchaseReturnLine};
use retail_store::setup::{CompanySetup, User};
use retail_store::Store;
use time::{Date, Duration};

mod common;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn shop(scheme: GstScheme) -> (Store, User) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    if scheme != GstScheme::Regular {
        s.set_gst_scheme(&owner, scheme, "", true).unwrap();
    }
    (s, owner)
}

fn item(s: &mut Store, owner: &User, name: &str) -> i64 {
    let pid = s
        .create_product_listed(
            owner,
            &ProductInput {
                item: name.into(),
                brand: "Jockey".into(),
                kind: ProductKind::Garment,
                hsn: "610910".into(),
                unit: "PCS".into(),
                variants: vec![VariantInput { size: "M".into(), price: rs(359), mrp: rs(359), ..Default::default() }],
                ..Default::default()
            },
        )
        .unwrap();
    s.product_variants(pid).unwrap()[0].variant_id
}

fn vendor(s: &mut Store, owner: &User, name: &str) -> i64 {
    s.save_vendor(owner, None, &VendorInput { name: name.into(), state_code: "29".into(), ..Default::default() }).unwrap()
}

fn draft(vendor: i64, no: &str, date: Date, vid: i64, rate: Paise) -> PurchaseDraft {
    PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: no.into(),
        bill_date: date,
        received_date: date,
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(2), rate, gst_rate_bps: 500, no_tags: true, ..Default::default() }],
    }
}

fn buy(s: &mut Store, owner: &User, d: &PurchaseDraft) -> i64 {
    let id = s.save_purchase_draft(owner, None, d).unwrap();
    s.post_purchase(owner, id, &[]).unwrap();
    id
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}

#[test]
fn under_composition_260_on_the_bill_is_273_to_the_shop() {
    let (mut s, owner) = shop(GstScheme::Composition);
    let vest = item(&mut s, &owner, "Vest");
    let brief = item(&mut s, &owner, "Brief");
    let jk = vendor(&mut s, &owner, "JK AGENCIES");
    let vj = vendor(&mut s, &owner, "KV TEXTILES");
    let new = vendor(&mut s, &owner, "NEW VENDOR");
    let today = retail_store::clock::today();

    // The app works out our cost from the price before GST: 5% up to ₹2,500 a piece, 18% above.
    assert_eq!(s.our_cost("610910", rs(260)).unwrap(), rs(273));
    assert_eq!(s.our_cost("610910", rs(3_000)).unwrap(), rs(3_540));

    // Never bought: nothing to start a line from, so it is typed.
    assert_eq!(s.last_purchase_rate_from(vest, Some(jk)).unwrap(), None);

    // Bought at 260 before GST: 260 on their bill, 273 to the shop, said together.
    let id = buy(&mut s, &owner, &draft(jk, "JK-1", today - Duration::days(30), vest, rs(260)));
    assert_eq!(s.variant(vest).unwrap().unit_cost, rs(273));
    let view = s.purchase_bill_view(id).unwrap();
    assert_eq!((view.lines[0].rate, view.lines[0].our_cost), (rs(260), rs(273)));
    let history = s.vendor_cost_history(vest).unwrap();
    assert_eq!((history[0].rate, history[0].our_cost), (rs(260), rs(273)));
    // The next bill starts at the 260 on theirs.
    assert_eq!(s.last_purchase_rate_from(vest, Some(jk)).unwrap(), Some((rs(260), 500)));

    // A newer bill from another vendor at 280: each vendor's bill starts at their own price,
    // and a vendor who never sold it starts at the newest from anyone.
    buy(&mut s, &owner, &draft(vj, "VJ-1", today, vest, rs(280)));
    let starts = |s: &Store, v: Option<i64>| s.last_purchase_rate_from(vest, v).unwrap().map(|(r, _)| r);
    assert_eq!(starts(&s, Some(jk)), Some(rs(260)));
    assert_eq!(starts(&s, Some(vj)), Some(rs(280)));
    assert_eq!(starts(&s, Some(new)), Some(rs(280)));
    assert_eq!(starts(&s, None), Some(rs(280)));
    // A draft is not in stock yet: it does not move where the next bill starts.
    s.save_purchase_draft(&owner, None, &draft(jk, "JK-2", today, vest, rs(999))).unwrap();
    assert_eq!(starts(&s, Some(jk)), Some(rs(260)));

    // Pieces already in the shop, at 260 before GST, are booked at 273 too.
    s.post_opening_stock(&owner, brief, Qty::units(3), rs(260)).unwrap();
    assert_eq!(s.variant(brief).unwrap().unit_cost, rs(273));
    assert_eq!(s.last_purchase_rate_from(brief, Some(jk)).unwrap(), None);

    // The vendor's report counts what was bought and sent back with the GST, our cost.
    s.post_purchase_return(&owner, jk, &[PurchaseReturnLine { variant_id: vest, qty: Qty::units(1), rate: rs(260), gst_rate_bps: 500 }], "Wrong size", None).unwrap();
    let h = s.vendor_history(jk, today - Duration::days(60), today).unwrap();
    assert_eq!((h.bought, h.sent_back), (rs(546), rs(273)));
    healthy(&s);
}

#[test]
fn a_shop_that_claims_the_gst_back_counts_the_price_itself() {
    let (mut s, owner) = shop(GstScheme::Regular);
    let vest = item(&mut s, &owner, "Vest");
    assert_eq!(s.our_cost("610910", rs(260)).unwrap(), rs(260));
    s.post_opening_stock(&owner, vest, Qty::units(3), rs(260)).unwrap();
    assert_eq!(s.variant(vest).unwrap().unit_cost, rs(260));
    let jk = vendor(&mut s, &owner, "JK AGENCIES");
    let id = buy(&mut s, &owner, &draft(jk, "JK-1", retail_store::clock::today(), vest, rs(270)));
    assert_eq!(s.purchase_bill_view(id).unwrap().lines[0].our_cost, rs(270));
    healthy(&s);
}
