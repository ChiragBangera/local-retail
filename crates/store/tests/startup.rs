//! Opening the shop's data safely (PRD §24 Release hardening): the database is looked at before
//! it is opened, a newer one is refused, a copy is kept before an update, and a backup can be
//! put in place of damaged data.

use retail_store::Store;
use retail_store::setup::CompanySetup;
use retail_store::startup::{DataState, KEEP_BEFORE_UPDATE, copy_before_update, health, inspect, quick_check, restore_in_place};

mod common;
use common::Listed;

fn dir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("lr-startup-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn the_database_is_looked_at_before_it_is_opened() {
    let d = dir("inspect");
    let db = d.join("shop.sqlite3");
    assert_eq!(inspect(&db).unwrap(), DataState::New);
    {
        let mut s = Store::open(&db).unwrap();
        s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    }
    assert_eq!(inspect(&db).unwrap(), DataState::Ready);
    quick_check(&db).unwrap();

    // An update this version has not made yet.
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute("DELETE FROM schema_migrations WHERE name = '049_owners'", []).unwrap();
    drop(conn);
    assert_eq!(inspect(&db).unwrap(), DataState::NeedsUpdate { pending: 1 });

    // A copy before the update: checked, and only the newest few kept.
    let copies = d.join("Before updates");
    for _ in 0..KEEP_BEFORE_UPDATE + 2 {
        let c = copy_before_update(&db, &copies).unwrap();
        quick_check(&c).unwrap();
    }
    assert_eq!(std::fs::read_dir(&copies).unwrap().count(), KEEP_BEFORE_UPDATE);

    // A newer version's change: refused, by name.
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute("INSERT INTO schema_migrations(name, applied_at) VALUES ('999_from_the_future', '2027-01-01 10:00:00')", []).unwrap();
    drop(conn);
    assert_eq!(inspect(&db).unwrap(), DataState::Newer { unknown: vec!["999_from_the_future".into()] });

    // Not a database at all.
    let junk = d.join("junk.sqlite3");
    std::fs::write(&junk, b"this is not a database file, just some text that is long enough").unwrap();
    assert!(inspect(&junk).is_err());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_backup_goes_in_place_of_damaged_data() {
    let d = dir("restore");
    let db = d.join("shop.sqlite3");
    let backups = d.join("backups");
    let rec = {
        let mut s = Store::open(&db).unwrap();
        s.create_company(&CompanySetup { name: "Kept shop".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
        s.backup_now(&backups, "manual").unwrap()
    };
    assert!(rec.verified);
    std::fs::write(&db, b"damaged beyond use, not a database any more").unwrap();
    assert!(quick_check(&db).is_err());

    // Something that is not a backup changes nothing.
    let junk = d.join("junk.sqlite3");
    std::fs::write(&junk, b"no").unwrap();
    assert!(restore_in_place(&junk, &db, &d.join("Set aside")).is_err());
    assert_eq!(std::fs::read(&db).unwrap(), b"damaged beyond use, not a database any more");

    let kept = restore_in_place(std::path::Path::new(&rec.path), &db, &d.join("Set aside")).unwrap();
    assert!(kept.exists(), "the damaged file is kept aside, not deleted");
    let s = Store::open(&db).unwrap();
    assert_eq!(s.company().unwrap().name, "Kept shop");
    let _ = std::fs::remove_dir_all(&d);
}

/// PRD §24 Release hardening R4: while the computer's date is earlier than the last bill, a
/// new bill is refused with what to do, so numbers and GST months never go out of order.
#[test]
fn bills_wait_for_a_correct_date() {
    use retail_domain::Paise;
    use retail_domain::accounting::PaymentMode;
    use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, SERVICE_HSN, new_client_key};
    let mut s = Store::open_in_memory().unwrap();
    let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    let cart = Cart { lines: vec![CartLine { variant_id: None, description: "Blouse stitching".into(), hsn: SERVICE_HSN.into(), is_service: true, unit_price: 50_000, qty: 1_000, discount: CartDiscount::None, rate_override_bps: None }], ..Default::default() };
    let sell = |s: &mut Store| {
        let total = s.preview_sale(&cart).unwrap().totals.grand_total;
        let co = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
        s.finalize_sale(&owner, &cart, &co)
    };
    sell(&mut s).unwrap();
    assert_eq!(s.clock_behind().unwrap(), None);
    // As if the computer's clock went back two days after that bill.
    let ahead = retail_store::clock::fmt_date(retail_store::clock::today() + time::Duration::days(2));
    s.conn().execute("UPDATE sales_invoices SET date = ?1", [&ahead]).unwrap();
    assert!(s.clock_behind().unwrap().is_some_and(|(_, last)| last == ahead));
    let err = sell(&mut s).unwrap_err().to_string();
    assert!(err.contains("Correct the computer's date"), "{err}");
    // Put right, bills are made again.
    s.conn().execute("UPDATE sales_invoices SET date = ?1", [retail_store::clock::fmt_date(retail_store::clock::today())]).unwrap();
    sell(&mut s).unwrap();
}

/// An update must leave the books, the stock, and every record as they were (the user,
/// 2026-11-27: updates installed "without any degradation"). The figures are read before and
/// after; anything worse is named.
#[test]
fn an_update_that_harms_the_data_is_caught() {
    use retail_domain::accounting::PaymentMode;
    use retail_domain::{Paise, Qty};
    use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
    use retail_store::sales::{Cart, CartDiscount, CartLine, Checkout, new_client_key};
    let d = dir("health");
    let db = d.join("shop.sqlite3");
    {
        let mut s = Store::open(&db).unwrap();
        let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
        let pid = s
            .create_product_listed(
                &owner,
                &ProductInput {
                    item: "Shirt".into(),
                    kind: ProductKind::Garment,
                    hsn: "620520".into(),
                    unit: "PCS".into(),
                    variants: vec![VariantInput { size: "M".into(), price: Paise::from_rupees(1_000), mrp: Paise::from_rupees(1_000), ..Default::default() }],
                    ..Default::default()
                },
            )
            .unwrap();
        let vid = s.product_variants(pid).unwrap()[0].variant_id;
        s.post_opening_stock(&owner, vid, Qty::units(5), Paise::from_rupees(500)).unwrap();
        let v = s.variant(vid).unwrap();
        let cart = Cart { lines: vec![CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }], ..Default::default() };
        let co = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, Paise::from_rupees(1_000))], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
        s.finalize_sale(&owner, &cart, &co).unwrap();
        s.checkpoint().unwrap();
    }
    let before = health(&db).unwrap();
    assert!(before.books_balance && before.stock_gap == 0);
    assert!(before.counts.iter().any(|(t, n)| t == "sales_invoices" && *n == 1));
    // Opening it again changes nothing.
    drop(Store::open(&db).unwrap());
    assert!(health(&db).unwrap().worse_than(&before).is_empty());

    // An update that lost a line in the books and changed the stock's value.
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute("DELETE FROM journal_lines WHERE id = (SELECT MAX(id) FROM journal_lines)", []).unwrap();
    conn.execute("UPDATE stock_balances SET value = value + 100", []).unwrap();
    drop(conn);
    let worse = health(&db).unwrap().worse_than(&before);
    assert_eq!(worse, vec!["the books no longer balance".to_string(), "the stock's value no longer matches the books".into(), "1 of 6 lines in the books are missing".into()], "{worse:?}");
    let _ = std::fs::remove_dir_all(&d);
}
