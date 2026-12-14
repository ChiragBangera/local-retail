//! Vendor bill photos and PDFs (PRD §9.1, §9.3): kept in the shop database with their bill,
//! saved with a draft in one transaction, the owner's to change once the bill is in stock,
//! read by the accountant, and carried by every backup (§20.2).

use std::path::PathBuf;

use retail_domain::{Paise, Qty};
use retail_store::bill_files::{FileKind, MAX_FILE_BYTES, MAX_FILES, NewBillFile, clean_name, is_heic, size_text};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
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

/// Made-up bytes that start the way each kind of file does.
fn photo(n: u8, len: usize) -> NewBillFile {
    let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0];
    bytes.extend((0..len).map(|i| (i as u8).wrapping_mul(31).wrapping_add(n)));
    NewBillFile { name: format!("IMG-2026112{n}-WA000{n}.jpg"), bytes }
}

fn pdf(text: &str) -> NewBillFile {
    NewBillFile { name: "C:\\Users\\Shop\\Downloads\\Metro bill.PDF".into(), bytes: format!("%PDF-1.4\n% {text}\n%%EOF\n").into_bytes() }
}

struct Shop {
    s: Store,
    owner: User,
    cashier: User,
    vendor: i64,
    draft: PurchaseDraft,
}

fn setup() -> Shop {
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
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "METRO APPAREL".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    s.add_cashier(&owner, "Ravi", "1357").unwrap();
    let cashier = s.sign_in_pin("1357").unwrap();
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: "MA-1".into(),
        bill_date: retail_store::clock::today(),
        received_date: retail_store::clock::today(),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::units(10), rate: rs(520), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
    };
    Shop { s, owner, cashier, vendor, draft }
}

#[test]
fn names_kinds_and_sizes() {
    assert_eq!(FileKind::sniff(&photo(1, 10).bytes), Some(FileKind::Jpeg));
    assert_eq!(FileKind::sniff(b"\x89PNG\r\n\x1a\n...."), Some(FileKind::Png));
    assert_eq!(FileKind::sniff(&pdf("x").bytes), Some(FileKind::Pdf));
    assert_eq!(FileKind::sniff(b"PK\x03\x04 a zip"), None);
    let heic = [&[0, 0, 0, 0x18][..], b"ftypheic", b"\0\0\0\0mif1heic"].concat();
    assert!(is_heic(&heic) && FileKind::sniff(&heic).is_none());
    assert!(!is_heic(&photo(1, 20).bytes));

    // The file's own name, with the ending its contents need.
    assert_eq!(clean_name("C:\\Users\\Shop\\Downloads\\Metro bill.PDF", FileKind::Pdf), "Metro bill.pdf");
    assert_eq!(clean_name("/Users/a/Desktop/scan.png", FileKind::Jpeg), "scan.jpg");
    assert_eq!(clean_name("photo.JPEG", FileKind::Jpeg), "photo.jpeg");
    assert_eq!(clean_name("  ", FileKind::Jpeg), "Bill photo.jpg");
    assert_eq!(clean_name("bill.v2", FileKind::Pdf), "bill.v2.pdf");
    assert_eq!(clean_name("IMG_0042.HEIC", FileKind::Jpeg), "IMG_0042.jpg");
    assert!(clean_name(&"x".repeat(300), FileKind::Pdf).len() <= 120);

    assert_eq!(size_text(1), "1 KB");
    assert_eq!(size_text(421_000), "412 KB");
    assert_eq!(size_text(3_565_158), "3.4 MB");
}

#[test]
fn a_draft_keeps_its_files_and_saves_them_with_it() {
    let Shop { mut s, owner, cashier, vendor, draft } = setup();
    // Whoever enters the bill attaches the photo while the bill is a draft.
    let bill = s.save_purchase_draft_with_files(&cashier, None, &draft, &[photo(1, 400), pdf("page two")], &[]).unwrap();
    let files = s.bill_files(bill).unwrap();
    assert_eq!(files.iter().map(|f| (f.name.as_str(), f.kind)).collect::<Vec<_>>(), [("IMG-20261121-WA0001.jpg", FileKind::Jpeg), ("Metro bill.pdf", FileKind::Pdf)]);
    assert!(files.iter().all(|f| f.added_by == "Ravi" && f.bill_id == bill));
    let (meta, bytes) = s.bill_file(files[1].id).unwrap();
    assert_eq!(meta, files[1]);
    assert_eq!(bytes, pdf("page two").bytes);
    assert_eq!(s.purchase_bills(None).unwrap()[0].files, 2);
    assert_eq!(s.bill_files_total().unwrap(), (2, files.iter().map(|f| f.size_bytes).sum()));

    // Saving again removes one and adds one, in the same save.
    s.save_purchase_draft_with_files(&cashier, Some(bill), &draft, &[photo(2, 300)], &[files[0].id]).unwrap();
    let names: Vec<String> = s.bill_files(bill).unwrap().into_iter().map(|f| f.name).collect();
    assert_eq!(names, ["Metro bill.pdf", "IMG-20261122-WA0002.jpg"]);

    // A file that cannot be kept stops the whole save: the draft's other changes are not kept.
    let mut changed = draft.clone();
    changed.supplier_bill_no = "MA-1 changed".into();
    let junk = NewBillFile { name: "notes.docx".into(), bytes: b"PK\x03\x04 word".to_vec() };
    let err = s.save_purchase_draft_with_files(&cashier, Some(bill), &changed, &[junk], &[]).unwrap_err();
    assert!(err.to_string().contains("photo (JPG or PNG) or a PDF"), "{err}");
    assert_eq!(s.purchase_draft(bill).unwrap().supplier_bill_no, "MA-1");
    let err = s.save_purchase_draft_with_files(&cashier, None, &changed, &[junk_heic()], &[]).unwrap_err();
    assert!(err.to_string().contains("HEIC"), "{err}");
    assert_eq!(s.purchase_bills(None).unwrap().len(), 1, "no second draft was made");

    // Too big, too many, or the same file twice.
    let big = NewBillFile { name: "scan.pdf".into(), bytes: [b"%PDF-1.4\n".to_vec(), vec![b' '; MAX_FILE_BYTES]].concat() };
    let err = s.attach_bill_file(&cashier, bill, &big).unwrap_err();
    assert!(err.to_string().contains("up to 10.0 MB"), "{err}");
    let err = s.attach_bill_file(&cashier, bill, &photo(2, 300)).unwrap_err();
    assert!(err.to_string().contains("already kept with this bill"), "{err}");
    for n in 3..=6 {
        s.attach_bill_file(&cashier, bill, &photo(n, 200)).unwrap();
    }
    assert_eq!(s.bill_files(bill).unwrap().len(), MAX_FILES);
    let err = s.attach_bill_file(&cashier, bill, &photo(7, 200)).unwrap_err();
    assert!(err.to_string().contains("up to 6 photos or PDFs"), "{err}");

    // A file of one bill cannot be removed through another.
    let other = s.save_purchase_draft(&owner, None, &PurchaseDraft { supplier_bill_no: "MA-2".into(), ..draft.clone() }).unwrap();
    let first = s.bill_files(bill).unwrap()[0].id;
    assert!(matches!(s.save_purchase_draft_with_files(&owner, Some(other), &draft, &[], &[first]), Err(StoreError::NotFound(_))));
    assert_eq!(s.bill_files(bill).unwrap().len(), MAX_FILES);

    // Deleting the draft deletes its files.
    s.delete_purchase_draft(&cashier, bill).unwrap();
    assert!(s.bill_files(bill).unwrap().is_empty());
    assert_eq!(s.bill_files_total().unwrap().0, 0);
    let _ = vendor;
    healthy(&s);
}

fn junk_heic() -> NewBillFile {
    NewBillFile { name: "IMG_0042.HEIC".into(), bytes: [&[0, 0, 0, 0x18][..], b"ftypheic", &[0; 40]].concat() }
}

#[test]
fn a_bill_in_stock_is_the_owners_and_the_accountant_only_looks() {
    let Shop { mut s, owner, cashier, vendor, draft } = setup();
    let bill = s.save_purchase_draft_with_files(&cashier, None, &draft, &[photo(1, 400)], &[]).unwrap();
    s.post_purchase(&owner, bill, &[]).unwrap();
    healthy(&s);
    let books = s.books_balance().unwrap();

    // Adding the photo later, or removing it, is the owner's; a cashier is refused.
    assert!(matches!(s.attach_bill_file(&cashier, bill, &pdf("later")), Err(StoreError::NeedsApproval(_))));
    let kept = s.bill_files(bill).unwrap()[0].id;
    assert!(matches!(s.remove_bill_file(&cashier, kept), Err(StoreError::NeedsApproval(_))));
    let added = s.attach_bill_file(&owner, bill, &pdf("later")).unwrap();
    assert_eq!((added.name.as_str(), added.added_by.as_str()), ("Metro bill.pdf", "O"));
    s.remove_bill_file(&owner, kept).unwrap();
    assert_eq!(s.bill_files(bill).unwrap(), [added.clone()]);
    assert_eq!(s.books_balance().unwrap(), books, "files never touch the books");
    healthy(&s);

    // The view shows the bill as entered.
    let view = s.purchase_bill_view(bill).unwrap();
    assert_eq!((view.vendor_name.as_str(), view.supplier_bill_no.as_str(), view.status.as_str(), view.posted_by.as_str()), ("METRO APPAREL", "MA-1", "posted", "O"));
    assert_eq!(view.total, view.taxable + view.gst + view.round_off);
    assert_eq!(view.lines.len(), 1);
    assert_eq!((view.lines[0].product_name.as_str(), view.lines[0].size.as_str(), view.lines[0].qty), ("Kurti", "M", Qty::units(10)));
    assert!(!view.posted_at.is_empty());

    // The vendor's statement points its bill line at the bill.
    let st = s.party_statement(true, vendor, retail_store::clock::today(), retail_store::clock::today()).unwrap();
    assert_eq!(st.entries.iter().filter(|e| e.kind == "bill").map(|e| e.doc_id).collect::<Vec<_>>(), [bill]);

    // The same file on another bill is found, to mention a likely mix-up.
    let other = s.save_purchase_draft_with_files(&cashier, None, &PurchaseDraft { supplier_bill_no: "MA-2".into(), ..draft.clone() }, &[pdf("later")], &[]).unwrap();
    let copy = s.bill_files(other).unwrap()[0].id;
    let same = s.same_file_elsewhere(copy).unwrap();
    assert_eq!(same.iter().map(|x| (x.bill_id, x.supplier_bill_no.as_str())).collect::<Vec<_>>(), [(bill, "MA-1")]);
    assert!(s.same_file_elsewhere(s.bill_files(other).unwrap()[0].id).unwrap().iter().all(|x| x.vendor == "METRO APPAREL"));

    // The accountant reads the files and changes nothing.
    s.set_read_only(true);
    assert_eq!(s.bill_file(added.id).unwrap().1, pdf("later").bytes);
    assert!(s.attach_bill_file(&owner, bill, &photo(9, 50)).is_err());
    assert!(s.remove_bill_file(&owner, added.id).is_err());
    s.set_read_only(false);
    assert_eq!(s.bill_files(bill).unwrap().len(), 1);

    // Every change is in the activity log.
    let log: Vec<String> = s.conn().prepare("SELECT action FROM audit_events WHERE action LIKE 'purchase.file%' ORDER BY id").unwrap().query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect();
    assert_eq!(log, ["purchase.file_add", "purchase.file_add", "purchase.file_remove", "purchase.file_add"]);
}

#[test]
fn backups_carry_the_files_and_a_restore_brings_them_back() {
    let dir = std::env::temp_dir().join(format!("lr-bill-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let db = dir.join("shop.sqlite3");
    let mut s = Store::open(&db).unwrap();
    let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    let pid = s
        .create_product_listed(
            &owner,
            &ProductInput {
                sub_item: String::new(),
                item: "Saree".into(), model: String::new(),
                brand: String::new(),
                department: String::new(),
                category: String::new(),
                kind: ProductKind::Saree,
                hsn: "5007".into(),
                unit: "PCS".into(),
                reorder_level: 0,
                attributes: vec![],
                variants: vec![VariantInput { color: "Maroon".into(), price: rs(7_900), mrp: rs(8_500), ..Default::default() }],
            },
        )
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "Kanchi Silks".into(), state_code: "33".into(), ..Default::default() }).unwrap();
    let draft = PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: "KS-9".into(),
        bill_date: retail_store::clock::today(),
        received_date: retail_store::clock::today(),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines: vec![PurchaseLineDraft { variant_id: vid, qty: Qty::ONE, rate: rs(5_600), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }],
    };
    let big = photo(4, 900_000);
    let bill = s.save_purchase_draft_with_files(&owner, None, &draft, &[big.clone(), pdf("terms")], &[]).unwrap();
    s.post_purchase(&owner, bill, &[]).unwrap();

    // The backup is still one checked file, and it is bigger by the files it carries.
    let rec = s.backup_now(&dir.join("backups"), "manual").unwrap();
    assert!(rec.verified, "{}", rec.error);
    assert!(rec.size_bytes > big.bytes.len() as i64);
    let in_folder: Vec<PathBuf> = std::fs::read_dir(dir.join("backups")).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(in_folder, [PathBuf::from(&rec.path)], "no -wal or -shm files beside it");

    // Restoring is opening that file in the shop's place: the files come back with the bill.
    let restored = Store::open(&PathBuf::from(&rec.path)).unwrap();
    let files = restored.bill_files(bill).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(restored.bill_file(files[0].id).unwrap().1, big.bytes);
    assert!(restored.books_balance().unwrap());
    drop(restored);
    let _ = std::fs::remove_dir_all(&dir);
}
