//! Times the store queries behind Home, Settings, the counter, Reports, the day book,
//! Customers, Products, Stock and What to order on a shop file, each three times (2026-11-28,
//! finding slow screens). Use a copy or the big made-up shop (`big_shop`), never the shop's
//! own file:
//!
//!   cargo run --release -p retail_store --example perf_probe -- <copy.sqlite3>

use std::time::Instant;

use retail_store::Store;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).ok_or("usage: perf_probe <shop.sqlite3>")?;
    let s = Store::open(std::path::Path::new(&path))?;
    let owner = s.owner()?;
    let today = retail_store::clock::today();
    macro_rules! t {
        ($name:expr, $e:expr) => {{
            let mut times = Vec::new();
            for _ in 0..3 {
                let started = Instant::now();
                let _ = std::hint::black_box($e);
                times.push(started.elapsed().as_micros());
            }
            println!("{:>9.1} ms first, {:>7.1} ms after  {}", times[0] as f64 / 1000.0, times[1..].iter().min().unwrap_or(&0).clone() as f64 / 1000.0, $name);
        }};
    }
    println!("-- Home");
    t!("today_summary", s.today_summary());
    t!("clock_behind", s.clock_behind());
    t!("upi_waiting", s.upi_waiting());
    t!("reminders_today", s.reminders_today(&owner));
    t!("open_full_count", s.open_full_count());
    t!("composition_due", s.composition_due(today));
    t!("composition_year_turnover", s.composition_year_turnover(today));
    t!("tags_to_print", s.tags_to_print());
    t!("sale_campaigns", s.sale_campaigns());
    t!("discount_budget_status", s.discount_budget_status(today));
    t!("category_budgets", s.category_budgets(today));
    t!("last_verified_backup", s.last_verified_backup());
    println!("-- Settings");
    t!("old_summary", s.old_summary());
    t!("has_old_records", s.has_old_records());
    t!("people", s.people());
    t!("tax_rules", s.tax_rules());
    t!("job_types", s.job_types());
    t!("bank_accounts", s.bank_accounts());
    t!("old_upi_clearing", s.old_upi_clearing());
    t!("opening_balances", s.opening_balances());
    t!("tag_layout", s.tag_layout());
    println!("-- Counter");
    let tag: String = s.conn().query_row("SELECT code FROM barcodes ORDER BY variant_id DESC LIMIT 1", [], |r| r.get(0)).unwrap_or_default();
    t!("find_by_code(a tag)", s.find_by_code(&tag));
    t!("find_by_code(not a tag)", s.find_by_code("NOPE12345"));
    t!("search_variants(shirt)", s.search_variants("shirt", 20));
    t!("search_variants(aarav m)", s.search_variants("aarav m", 20));
    t!("search_variants(zz no match)", s.search_variants("zz", 20));
    println!("-- Reports");
    let month = time::Date::from_calendar_date(today.year(), today.month(), 1)?;
    t!("sales_by_day(today)", s.sales_by_day(today, today));
    t!("sales_by_day(this month)", s.sales_by_day(month, today));
    t!("returns_between(today)", s.returns_between(Some(today), Some(today)));
    println!("-- Bills and what is left to pay on them");
    t!("invoices(500)", s.invoices("", None, None, 500));
    t!("reminders_today", s.reminders_today(&owner));
    println!("-- Books");
    t!("day_book(today)", s.day_book(today, today));
    t!("day_book(this month)", s.day_book(time::Date::from_calendar_date(today.year(), today.month(), 1)?, today));
    println!("-- Customers and Products");
    t!("customers", s.customers("", false));
    t!("account_balance(receivables)", s.account_balance(retail_domain::accounting::acct::RECEIVABLES));
    t!("products", s.products(""));
    println!("-- Stock, What to order, Tailoring");
    t!("purchase_bills", s.purchase_bills(None));
    t!("tags_waiting_pieces", s.tags_waiting_pieces());
    t!("tags_to_print", s.tags_to_print());
    t!("reorder_suggestions", s.reorder_suggestions());
    t!("tailoring_orders(all)", s.tailoring_orders(retail_store::tailoring::OrderList::All, None, ""));
    t!("tailoring_orders(owed)", s.tailoring_orders(retail_store::tailoring::OrderList::Owed, None, ""));
    t!("tailoring_counts", s.tailoring_counts());
    Ok(())
}
