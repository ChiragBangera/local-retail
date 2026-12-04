//! The accountant role (PRD §3.3): their own PIN, and a session in which nothing changes.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, OwnerOverride, new_client_key};
use retail_store::setup::{CompanySetup, User};
use retail_store::{Store, StoreError};

mod common;
use common::Listed;

fn sale(s: &mut Store, user: &User, owner: &User, vid: i64) -> Result<(), StoreError> {
    let v = s.variant(vid)?;
    let cart = Cart {
        lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }],
        ..Default::default()
    };
    let total = s.preview_sale(&cart)?.totals.grand_total;
    let co = Checkout {
        payments: vec![(PaymentMode::Cash, total)],
        client_key: new_client_key(),
        stock_override: Some(OwnerOverride { owner: owner.clone(), reason: "test".into() }),
        tailoring_order_id: None,
        advance_applied: Paise::ZERO,
        upi_id: None,
        upi_waiting: Paise::ZERO,
    };
    s.finalize_sale(user, &cart, &co).map(|_| ())
}

#[test]
fn accountant_reads_and_changes_nothing() {
    let dir = std::env::temp_dir().join(format!("lr-accountant-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("shop.sqlite3");
    let (owner, vid) = {
        let mut s = Store::open(&path).unwrap();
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
                    variants: vec![VariantInput { size: "M".into(), color: "Teal".into(), price: Paise::from_rupees(949), mrp: Paise::from_rupees(949), ..Default::default() }],
                },
            )
            .unwrap();
        let vid = s.product_variants(pid).unwrap()[0].variant_id;
        let cid = s.add_cashier(&owner, "Ravi", "1357").unwrap();
        let cashier = User { id: cid, name: "Ravi".into(), role: "cashier".into() };
        sale(&mut s, &cashier, &owner, vid).unwrap();
        // Run the users table rebuild again on a shop with people, bills, and an audit trail.
        // Later migrations that add to the users table run again after it, as on an upgrade.
        s.conn().execute("DELETE FROM schema_migrations WHERE name IN ('011_accountant_role', '043_people_and_pins')", []).unwrap();
        (owner, vid)
    };
    let mut s = Store::open(&path).unwrap();
    let broken: i64 = s.conn().query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0)).unwrap();
    assert_eq!(broken, 0, "every bill still points at its cashier");
    let fk_on: bool = s.conn().query_row("PRAGMA foreign_keys", [], |r| r.get(0)).unwrap();
    assert!(fk_on, "foreign keys are back on after the rebuild");
    assert_eq!(s.users().unwrap().len(), 2);
    assert_eq!(s.sign_in("1357").unwrap().name, "Ravi");

    // The owner adds the accountant; they sign in with their own PIN.
    let cashier = s.sign_in("1357").unwrap();
    assert!(matches!(s.add_accountant(&cashier, "CA Mehta", "2468"), Err(StoreError::NeedsApproval(_))));
    assert!(s.add_accountant(&owner, "CA Mehta", "1357").is_err(), "PINs are not shared");
    s.add_accountant(&owner, "CA Mehta", "2468").unwrap();
    let ca = s.sign_in("2468").unwrap();
    assert!(ca.is_accountant() && !ca.is_owner());
    assert!(s.verify_owner_pin("2468").is_err(), "the accountant cannot approve as the owner");

    // In the accountant's session, reading works and every change is refused.
    s.set_read_only(true);
    let before = s.today_summary().unwrap();
    assert_eq!(before.bills, 1);
    assert!(s.trial_balance(retail_store::clock::today()).is_ok());
    assert!(matches!(sale(&mut s, &ca, &owner, vid), Err(StoreError::NeedsApproval(m)) if m.contains("change nothing")));
    assert!(matches!(s.set_setting("printer.a4", "x"), Err(StoreError::NeedsApproval(_))));
    assert!(s.add_cashier(&owner, "Someone", "9917").is_err());
    assert_eq!(s.today_summary().unwrap(), before, "nothing changed");
    // Backups still work: they copy the shop, they do not change it.
    let backups = dir.join("backups");
    assert!(s.backup_now(&backups, "manual").is_ok_and(|b| b.verified));
    s.set_read_only(false);
    sale(&mut s, &cashier, &owner, vid).unwrap();
    assert!(s.books_balance().unwrap());
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}
