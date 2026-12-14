//! Pieces already in the shop (switch-over module §2, §3): a product with its pieces on the
//! shelf as opening stock in one step, the old tags kept as extra barcodes (with the brand's
//! barcode inside them), and a duplicate old tag or a size without one put on the list of
//! tags to print. Owner only; a wrong line saves nothing.

mod common;
use common::SignInByPin;

use retail_domain::accounting::acct;
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::setup::{CompanySetup, User};
use retail_store::shelf::ShelfLine;
use retail_store::{Store, StoreError};

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn pcs(n: i64) -> Qty {
    Qty(n * 1000)
}

/// A Jockey vest of the model after "Vest " (none for "Vest").
fn vest(name: &str, sizes: &[&str]) -> ProductInput {
    ProductInput {
        sub_item: String::new(),
        item: "Vest".into(),
        model: name.strip_prefix("Vest").unwrap_or("").trim().into(),
        brand: "Jockey".into(),
        department: String::new(),
        category: String::new(),
        kind: ProductKind::Garment,
        hsn: "6109".into(),
        unit: "PCS".into(),
        reorder_level: 0,
        attributes: vec![],
        variants: sizes.iter().map(|s| VariantInput { size: (*s).into(), price: rs(599), mrp: rs(599), ..Default::default() }).collect(),
    }
}

fn line(n: i64, cost: i64, tag: &str) -> ShelfLine {
    ShelfLine { qty: pcs(n), unit_cost: rs(cost), old_tag: tag.into() }
}

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}

fn setup() -> (Store, User) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.add_detail_value(&owner, retail_store::details::Detail::Brand, "Jockey").unwrap();
    // A shop's lists start empty: the owner adds the shop's own values.
    s.add_detail_value(&owner, retail_store::details::Detail::Item, "Vest").unwrap();
    for size in ["S", "M", "L", "XL", "XXL", "80", "85", "90", "95", "100"] {
        s.add_detail_value(&owner, retail_store::details::Detail::Size, size).unwrap();
    }
    s.add_detail_value(&owner, retail_store::details::Detail::Colour, "White").unwrap();
    for model in ["8820", "8820 new"] {
        s.add_detail_value(&owner, retail_store::details::Detail::Model("Jockey".into()), model).unwrap();
    }
    (s, owner)
}

#[test]
fn shelf_pieces_come_in_as_opening_stock_and_keep_their_old_tags() {
    let (mut s, owner) = setup();
    let r = s.add_from_shelf(&owner, &vest("Vest 8820", &["L", "XL", "XXL"]), &[line(5, 250, "A8901326067277"), line(3, 260, ""), line(0, 260, "")]).unwrap();
    assert_eq!(r.pieces, pcs(8));
    assert_eq!(r.value, rs(5 * 250 + 3 * 260));
    assert_eq!(r.kept, 1);
    assert_eq!(r.retag.len(), 1, "XL has pieces but no old tag; XXL has none on the shelf");
    assert!(r.retag[0].name.contains("XL") && r.retag[0].reason == "No old tag was scanned");

    // The old tag, and the brand's barcode inside it, find the L; its own code comes first.
    let l = s.find_by_code("A8901326067277").unwrap().unwrap();
    assert_eq!(l.size, "L");
    assert_eq!(s.find_by_code("8901326067277").unwrap().unwrap().variant_id, l.variant_id);
    assert!(l.barcode.starts_with('2') && l.barcode != "A8901326067277", "new tags print the shop's own code ({})", l.barcode);
    assert_eq!(l.on_hand, pcs(5));
    assert_eq!(s.account_balance(acct::INVENTORY).unwrap(), rs(2030));
    healthy(&s);

    // The old program printed the same code on the next price's vests: a duplicate.
    let again = s.add_from_shelf(&owner, &vest("Vest 8820 new", &["L"]), &[line(2, 300, " A8901326067277 ")]).unwrap();
    assert_eq!(again.kept, 0);
    assert!(again.retag[0].reason.contains("already on") && again.retag[0].reason.contains("Vest 8820"), "{}", again.retag[0].reason);
    let first = s.find_by_code("A8901326067277").unwrap().unwrap();
    assert_eq!(first.variant_id, l.variant_id, "the code stays with the first item");
    healthy(&s);

    // Both wait on the list of tags to print, then leave it once printed.
    let waiting = s.tags_to_print().unwrap();
    assert_eq!(waiting.len(), 2);
    assert_eq!(waiting.iter().map(|t| t.qty).sum::<Qty>(), pcs(5));
    for t in &waiting {
        assert_eq!(t.name, s.variant(t.variant_id).unwrap().display_name(), "named as on the screens");
    }
    assert_eq!(s.tags_waiting_pieces().unwrap(), 5, "one tag a piece");
    s.mark_tags_printed(&owner, &waiting.iter().map(|t| t.id).collect::<Vec<_>>()).unwrap();
    assert!(s.tags_to_print().unwrap().is_empty());
    assert_eq!(s.tags_waiting_pieces().unwrap(), 0);

    // A length of fabric gets one tag for each metre begun, as Print tags counts them.
    s.add_detail_value(&owner, retail_store::details::Detail::Item, "Shirting").unwrap();
    let mut cloth = vest("Vest", &["M"]);
    cloth.item = "Shirting".into();
    cloth.kind = ProductKind::Fabric;
    cloth.unit = "MTR".into();
    s.add_from_shelf(&owner, &cloth, &[ShelfLine { qty: Qty(2_500), unit_cost: rs(90), old_tag: String::new() }]).unwrap();
    let waiting = s.tags_to_print().unwrap();
    assert_eq!(waiting.len(), 1);
    assert_eq!(s.tags_waiting_pieces().unwrap(), 3, "2.5 m takes three tags");
    healthy(&s);
}

#[test]
fn a_wrong_line_or_a_cashier_saves_nothing() {
    let (mut s, owner) = setup();
    let before = s.products("").unwrap().len();
    let no_cost = s.add_from_shelf(&owner, &vest("Vest", &["M", "L"]), &[line(2, 250, ""), line(1, 0, "")]);
    assert!(matches!(no_cost, Err(StoreError::Invalid(m)) if m.contains("Line 2") && m.contains("cost")));
    let nothing = s.add_from_shelf(&owner, &vest("Vest", &["M"]), &[line(0, 250, "")]);
    assert!(matches!(nothing, Err(StoreError::Invalid(_))));
    let mismatch = s.add_from_shelf(&owner, &vest("Vest", &["M", "L"]), &[line(2, 250, "")]);
    assert!(mismatch.is_err());
    let mut typed = vest("Vest", &["M"]);
    typed.variants[0].barcode = "A123".into();
    assert!(s.add_from_shelf(&owner, &typed, &[line(1, 250, "")]).is_err());
    s.add_cashier(&owner, "Ravi", "7391").unwrap();
    let cashier = s.sign_in_pin("7391").unwrap();
    assert!(matches!(s.add_from_shelf(&cashier, &vest("Vest", &["M"]), &[line(1, 250, "")]), Err(StoreError::NeedsApproval(_))));
    assert_eq!(s.products("").unwrap().len(), before);
    assert!(s.tags_to_print().unwrap().is_empty());
    healthy(&s);
}

#[test]
fn a_price_above_the_old_tags_gets_a_new_tag() {
    use retail_store::old_records::{OldBill, OldRecords, OldTag};
    let (mut s, owner) = setup();
    // The old records say which price each old tag was printed with (made-up tags).
    let tag = |code: &str, price: i64| OldTag { code: code.into(), item: "JOCKEY VEST".into(), size: "L".into(), price: rs(price), mrp: rs(price) };
    let rec = OldRecords {
        shop: "T".into(),
        bills: vec![OldBill { fy: "2025-26".into(), number: "000001".into(), date: "2025-04-01".into(), total: rs(599), ..Default::default() }],
        tags: vec![tag("A8901326067277", 549), tag("A8901326067278", 599)],
        ..Default::default()
    };
    s.import_old_records(&owner, &rec).unwrap();
    let r = s.add_from_shelf(&owner, &vest("Vest 8820", &["L", "XL", "XXL"]), &[line(2, 250, "A8901326067277"), line(1, 250, "A8901326067278"), line(1, 250, "A1234")]).unwrap();
    // Every old tag is kept, so it still scans; only the one printed at ₹549 is retagged.
    assert_eq!(r.kept, 3);
    assert_eq!(r.retag.len(), 1);
    assert!(r.retag[0].name.contains('L') && r.retag[0].reason.contains("₹549.00") && r.retag[0].reason.contains("₹599.00"), "{}", r.retag[0].reason);
    assert_eq!(s.find_by_code("A8901326067277").unwrap().unwrap().size, "L");
    assert_eq!(s.tags_to_print().unwrap().iter().map(|t| t.qty).sum::<Qty>(), pcs(2));
    healthy(&s);
}
