//! Finding the rows that belong to one document uses an index (2026-11-28). Without one,
//! SQLite read the whole table for every document: on a made-up year of 20,000 bills the day
//! book took 0.8 s for one day and 23 s for a month. Checked from SQLite's own query plans,
//! so the check does not depend on how fast the computer is.

use retail_domain::Paise;
use retail_store::Store;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::setup::CompanySetup;

mod common;
use common::Listed;

fn plan(s: &Store, sql: &str) -> String {
    let mut st = s.conn().prepare(&format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
    st.query_map([], |r| r.get::<_, String>(3)).unwrap().map(|r| r.unwrap()).collect::<Vec<_>>().join("\n")
}

#[test]
fn the_rows_of_one_document_are_found_by_index() {
    let s = Store::open_in_memory().unwrap();
    for (sql, table) in [
        // The day book's amount and lines of each journal.
        ("SELECT j.id, (SELECT SUM(debit) FROM journal_lines WHERE journal_id = j.id) FROM journals j WHERE j.date BETWEEN '2026-11-01' AND '2026-11-30'", "journal_lines"),
        ("SELECT * FROM journal_lines WHERE journal_id = 1", "journal_lines"),
        ("SELECT * FROM payments WHERE doc_type = 'sale' AND doc_id = 1", "payments"),
        ("SELECT * FROM purchase_lines WHERE bill_id = 1", "purchase_lines"),
        ("SELECT * FROM purchase_lines WHERE variant_id = 1", "purchase_lines"),
        ("SELECT * FROM sales_return_lines WHERE return_id = 1", "sales_return_lines"),
        ("SELECT * FROM purchase_return_lines WHERE return_id = 1", "purchase_return_lines"),
        // Today's reminders: who has a bill with money still due (062).
        ("SELECT customer_id FROM sales_invoices WHERE customer_id IS NOT NULL AND status = 'final' AND tailoring_book = 0 AND due > 0", "sales_invoices"),
    ] {
        let p = plan(&s, sql);
        assert!(!p.contains(&format!("SCAN {table}")), "{sql} reads all of {table}:\n{p}");
    }
}

/// One product's line, read alone, is the same as its line on the Products list.
#[test]
fn one_product_reads_as_on_the_list() {
    let mut s = Store::open_in_memory().unwrap();
    let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
    let mut ids = Vec::new();
    for (item, price) in [("Shirt", 900), ("Saree", 2_400)] {
        let variants = ["M", "L"].iter().map(|z| VariantInput { size: z.to_string(), price: Paise::from_rupees(price), mrp: Paise::from_rupees(price), ..Default::default() }).collect();
        ids.push(s.create_product_listed(&owner, &ProductInput { item: item.into(), brand: "Aarav".into(), model: format!("A{price}"), kind: ProductKind::Garment, hsn: "620520".into(), unit: "PCS".into(), variants, ..Default::default() }).unwrap());
    }
    let list = s.products("").unwrap();
    for id in ids {
        let alone = s.product_summary(id).unwrap().expect("found");
        let listed = list.iter().find(|p| p.id == id).expect("listed");
        assert_eq!((alone.name.as_str(), alone.variant_count, alone.min_price), (listed.name.as_str(), listed.variant_count, listed.min_price));
    }
    assert!(s.product_summary(999).unwrap().is_none());
}
