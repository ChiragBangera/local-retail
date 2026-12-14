//! Vendor-funded sales (Promotion PRD §6, §9): the vendor's share of what a sale takes off,
//! less returns and up to a limit, is claimed by the owner and taken off what the shop owes
//! the vendor, with the books balanced and the vendor's statement showing it.

use retail_domain::accounting::{PaymentMode, acct};
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::campaigns::{SaleOff, SalePlan, SaleScope, SaleTerms, VendorShare};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::clock::today;
use retail_store::parties::VendorInput;
use retail_store::returns::{Destination, ReturnRequest, Settlement};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use time::Duration;

mod common;
use common::SignInByPin;
use common::Listed;

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

fn shop() -> (Store, User, i64, i64) {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s
        .create_company(&CompanySetup { name: "T".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() })
        .unwrap();
    let pid = s
        .create_product_listed(&owner, &ProductInput { sub_item: String::new(), item: "Shirt".into(), kind: ProductKind::Garment, hsn: "620520".into(), unit: "PCS".into(), variants: vec![VariantInput { size: "M".into(), price: rs(1_000), mrp: rs(1_000), ..Default::default() }], ..Default::default() })
        .unwrap();
    let vid = s.product_variants(pid).unwrap()[0].variant_id;
    s.post_opening_stock(&owner, vid, Qty::units(10), rs(500)).unwrap();
    let vendor = s.save_vendor(&owner, None, &VendorInput { name: "METRO APPAREL".into(), state_code: "29".into(), ..Default::default() }).unwrap();
    (s, owner, vid, vendor)
}

fn sale(vendor: i64, share_bps: i64, cap: i64) -> SaleTerms {
    SaleTerms {
        name: "Shirt week".into(),
        starts: today(),
        ends: today() + Duration::days(6),
        off: SaleOff::Percent(2_000),
        scope: SaleScope::Item("Shirt".into()),
        stack: false,
        review: None,
        min_pieces: 1,
        min_spend: Paise::ZERO,
        plan: SalePlan { vendor: Some(VendorShare { vendor_id: vendor, share_bps, cap: rs(cap) }), ..Default::default() },
    }
}

fn sell(s: &mut Store, owner: &User, vid: i64, n: i64) -> (i64, i64) {
    let v = s.variant(vid).unwrap();
    let c = Cart { lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::units(n).0, discount: CartDiscount::None, rate_override_bps: None }], ..Default::default() };
    let total = s.preview_sale(&c).unwrap().totals.grand_total;
    let inv = s
        .finalize_sale(owner, &c, &Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: Some(OwnerOverride { owner: owner.clone(), reason: "Test".into() }), tailoring_order_id: None, advance_applied: Paise::ZERO })
        .unwrap()
        .invoice_id;
    let line: i64 = s.conn().query_row("SELECT id FROM sales_lines WHERE invoice_id = ?1", [inv], |r| r.get(0)).unwrap();
    (inv, line)
}

#[test]
fn the_vendors_part_is_claimed_and_taken_off_what_the_shop_owes() {
    let (mut s, owner, vid, vendor) = shop();
    assert!(s.approve_sale(&owner, &sale(vendor, 0, 0)).is_err(), "a share between 1% and 100%");
    assert!(s.approve_sale(&owner, &sale(vendor + 9, 5_000, 0)).is_err(), "one of the shop's vendors");
    let id = s.approve_sale(&owner, &sale(vendor, 5_000, 0)).unwrap();
    assert_eq!(s.sale_campaign(id).unwrap().terms.plan.vendor.unwrap().share_bps, 5_000);
    // The words customers see do not name the vendor.
    assert!(!s.sale_campaign(id).unwrap().words.contains("Metro"));
    let f = s.sale_funding(id).unwrap().unwrap();
    assert_eq!((f.vendor.as_str(), f.owed, f.to_claim()), ("METRO APPAREL", Paise::ZERO, Paise::ZERO));
    assert!(s.claim_sale_funding(&owner, id, "").is_err(), "nothing to claim yet");

    // Two shirts at 20% off: ₹400 off, half from the vendor. One comes back: ₹100 is owed.
    let (inv, line) = sell(&mut s, &owner, vid, 2);
    assert_eq!(s.sale_funding(id).unwrap().unwrap().owed, rs(200));
    s.post_return(&owner, &ReturnRequest { invoice_id: inv, lines: vec![(line, Qty::ONE)], reason: "Size".into(), destination: Destination::Available, settlement: Settlement::Refund(PaymentMode::Cash), client_key: new_client_key(), late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new() }).unwrap();
    assert_eq!(s.sale_funding(id).unwrap().unwrap().owed, rs(100));

    s.add_cashier(&owner, "Ravi", "5813").unwrap();
    let cashier = s.sign_in_pin("5813").unwrap();
    assert!(s.claim_sale_funding(&cashier, id, "").is_err());
    let number = s.claim_sale_funding(&owner, id, "Asked on the phone").unwrap();
    assert!(number.starts_with("VS/"), "{number}");
    let f = s.sale_funding(id).unwrap().unwrap();
    assert_eq!((f.claimed, f.to_claim()), (rs(100), Paise::ZERO));
    // The shop owed the vendor nothing: now the vendor owes the shop ₹100.
    assert_eq!(s.vendor(vendor).unwrap().payable, rs(-100));
    // Debit less credit: the dues account has ₹100 on its debit side, the income ₹100 on its credit side.
    assert_eq!(s.account_balance(acct::PAYABLES).unwrap(), rs(100));
    assert_eq!(s.account_balance(acct::VENDOR_SUPPORT).unwrap(), rs(-100));
    let st = s.party_statement(true, vendor, today() - Duration::days(1), today()).unwrap();
    assert!(st.entries.iter().any(|e| e.kind == "sale_support" && e.number == number && e.detail == "Shirt week" && e.paid == rs(100)), "{:?}", st.entries);
    assert_eq!(st.closing, rs(-100));
    assert!(s.books_balance().unwrap());

    // A limit in a later version caps what is owed; nothing more to claim.
    s.change_sale(&owner, id, &sale(vendor, 5_000, 50)).unwrap();
    sell(&mut s, &owner, vid, 1);
    let f = s.sale_funding(id).unwrap().unwrap();
    assert_eq!((f.owed, f.to_claim()), (rs(50), Paise::ZERO));
    let (stock, inv_acct) = s.stock_reconciles().unwrap();
    assert_eq!(stock, inv_acct);
}
