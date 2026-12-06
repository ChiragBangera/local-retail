//! The same vendor twice: refused when added or edited, asked about when the name is a letter
//! or two from another's, and joined into one when two records were made before.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft, PurchaseReturnLine};
use retail_store::same_vendor::Why;
use retail_store::setup::{CompanySetup, User};
use rusqlite::params;

mod common;
use common::Listed;

const GSTIN_A: &str = "29BBBBB0000B1ZP";
const GSTIN_B: &str = "29CCCCC0000C1ZG";

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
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
                item: "Shirt".into(),
                kind: ProductKind::Garment,
                hsn: "6205".into(),
                unit: "PCS".into(),
                variants: vec![VariantInput { size: "M".into(), color: "Blue".into(), price: rs(999), mrp: rs(1_199), ..Default::default() }],
                ..Default::default()
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    (s, owner, vid)
}

fn vendor(name: &str, gstin: &str) -> VendorInput {
    VendorInput { name: name.into(), gstin: gstin.into(), state_code: "29".into(), ..Default::default() }
}

/// A record made before the check, as the shop has them.
fn old_duplicate(s: &Store, name: &str, gstin: &str, phone: &str) -> i64 {
    s.conn()
        .execute("INSERT INTO vendors(name, phone, state_code, gstin, created_at) VALUES (?1, ?2, '29', ?3, '2026-11-01 10:00:00')", params![name, phone, gstin])
        .unwrap();
    s.conn().last_insert_rowid()
}

fn bill(s: &mut Store, owner: &User, vendor_id: i64, variant: i64, no: &str, qty: i64, code: &str) -> i64 {
    let d = PurchaseDraft {
        vendor_id,
        supplier_bill_no: no.into(),
        bill_date: today(),
        received_date: today(),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: variant, qty: Qty::units(qty), rate: rs(500), gst_rate_bps: 500, vendor_code: code.into(), ..Default::default() }],
    };
    let id = s.save_purchase_draft(owner, None, &d).unwrap();
    s.post_purchase(owner, id, &[]).unwrap();
    id
}

#[test]
fn a_vendor_with_the_same_gstin_or_name_is_refused() {
    let (mut s, owner, _) = shop();
    s.save_vendor(&owner, None, &vendor("Example Clothing Company", GSTIN_A)).unwrap();
    s.save_vendor(&owner, None, &vendor("Metro Apparel", "")).unwrap();

    let err = s.save_vendor(&owner, None, &vendor("Example Clothing Co", &GSTIN_A.to_lowercase())).unwrap_err().to_string();
    assert_eq!(err, "EXAMPLE CLOTHING COMPANY already has this GSTIN. Choose it from the list instead");
    let err = s.save_vendor(&owner, None, &vendor("metro  apparel.", "")).unwrap_err().to_string();
    assert_eq!(err, "METRO APPAREL is already a vendor. Choose it from the list instead");
    assert!(s.save_vendor(&owner, None, &vendor("M.E.T.R.O Apparel", GSTIN_B)).is_err(), "one GSTIN only is still the same name");
    assert_eq!(s.vendors("").unwrap().len(), 2);

    // Two businesses with one name stay apart when each has its own GSTIN.
    s.save_vendor(&owner, None, &vendor("Example Clothing Company", GSTIN_B)).unwrap();
    assert_eq!(s.vendors("").unwrap().len(), 3);

    // A name a letter or two from another's is only asked about.
    let alike = s.vendor_look_alikes("Metro Aparel", None).unwrap();
    assert_eq!(alike.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["METRO APPAREL"]);
    assert!(s.vendor_look_alikes("Metro Apparel", None).unwrap().is_empty(), "the same name is refused, not asked about");
    assert!(s.vendor_look_alikes("Kanchi Silks", None).unwrap().is_empty());
    s.save_vendor(&owner, None, &vendor("Metro Aparel", "")).unwrap();
}

#[test]
fn an_edit_may_not_make_a_vendor_repeat_another() {
    let (mut s, owner, _) = shop();
    let a = s.save_vendor(&owner, None, &vendor("City Garments", GSTIN_A)).unwrap();
    let b = s.save_vendor(&owner, None, &vendor("Kanchi Silks", "")).unwrap();
    let err = s.save_vendor(&owner, Some(b), &vendor("Kanchi Silks", GSTIN_A)).unwrap_err().to_string();
    assert!(err.starts_with("CITY GARMENTS already has this GSTIN. If it is the same vendor, use Same vendor twice?"), "{err}");
    assert!(s.save_vendor(&owner, Some(b), &vendor("City  Garments", "")).is_err());
    // Its own name and GSTIN are not a repeat.
    s.save_vendor(&owner, Some(a), &VendorInput { phone: "9800000001".into(), ..vendor("City Garments", GSTIN_A) }).unwrap();

    // A record that repeated another before the check can still be edited.
    let dup = old_duplicate(&s, "CITY GARMENT", GSTIN_A, "");
    s.save_vendor(&owner, Some(dup), &VendorInput { phone: "9800000002".into(), ..vendor("City Garment", GSTIN_A) }).unwrap();
    assert_eq!(s.vendor(dup).unwrap().phone, "9800000002");
}

#[test]
fn the_vendors_page_finds_the_same_vendor_twice() {
    let (mut s, owner, _) = shop();
    let a = s.save_vendor(&owner, None, &vendor("Sample Collection", GSTIN_A)).unwrap();
    let a2 = old_duplicate(&s, "SAMPLE COLLETION", GSTIN_A, "");
    let b = s.save_vendor(&owner, None, &vendor("Example Clothing Company", GSTIN_B)).unwrap();
    let b2 = old_duplicate(&s, "EXAMPLE CLOTHING COMPANY", GSTIN_B, "");
    let c = s.save_vendor(&owner, None, &vendor("Metro Apparel", "")).unwrap();
    let c2 = old_duplicate(&s, "METRO APPARELS", "", "");

    let groups = s.same_vendor_groups().unwrap();
    let ids: Vec<(Vec<i64>, Why)> = groups.iter().map(|(g, w)| (g.iter().map(|v| v.id).collect(), *w)).collect();
    assert_eq!(ids, [(vec![b, b2], Why::Gstin), (vec![a, a2], Why::Gstin)], "in name order; a name a letter apart is not surely the same");

    let sug = s.same_vendor_suggestions(a).unwrap();
    assert_eq!(sug.iter().map(|(v, w)| (v.id, *w)).collect::<Vec<_>>(), [(a2, Why::Gstin)]);
    let sug = s.same_vendor_suggestions(c).unwrap();
    assert_eq!(sug.iter().map(|(v, w)| (v.id, *w)).collect::<Vec<_>>(), [(c2, Why::LooksAlike)]);
}

#[test]
fn joining_moves_everything_to_the_kept_vendor() {
    let (mut s, owner, shirt) = shop();
    let keep = s.save_vendor(&owner, None, &VendorInput { phone: "9800000003".into(), ..vendor("Sample Collection", GSTIN_A) }).unwrap();
    let other = old_duplicate(&s, "SAMPLE COLLETION", "", "9800000004");
    s.conn().execute("UPDATE vendors SET payment_terms_days = 30, notes = 'Ask for Ravi' WHERE id = ?1", [other]).unwrap();

    bill(&mut s, &owner, keep, shirt, "RR-1", 10, "SH-01");
    bill(&mut s, &owner, other, shirt, "RR-2", 6, "SHIRT-1");
    bill(&mut s, &owner, other, shirt, "RR-1", 2, "");
    s.pay_vendor(&owner, other, PaymentMode::Cash, rs(1_000), "").unwrap();
    s.add_opening_balance(&owner, "vendor", other, rs(700), "Old ledger").unwrap();
    s.post_purchase_return(&owner, other, &[PurchaseReturnLine { variant_id: shirt, qty: Qty::units(1), rate: rs(500), gst_rate_bps: 500 }], "Torn", None).unwrap();
    healthy(&s);

    let owed_before: Paise = s.vendors("").unwrap().iter().map(|v| v.payable).sum();
    let rec = s.vendor_records(other).unwrap();
    assert_eq!((rec.bills, rec.drafts, rec.returns, rec.payments), (2, 0, 1, 1));
    assert_eq!(s.bill_numbers_on_both(keep, other).unwrap(), ["RR-1"], "probably one bill entered twice");

    // Not by a cashier, not with itself.
    let cashier = User { role: "cashier".into(), ..owner.clone() };
    assert!(s.join_vendors(&cashier, keep, other).is_err());
    assert!(s.join_vendors(&owner, keep, keep).is_err());

    s.join_vendors(&owner, keep, other).unwrap();
    healthy(&s);
    let all = s.vendors("").unwrap();
    assert_eq!(all.len(), 1);
    let v = &all[0];
    assert_eq!(v.id, keep);
    assert_eq!(v.payable, owed_before, "what the shop owes adds up the same");
    assert_eq!((v.phone.as_str(), v.gstin.as_str(), v.payment_terms_days, v.notes.as_str()), ("9800000003", GSTIN_A, 30, "Ask for Ravi"));
    let rec = s.vendor_records(keep).unwrap();
    assert_eq!((rec.bills, rec.returns, rec.payments), (3, 1, 1));
    // The kept vendor's own code for the shirt stays.
    assert_eq!(s.vendor_code(keep, shirt).unwrap(), "SH-01");
    let st = s.party_statement(true, keep, today(), today()).unwrap();
    assert!(st.entries.len() >= 6, "bills, payment, old dues, and goods sent back are on one statement: {}", st.entries.len());
    assert_eq!(st.closing, owed_before);
    assert!(s.vendor(other).is_err());
}

#[test]
fn two_businesses_are_not_joined() {
    let (mut s, owner, _) = shop();
    let a = s.save_vendor(&owner, None, &vendor("Example Clothing Company", GSTIN_A)).unwrap();
    let b = s.save_vendor(&owner, None, &vendor("Example Clothing Company", GSTIN_B)).unwrap();
    let err = s.join_vendors(&owner, a, b).unwrap_err().to_string();
    assert!(err.contains("different GSTINs"), "{err}");
    let c = s.save_vendor(&owner, None, &VendorInput { state_code: "33".into(), ..vendor("Kanchi Silks", "") }).unwrap();
    let d = s.save_vendor(&owner, None, &vendor("Kanchi Silk House", "")).unwrap();
    let err = s.join_vendors(&owner, c, d).unwrap_err().to_string();
    assert!(err.contains("different states"), "{err}");
    assert_eq!(s.vendors("").unwrap().len(), 4);
}

#[test]
fn a_vendor_added_by_mistake_is_deleted_and_one_with_records_is_kept() {
    let (mut s, owner, shirt) = shop();
    let mistake = s.save_vendor(&owner, None, &vendor("Metro Apparel", GSTIN_A)).unwrap();
    let used = s.save_vendor(&owner, None, &vendor("Kanchi Silks", "")).unwrap();
    bill(&mut s, &owner, used, shirt, "KS-1", 4, "KS-SH");
    s.pay_vendor(&owner, used, PaymentMode::Cash, rs(500), "").unwrap();
    let draft_only = s.save_vendor(&owner, None, &vendor("City Garments", "")).unwrap();
    let d = PurchaseDraft {
        vendor_id: draft_only,
        supplier_bill_no: "CG-9".into(),
        bill_date: today(),
        received_date: today(),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: shirt, qty: Qty::units(1), rate: rs(500), gst_rate_bps: 500, ..Default::default() }],
    };
    s.save_purchase_draft(&owner, None, &d).unwrap();

    assert!(s.vendor_in_use(mistake).unwrap().is_empty());
    assert_eq!(s.vendor_in_use(used).unwrap(), ["1 vendor bill", "1 payment"]);
    assert_eq!(s.vendor_in_use(draft_only).unwrap(), ["1 vendor bill being entered"]);

    // Not by a cashier; one with records stays, saying why.
    let cashier = User { role: "cashier".into(), ..owner.clone() };
    assert!(s.delete_vendor(&cashier, mistake).is_err());
    let err = s.delete_vendor(&owner, used).unwrap_err().to_string();
    assert!(err.starts_with("KANCHI SILKS has 1 vendor bill and 1 payment, kept for your books and GST"), "{err}");
    assert!(s.delete_vendor(&owner, draft_only).is_err());

    s.delete_vendor(&owner, mistake).unwrap();
    assert!(s.vendor(mistake).is_err());
    assert_eq!(s.vendors("").unwrap().len(), 2);
    healthy(&s);
    // Its GSTIN is free for the right vendor now.
    s.save_vendor(&owner, None, &vendor("Metro Apparels", GSTIN_A)).unwrap();
}
