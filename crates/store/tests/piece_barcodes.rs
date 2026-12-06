//! Brand barcodes on each piece (PRD §7.3a): a vendor bill line keeps one barcode slot per
//! piece with the draft; when the bill goes into stock each code is kept on the line's size,
//! in the same change; codes may repeat; a code on another item is refused; stock, books, and
//! tags stay as they are; a mistaken code comes off the size again.

use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::setup::{CompanySetup, User};

mod common;
use common::Listed;

fn healthy(s: &Store) {
    assert!(s.books_balance().unwrap());
    let (stock, inv) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv);
}

struct Shop {
    s: Store,
    owner: User,
    metro: i64,
    m: i64,
    l: i64,
}

fn shop() -> Shop {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(
            &owner,
            &ProductInput {
                item: "Vest".into(),
                model: "US 20".into(),
                brand: "Jockey".into(),
                kind: ProductKind::Garment,
                hsn: "610910".into(),
                unit: "PCS".into(),
                variants: vec![
                    VariantInput { size: "M".into(), price: Paise::from_rupees(350), mrp: Paise::from_rupees(399), ..Default::default() },
                    VariantInput { size: "L".into(), price: Paise::from_rupees(350), mrp: Paise::from_rupees(399), ..Default::default() },
                ],
                ..Default::default()
            },
        )
        .unwrap();
    let v = s.product_variants(pid).unwrap();
    let metro = s.save_vendor(&owner, None, &VendorInput { name: "Metro Apparel".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    Shop { s, owner, metro, m: v[0].variant_id, l: v[1].variant_id }
}

fn bill(vendor: i64, lines: Vec<PurchaseLineDraft>) -> PurchaseDraft {
    PurchaseDraft {
        vendor_id: vendor,
        supplier_bill_no: "J-1".into(),
        bill_date: retail_store::clock::today(),
        received_date: retail_store::clock::today(),
        bill_discount: Default::default(),
        round_off: Paise::ZERO,
        notes: String::new(),
        lines,
    }
}

fn line(vid: i64, qty: i64, codes: &[&str]) -> PurchaseLineDraft {
    PurchaseLineDraft {
        variant_id: vid,
        qty: Qty::units(qty),
        rate: Paise::from_rupees(200),
        gst_rate_bps: 500,
        no_tags: true,
        barcodes: codes.iter().map(|c| c.to_string()).collect(),
        ..Default::default()
    }
}

#[test]
fn each_pieces_barcode_is_kept_on_its_size() {
    let Shop { mut s, owner, metro, m, l } = shop();
    // Five M pieces in four colours (two navy share a code), one slot left empty; L has none.
    let codes = ["8901111000011", "8901111000028", "8901111000028", "", "8901111000042"];
    let id = s.save_purchase_draft(&owner, None, &bill(metro, vec![line(m, 5, &codes), line(l, 2, &[])])).unwrap();
    let d = s.purchase_draft(id).unwrap();
    assert_eq!(d.lines[0].barcodes, codes, "the slots come back as saved, the empty one too");
    assert!(d.lines[1].barcodes.is_empty());
    // A draft keeps nothing on the size yet.
    assert!(s.find_by_code("8901111000011").unwrap().is_none());
    s.post_purchase(&owner, id, &[]).unwrap();
    for c in ["8901111000011", "8901111000028", "8901111000042"] {
        assert_eq!(s.find_by_code(c).unwrap().map(|v| v.variant_id), Some(m), "{c} sells as US 20 M");
    }
    let kept = s.variant_barcodes(m).unwrap();
    assert_eq!(kept.len(), 4, "its own code and three brand codes, the repeat once: {kept:?}");
    assert_eq!(s.variant(m).unwrap().on_hand, Qty::units(5), "stock stays on the size");
    assert!(s.tags_to_print().unwrap().is_empty(), "pieces with the brand's barcode get no shop tag");
    healthy(&s);

    // The next bill: a code the size already has is fine.
    let id = s.save_purchase_draft(&owner, None, &bill(metro, vec![line(m, 1, &["8901111000028"])])).unwrap();
    s.post_purchase(&owner, id, &[]).unwrap();
    assert_eq!(s.variant_barcodes(m).unwrap().len(), 4);
    assert_eq!(s.variant(m).unwrap().on_hand, Qty::units(6));
    healthy(&s);
}

#[test]
fn a_barcode_on_another_item_is_refused() {
    let Shop { mut s, owner, metro, m, l } = shop();
    let id = s.save_purchase_draft(&owner, None, &bill(metro, vec![line(l, 1, &["8901111000099"])])).unwrap();
    s.post_purchase(&owner, id, &[]).unwrap();
    let e = s.save_purchase_draft(&owner, None, &bill(metro, vec![line(m, 2, &["8901111000099"])])).unwrap_err().to_string();
    assert!(e.contains("Line 1") && e.contains("8901111000099") && e.contains("L"), "{e}");
    // The same code on two items of one bill.
    let e = s.save_purchase_draft(&owner, None, &bill(metro, vec![line(m, 1, &["8901111000100"]), line(l, 1, &["8901111000100"])])).unwrap_err().to_string();
    assert!(e.contains("Line 2") && e.contains("another item of this bill"), "{e}");
    // More codes than pieces.
    let e = s.save_purchase_draft(&owner, None, &bill(metro, vec![line(m, 1, &["8901111000101", "8901111000102"])])).unwrap_err().to_string();
    assert!(e.contains("more barcodes than pieces"), "{e}");
    // Kept on another item after the draft was saved: adding to stock stops, nothing changes.
    let id = s.save_purchase_draft(&owner, None, &bill(metro, vec![line(m, 1, &["8901111000103"])])).unwrap();
    s.attach_barcode(&owner, l, "8901111000103").unwrap();
    let e = s.post_purchase(&owner, id, &[]).unwrap_err().to_string();
    assert!(e.contains("8901111000103"), "{e}");
    assert_eq!(s.variant(m).unwrap().on_hand, Qty::ZERO);
    healthy(&s);
}

#[test]
fn a_mistaken_barcode_comes_off_but_the_items_own_code_stays() {
    let Shop { mut s, owner, metro, m, .. } = shop();
    let id = s.save_purchase_draft(&owner, None, &bill(metro, vec![line(m, 1, &["8901111000200"])])).unwrap();
    s.post_purchase(&owner, id, &[]).unwrap();
    let own = s.variant_barcodes(m).unwrap()[0].clone();
    let e = s.remove_barcode(&owner, m, &own).unwrap_err().to_string();
    assert!(e.contains("own code"), "{e}");
    s.remove_barcode(&owner, m, "8901111000200").unwrap();
    assert!(s.find_by_code("8901111000200").unwrap().is_none());
    assert_eq!(s.variant_barcodes(m).unwrap(), vec![own]);
    assert_eq!(s.variant(m).unwrap().on_hand, Qty::ONE, "taking a code off changes no stock");
    healthy(&s);
}

#[test]
fn a_draft_with_tags_keeps_no_slots_from_lines_left_empty() {
    let Shop { mut s, owner, metro, m, .. } = shop();
    let mut with_tags = line(m, 3, &[]);
    with_tags.no_tags = false;
    let id = s.save_purchase_draft(&owner, None, &bill(metro, vec![with_tags])).unwrap();
    s.post_purchase(&owner, id, &[]).unwrap();
    let waiting: i64 = s.tags_to_print().unwrap().iter().map(|t| t.qty.0 / 1000).sum();
    assert_eq!(waiting, 3, "a line with Our tag still lines up a tag per piece");
}

/// Waiting tags can be cleared without printing (the user, 2026-11-26: the message on Add
/// stock had no way to go).
#[test]
fn waiting_tags_can_be_cleared_without_printing() {
    let Shop { mut s, owner, metro, m, l } = shop();
    let mut a = line(m, 4, &[]);
    a.no_tags = false;
    let mut b = line(l, 2, &[]);
    b.no_tags = false;
    let id = s.save_purchase_draft(&owner, None, &bill(metro, vec![a, b])).unwrap();
    s.post_purchase(&owner, id, &[]).unwrap();
    assert_eq!(s.tags_to_print().unwrap().len(), 2);
    assert_eq!(s.clear_waiting_tags(&owner).unwrap(), 6, "six pieces off the list");
    assert!(s.tags_to_print().unwrap().is_empty());
    assert_eq!(s.clear_waiting_tags(&owner).unwrap(), 0, "nothing left to clear");
    assert_eq!(s.variant(m).unwrap().on_hand, Qty::units(4), "stock is not touched");
    let logged: i64 = s.conn().query_row("SELECT COUNT(*) FROM audit_events WHERE action = 'tags.cleared'", [], |r| r.get(0)).unwrap();
    assert_eq!(logged, 1);
}

/// A vendor bill already in stock opens again to correct a mistake (the user, 2026-11-26): its
/// pieces come out, what is owed goes back, it is a draft with the same lines; corrected and
/// added again, stock and dues follow the corrected bill. Not when pieces were sold. A bill
/// with no vendor bill number is not added to stock.
#[test]
fn a_vendor_bill_in_stock_opens_again_to_correct() {
    let Shop { mut s, owner, metro, m, l } = shop();
    let mut d = bill(metro, vec![line(m, 5, &[]), line(l, 2, &[])]);
    d.supplier_bill_no = String::new();
    let id = s.save_purchase_draft(&owner, None, &d).unwrap();
    assert!(s.post_purchase(&owner, id, &[]).unwrap_err().to_string().contains("bill number"));
    d.supplier_bill_no = "J-1".into();
    s.save_purchase_draft(&owner, Some(id), &d).unwrap();
    s.post_purchase(&owner, id, &[]).unwrap();
    let owed = s.vendor(metro).unwrap().payable;
    assert!(owed.0 > 0);
    healthy(&s);

    // Opened again: back to a draft, out of stock, nothing owed.
    s.reopen_purchase(&owner, id).unwrap();
    assert_eq!(s.purchase_draft(id).unwrap().lines.len(), 2);
    assert_eq!((s.variant(m).unwrap().on_hand, s.variant(l).unwrap().on_hand), (Qty::ZERO, Qty::ZERO));
    assert_eq!(s.vendor(metro).unwrap().payable, Paise::ZERO);
    healthy(&s);

    // Corrected (4 M, not 5) and added again.
    let mut fixed = s.purchase_draft(id).unwrap();
    fixed.lines[0].qty = Qty::units(4);
    s.save_purchase_draft(&owner, Some(id), &fixed).unwrap();
    s.post_purchase(&owner, id, &[]).unwrap();
    assert_eq!(s.variant(m).unwrap().on_hand, Qty::units(4));
    assert!(s.vendor(metro).unwrap().payable < owed);
    healthy(&s);

    // Once a piece is sold, it cannot be taken back out: refused with the reason.
    s.conn().execute("UPDATE stock_balances SET qty = qty - 1000 WHERE variant_id = ?1", [l]).unwrap();
    let e = s.reopen_purchase(&owner, id).unwrap_err().to_string();
    assert!(e.contains("only 1 is in the shop"), "{e}");
}

#[test]
fn a_line_with_no_tag_choice_does_not_go_into_stock() {
    let Shop { mut s, owner, metro, m, .. } = shop();
    let unchosen = PurchaseLineDraft { variant_id: m, qty: Qty::units(2), rate: Paise::from_rupees(200), gst_rate_bps: 500, undecided: true, ..Default::default() };
    let id = s.save_purchase_draft(&owner, None, &bill(metro, vec![unchosen.clone()])).unwrap();
    assert!(s.purchase_draft(id).unwrap().lines[0].undecided, "the draft keeps that nothing was chosen");
    let e = s.post_purchase(&owner, id, &[]).unwrap_err().to_string();
    assert!(e.contains("choose how its pieces are tagged"), "{e}");
    let chosen = PurchaseLineDraft { undecided: false, ..unchosen };
    s.save_purchase_draft(&owner, Some(id), &bill(metro, vec![chosen])).unwrap();
    s.post_purchase(&owner, id, &[]).unwrap();
    assert_eq!(s.variant(m).unwrap().on_hand, Qty::units(2));
    healthy(&s);
}

#[test]
fn a_makers_qr_code_is_kept_whole_and_sells_its_size() {
    let Shop { mut s, owner, metro, m, .. } = shop();
    // A web address longer than a barcode, typed by a scanner with its Enter.
    let url = "https://qr.example.in/garment/8901000000606?size=M&colour=NAVY%20BLUE&batch=2026-11";
    let scanned = format!(" {url}\r\n");
    let id = s.save_purchase_draft(&owner, None, &bill(metro, vec![line(m, 2, &[&scanned, &scanned])])).unwrap();
    s.post_purchase(&owner, id, &[]).unwrap();
    assert_eq!(s.find_by_code(url).unwrap().map(|v| v.variant_id), Some(m));
    assert_eq!(s.find_by_code(&scanned).unwrap().map(|v| v.variant_id), Some(m));
    assert_eq!(s.variant_barcodes(m).unwrap().len(), 2, "its own code and the QR code once");

    // A size made with a QR code still gets the shop's own code first, for its tags.
    let other = "https://qr.example.in/garment/new?size=XL";
    let pid = s
        .create_product_listed(
            &owner,
            &ProductInput { item: "Brief".into(), brand: "Jockey".into(), kind: ProductKind::Garment, hsn: "610910".into(), unit: "PCS".into(), variants: vec![VariantInput { size: "XL".into(), price: Paise::from_rupees(299), barcode: other.into(), ..Default::default() }], ..Default::default() },
        )
        .unwrap();
    let xl = s.product_variants(pid).unwrap()[0].variant_id;
    let codes = s.variant_barcodes(xl).unwrap();
    assert!(codes.len() == 2 && codes[0].len() == 13 && codes[0].starts_with('2') && codes[1] == other, "{codes:?}");
    healthy(&s);
}
