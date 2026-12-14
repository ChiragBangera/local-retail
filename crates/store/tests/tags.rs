//! Price tag design (PRD §7.3): owner only, checked before saving, audited, and an older
//! saved tag size still prints, now with a QR code.

mod common;
use common::SignInByPin;

use retail_domain::tags::{TagCode, TagLayout, TagLines};
use retail_store::setup::CompanySetup;
use retail_store::{Store, StoreError};

#[test]
fn tag_design_is_the_owners_and_is_checked_before_saving() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    // Nothing saved: the default QR tag.
    assert_eq!(s.tag_layout().unwrap(), TagLayout::default());
    // A size picked before tag design existed is kept, as a QR tag.
    s.set_setting("printer.tag_size", "38x25").unwrap();
    let old = s.tag_layout().unwrap();
    assert_eq!((old.width, old.height, old.code), (380, 250, TagCode::Qr));

    let shop = TagLayout { width: 508, height: 274, qr: 180, upside_down: true, lines: TagLines { shop: false, ..Default::default() }, ..Default::default() };
    s.save_tag_layout(&owner, &shop).unwrap();
    assert_eq!(s.tag_layout().unwrap(), shop);
    let audited: i64 = s.conn().query_row("SELECT COUNT(*) FROM audit_events WHERE action = 'tag_layout.save' AND detail = ?1", [shop.summary()], |r| r.get(0)).unwrap();
    assert_eq!(audited, 1);

    // A design that cannot print is refused and the saved one stays.
    let too_wide = TagLayout { across: 3, width: 380, gap: 30, ..shop };
    assert!(matches!(s.save_tag_layout(&owner, &too_wide), Err(StoreError::Invalid(m)) if m.contains("wider than a label printer")));
    assert_eq!(s.tag_layout().unwrap(), shop);

    // A cashier cannot change it.
    s.add_cashier(&owner, "Ravi", "7391").unwrap();
    let cashier = s.sign_in_pin("7391").unwrap();
    assert!(matches!(s.save_tag_layout(&cashier, &TagLayout::default()), Err(StoreError::NeedsApproval(_))));
    assert_eq!(s.tag_layout().unwrap(), shop);
}

/// Other details on tags (the user, 2026-11-26): the owner picks from the section, the
/// category, and the shop's own details; each tag prints the values its product has, in the
/// order offered; a detail removed since is left out.
#[test]
fn the_owner_picks_other_details_for_tags() {
    use retail_domain::Paise;
    use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
    use retail_store::details::Detail;
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.add_detail_kind(&owner, "Fabric").unwrap();
    s.add_detail_kind(&owner, "Fit").unwrap();
    for (d, v) in [(Detail::Item, "Shirt"), (Detail::Section, "Menswear"), (Detail::Other("Fabric".into()), "Cotton"), (Detail::Other("Fit".into()), "Slim"), (Detail::Size, "M")] {
        s.add_detail_value(&owner, d, v).unwrap();
    }
    let choices: Vec<String> = s.tag_detail_choices().unwrap().into_iter().map(|(k, _)| k).collect();
    assert_eq!(choices, ["section", "category", "other:fabric", "other:fit"]);
    assert!(s.tag_details().unwrap().is_empty(), "none at first");

    let pid = s
        .create_product(
            &owner,
            &ProductInput {
                item: "Shirt".into(),
                department: "Menswear".into(),
                kind: ProductKind::Garment,
                hsn: "6205".into(),
                unit: "PCS".into(),
                attributes: vec![("Fabric".into(), "Cotton".into())],
                variants: vec![VariantInput { size: "M".into(), price: Paise::from_rupees(999), ..Default::default() }],
                ..Default::default()
            },
        )
        .unwrap();
    // Chosen out of order, kept in the order offered; Fit is left out as the shirt has none.
    s.save_tag_details(&owner, &["other:fit".into(), "other:fabric".into(), "section".into()]).unwrap();
    let keys = s.tag_details().unwrap();
    assert_eq!(keys, ["section", "other:fabric", "other:fit"]);
    assert_eq!(s.tag_detail_line(pid, &keys).unwrap(), "Menswear · Cotton");
    assert_eq!(s.tag_detail_sample(&keys).unwrap(), "Menswear · Cotton · Slim");
    assert!(s.tag_detail_line(pid, &[]).unwrap().is_empty());
    // A detail that is not the shop's is refused; a cashier cannot choose.
    assert!(matches!(s.save_tag_details(&owner, &["other:sleeve".into()]), Err(StoreError::Invalid(_))));
    s.add_cashier(&owner, "Ravi", "7391").unwrap();
    let cashier = s.sign_in_pin("7391").unwrap();
    assert!(matches!(s.save_tag_details(&cashier, &[]), Err(StoreError::NeedsApproval(_))));
}
