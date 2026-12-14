//! Expense receipts (PRD §15 "attachment where supported", §20.2): photos and PDFs of a
//! receipt kept with the expense in the shop database, saved in the same transaction as the
//! expense, added or removed later by the owner only, listed with each expense of a head, and
//! counted with the bill files every backup carries.

use retail_domain::Paise;
use retail_domain::accounting::{PaymentMode, acct};
use retail_store::Store;
use retail_store::bill_files::{FileKind, MAX_FILES, NewBillFile};
use retail_store::clock::today;
use retail_store::setup::{CompanySetup, User};

mod common;
use common::SignInByPin;
use common::Listed;

fn photo(n: u8) -> NewBillFile {
    let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0];
    bytes.extend((0..500).map(|i| (i as u8).wrapping_mul(13).wrapping_add(n)));
    NewBillFile { name: format!("receipt-{n}.jpg"), bytes }
}

fn shop() -> (Store, User, User) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = s.sign_in_pin("1357").unwrap();
    (s, owner, cashier)
}

#[test]
fn a_receipt_is_kept_with_its_expense_in_one_save() {
    let (mut s, owner, _) = shop();
    let pdf = NewBillFile { name: "C:\\Users\\Shop\\Downloads\\BESCOM Nov.PDF".into(), bytes: b"%PDF-1.4\n%%EOF\n".to_vec() };
    let id = s.record_expense_with_files(&owner, acct::ELECTRICITY, PaymentMode::Upi, Paise::from_rupees(2_340), "November", &[photo(1), pdf]).unwrap();
    let files = s.expense_files(id).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[1].name, "BESCOM Nov.pdf");
    assert_eq!(files[1].kind, FileKind::Pdf);
    let (f, bytes) = s.expense_file(files[0].id).unwrap();
    assert_eq!((f.bill_id, bytes.len()), (id, 504));
    // Listed with its expense, the head's words left off the note.
    let all = s.expenses(today(), today(), None).unwrap();
    assert_eq!((all[0].id, all[0].head.as_str(), all[0].note.as_str(), all[0].files), (id, "Electricity", "November", 2));
    assert!(s.expenses(today(), today(), Some("Rent")).unwrap().is_empty());
    assert_eq!(s.bill_files_total().unwrap().0, 2, "counted with the files backups carry");
    assert!(s.books_balance().unwrap());
}

#[test]
fn a_receipt_that_cannot_be_kept_saves_nothing() {
    let (mut s, owner, _) = shop();
    let text = NewBillFile { name: "notes.txt".into(), bytes: b"just words".to_vec() };
    let e = s.record_expense_with_files(&owner, acct::RENT, PaymentMode::Bank, Paise::from_rupees(15_000), "", &[photo(1), text]).unwrap_err().to_string();
    assert!(e.contains("photo") && e.contains("PDF"), "{e}");
    assert!(s.expenses(today(), today(), None).unwrap().is_empty(), "the expense was not saved either");
    let twice = s.record_expense_with_files(&owner, acct::RENT, PaymentMode::Bank, Paise::from_rupees(15_000), "", &[photo(1), photo(1)]).unwrap_err().to_string();
    assert!(twice.contains("already kept with this expense"), "{twice}");
}

#[test]
fn only_the_owner_adds_or_removes_a_receipt_later() {
    let (mut s, owner, cashier) = shop();
    let id = s.record_expense(&owner, acct::MISC_EXPENSE, PaymentMode::Cash, Paise::from_rupees(120), "Auto to the tailor").unwrap();
    assert!(s.attach_expense_file(&cashier, id, &photo(2)).is_err());
    let f = s.attach_expense_file(&owner, id, &photo(2)).unwrap();
    assert_eq!(s.expenses(today(), today(), None).unwrap()[0].files, 1);
    assert!(s.remove_expense_file(&cashier, f.id).is_err());
    s.remove_expense_file(&owner, f.id).unwrap();
    assert!(s.expense_files(id).unwrap().is_empty());
    // Only an expense takes a receipt, and only so many.
    assert!(s.attach_expense_file(&owner, 9_999, &photo(3)).is_err());
    for n in 0..MAX_FILES as u8 {
        s.attach_expense_file(&owner, id, &photo(10 + n)).unwrap();
    }
    let e = s.attach_expense_file(&owner, id, &photo(99)).unwrap_err().to_string();
    assert!(e.starts_with("An expense keeps up to"), "{e}");
}

#[test]
fn the_years_files_are_named_by_date_vendor_and_bill_number() {
    use retail_domain::Qty;
    use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
    use retail_store::parties::VendorInput;
    use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
    let (mut s, owner, _) = shop();
    let pid = s
        .create_product_listed(
            &owner,
            &ProductInput { sub_item: String::new(), item: "Kurti".into(), kind: ProductKind::Garment, hsn: "620444".into(), unit: "PCS".into(), variants: vec![VariantInput { size: "M".into(), price: Paise::from_rupees(949), ..Default::default() }], ..Default::default() },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "Metro: Apparel".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    let draft = |no: &str| PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: no.into(),
        bill_date: today(),
        received_date: today(),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(2), rate: Paise::from_rupees(500), gst_rate_bps: 500, ..Default::default() }],
    };
    let posted = s.save_purchase_draft_with_files(&owner, None, &draft("MA/7"), &[photo(1)], &[]).unwrap();
    s.post_purchase(&owner, posted, &[]).unwrap();
    // A draft is not the shop's record yet, so its file is left out.
    s.save_purchase_draft_with_files(&owner, None, &draft("MA/8"), &[photo(2)], &[]).unwrap();
    s.record_expense_with_files(&owner, acct::RENT, PaymentMode::Bank, Paise::from_rupees(15_000), "November", &[photo(3)]).unwrap();
    let files = s.files_between(today(), today()).unwrap();
    let names: Vec<String> = files.iter().map(|f| f.file_name()).collect();
    let day = retail_store::clock::fmt_date(today());
    assert_eq!(names, [format!("{day} METRO- APPAREL MA-7.jpg"), format!("{day} Rent November.jpg")]);
    assert!(!files[0].expense && files[1].expense);
    assert!(s.files_between(today() - time::Duration::days(400), today() - time::Duration::days(1)).unwrap().is_empty());
}
