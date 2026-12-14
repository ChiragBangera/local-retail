//! Barcode generator (PRD §7.3b): labels for anything outside the shop's stock. A made code is
//! never the shop's own or one printed before; printing keeps the label to print again and
//! touches no stock, bill, or book; only people allowed to print tags print labels.

use retail_domain::Paise;
use retail_domain::labels::{Label, made_code};
use retail_store::Store;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::people::{Allowances, Allow};
use retail_store::setup::{CompanySetup, User};

mod common;
use common::SignInByPin;
use common::Listed;

fn shop() -> (Store, User, i64) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    let pid = s
        .create_product_listed(
            &owner,
            &ProductInput {
                item: "Vest".into(),
                brand: "Jockey".into(),
                kind: ProductKind::Garment,
                hsn: "610910".into(),
                unit: "PCS".into(),
                variants: vec![VariantInput { size: "M".into(), price: Paise::from_rupees(350), mrp: Paise::from_rupees(399), ..Default::default() }],
                ..Default::default()
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    (s, owner, vid)
}

fn label(code: &str) -> Label {
    Label { code: code.into(), show_code: true, brand: "Meera".into(), item: "Blouse".into(), size: "38".into(), price: "450".into(), ..Default::default() }
}

fn counts(s: &Store) -> (i64, i64, i64) {
    let n = |t: &str| s.conn().query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get::<_, i64>(0)).unwrap();
    (n("journal_lines"), n("stock_movements"), n("barcodes"))
}

#[test]
fn made_codes_are_new_and_printing_touches_nothing_else() {
    let (mut s, owner, vid) = shop();
    let before = counts(&s);
    let first = s.next_label_code("").unwrap();
    assert_eq!(first, made_code(1));
    // New code always changes the code on the screen.
    assert_eq!(s.next_label_code(&first).unwrap(), made_code(2));
    // Not printed yet: the same code is offered again.
    assert_eq!(s.next_label_code("").unwrap(), first);

    let id = s.label_printed(&owner, &label(&first), 3).unwrap();
    assert_eq!(s.next_label_code("").unwrap(), made_code(2), "a printed code is never made again");
    let list = s.printed_labels().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!((list[0].id, list[0].copies, list[0].label.code.as_str(), list[0].label.price.as_str()), (id, 3, first.as_str(), "450"));

    // The same label again moves up, counting every label printed.
    let other = s.label_printed(&owner, &label("9900000002"), 1).unwrap();
    assert_eq!(s.printed_labels().unwrap()[0].id, other);
    assert_eq!(s.label_printed(&owner, &Label { brand: " Meera ".into(), ..label(&first) }, 2).unwrap(), id, "the words are kept trimmed");
    let list = s.printed_labels().unwrap();
    assert_eq!((list.len(), list[0].id, list[0].copies), (2, id, 5));

    // A made code the shop's items or a printed label use is skipped.
    s.attach_barcode(&owner, vid, &made_code(3)).unwrap();
    assert_eq!(s.next_label_code("").unwrap(), made_code(4));
    let before_codes = counts(&s).2;

    // Taking a label off the list does not free its code.
    s.forget_label(&owner, other).unwrap();
    assert_eq!(s.printed_labels().unwrap().len(), 1);
    assert_eq!(s.next_label_code("").unwrap(), made_code(4));

    // Nothing in the books, stock, or the items' codes changed.
    assert_eq!(counts(&s).0, before.0);
    assert_eq!(counts(&s).1, before.1);
    assert_eq!(before_codes, before.2 + 1, "only the code attached by hand above");
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}

#[test]
fn one_code_on_two_labels_is_found() {
    let (mut s, owner, _) = shop();
    s.label_printed(&owner, &label("9900000001"), 1).unwrap();
    assert!(s.label_with_code(&label("9900000001")).unwrap().is_none(), "the same label");
    assert!(s.label_with_code(&Label { show_code: false, ..label("9900000001") }).unwrap().is_none(), "only the code text differs");
    let found = s.label_with_code(&Label { size: "40".into(), ..label("9900000001") }).unwrap().unwrap();
    assert_eq!(found.label.size, "38");
    assert!(s.label_with_code(&label("ABC-1")).unwrap().is_none());
}

#[test]
fn bad_labels_and_counts_are_refused() {
    let (mut s, owner, _) = shop();
    assert!(s.label_printed(&owner, &label(" "), 1).is_err());
    assert!(s.label_printed(&owner, &Label { barcode: true, ..label("कोड") }, 1).is_err());
    assert!(s.label_printed(&owner, &label("A1"), 0).is_err());
    assert!(s.label_printed(&owner, &label("A1"), 501).is_err());
    assert!(s.label_printed(&owner, &label("A1"), 500).is_ok());
    assert!(s.printed_labels().unwrap().len() == 1);
}

#[test]
fn only_the_last_labels_are_kept() {
    let (mut s, owner, _) = shop();
    for i in 0..(retail_store::labels::KEEP + 5) {
        s.label_printed(&owner, &label(&format!("L{i}")), 1).unwrap();
    }
    let list = s.printed_labels().unwrap();
    assert_eq!(list.len() as i64, retail_store::labels::KEEP);
    assert_eq!(list[0].label.code, format!("L{}", retail_store::labels::KEEP + 4));
}

#[test]
fn staff_print_labels_only_when_they_may_print_tags() {
    let (mut s, owner, _) = shop();
    let ravi_id = s.add_cashier(&owner, "Ravi", "5173").unwrap();
    let ravi = s.sign_in_pin("5173").unwrap();
    let senior = Allowances::SENIOR_STAFF;
    let counter = Allowances { print_tags: false, ..senior };
    s.set_allowances(&owner, ravi_id, counter).unwrap();
    assert!(!s.allowed(&ravi, Allow::PrintTags));
    assert!(matches!(s.label_printed(&ravi, &label("A1"), 1), Err(retail_store::StoreError::NeedsApproval(_))));
    s.set_allowances(&owner, ravi_id, senior).unwrap();
    let id = s.label_printed(&ravi, &label("A1"), 1).unwrap();
    s.forget_label(&ravi, id).unwrap();
    assert!(s.printed_labels().unwrap().is_empty());
}
