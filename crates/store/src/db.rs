//! Connection setup and numbered migrations.

use rusqlite::Connection;

use crate::StoreResult;

/// Numbered migrations. Never edit a shipped migration; add a new one.
const MIGRATIONS: &[(&str, &str)] = &[("001_foundation", MIGRATION_001), ("002_returns", MIGRATION_002), ("003_purchase_returns", MIGRATION_003), ("004_opening_balances", MIGRATION_004), ("005_bill_cancel", MIGRATION_005), ("006_stock_adjustments", MIGRATION_006), ("007_day_closings", MIGRATION_007), ("008_detail_lists", MIGRATION_008), ("009_bank_accounts_upi", MIGRATION_009), ("010_customers_reminders", MIGRATION_010), ("011_accountant_role", MIGRATION_011), ("012_discount_budgets", MIGRATION_012), ("013_stock_counts", MIGRATION_013), ("014_opening_balances", MIGRATION_014), ("015_second_backup", MIGRATION_015), ("016_held_items", MIGRATION_016), ("017_vendor_claims", MIGRATION_017), ("018_claims_and_no_bill", MIGRATION_018), ("019_category_budgets", MIGRATION_019), ("020_outcome_records", MIGRATION_020), ("021_scheduled_sales", MIGRATION_021), ("022_tags_to_print", MIGRATION_022), ("023_old_records", MIGRATION_023), ("024_credit_limits", MIGRATION_024), ("025_clearance_sales", MIGRATION_025), ("026_vendor_bill_files", MIGRATION_026), ("027_products_from_lists", MIGRATION_027), ("028_vendor_bill_prices", MIGRATION_028), ("029_vendor_bill_tags", MIGRATION_029), ("030_expense_receipts", MIGRATION_030), ("031_price_lists", MIGRATION_031), ("032_multi_buy", MIGRATION_032), ("033_buy_get_free", MIGRATION_033), ("034_spend_threshold", MIGRATION_034), ("035_sale_reviews", MIGRATION_035), ("036_combos", MIGRATION_036), ("037_models_by_brand", MIGRATION_037), ("038_items_not_categories", MIGRATION_038), ("039_sets_and_pairs", MIGRATION_039), ("040_vendor_funded_sales", MIGRATION_040), ("041_markdown_steps", MIGRATION_041), ("042_templates_festivals_budgets", MIGRATION_042), ("043_people_and_pins", MIGRATION_043), ("044_held_by_person", MIGRATION_044), ("045_allowances", MIGRATION_045), ("046_lines_removed", MIGRATION_046), ("047_drawer_counts", MIGRATION_047), ("048_vendor_terms", MIGRATION_048), ("049_owners", MIGRATION_049), ("050_items_decide", MIGRATION_050), ("051_capital_sizes", MIGRATION_051), ("052_piece_barcodes", MIGRATION_052), ("053_people_removed", MIGRATION_053), ("054_gst_scheme", MIGRATION_054), ("055_composition_tax", MIGRATION_055), ("056_tailoring_apart", MIGRATION_056), ("057_tailoring_cash_short", MIGRATION_057), ("058_name_casing", MIGRATION_058), ("059_tailoring_pieces", MIGRATION_059), ("060_credits_and_edits", MIGRATION_060), ("061_lookup_indexes", MIGRATION_061), ("062_dues_index", MIGRATION_062), ("063_capital_details", MIGRATION_063), ("064_tag_choice", MIGRATION_064), ("065_bill_discount", MIGRATION_065), ("066_older_prices", MIGRATION_066), ("067_price_since", MIGRATION_067), ("068_custom_labels", MIGRATION_068), ("069_cloud_backup", MIGRATION_069), ("070_paired_phones", MIGRATION_070), ("071_phone_decisions", MIGRATION_071), ("072_bill_payments", MIGRATION_072)];

/// The names of every migration this version of the app knows, oldest first.
pub(crate) fn migration_names() -> impl Iterator<Item = &'static str> {
    MIGRATIONS.iter().map(|(n, _)| *n)
}

pub fn configure(conn: &Connection) -> StoreResult<()> {
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         PRAGMA journal_mode = WAL;
         PRAGMA synchronous = FULL;
         PRAGMA busy_timeout = 5000;
         PRAGMA trusted_schema = OFF;",
    )?;
    Ok(())
}

/// The upgrade's step that sets each item from its products, for tests.
#[doc(hidden)]
pub fn reseed_item_settings_for_tests(conn: &Connection) -> StoreResult<()> {
    crate::items::seed_item_settings(conn)
}

pub fn migrate(conn: &mut Connection) -> StoreResult<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            name TEXT PRIMARY KEY,
            applied_at TEXT NOT NULL
        );",
    )?;
    for (name, sql) in MIGRATIONS {
        let done: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_migrations WHERE name = ?1)",
            [name],
            |r| r.get(0),
        )?;
        if done {
            continue;
        }
        // Rebuilding a table other tables point at needs foreign keys off while it runs
        // (SQLite's own procedure); they are checked before the change is kept.
        let rebuild = *name == "011_accountant_role" || *name == "033_buy_get_free" || *name == "036_combos" || *name == "038_items_not_categories";
        if rebuild {
            conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        if *name == "008_detail_lists" {
            // The lists start with every brand, section, and category products already use.
            crate::details::seed_lists(&tx)?;
        }
        if *name == "027_products_from_lists" {
            // Every detail is a list from now on: the starter lists, and every value products
            // already use, go on them.
            crate::details::seed_starter_lists(&tx)?;
        }
        if *name == "038_items_not_categories" {
            // The shop's lists are its own: ready-made values no product uses come off.
            crate::details::drop_unused_starters(&tx)?;
        }
        if *name == "037_models_by_brand" {
            // Each brand gets its own list of models, from the products that have them.
            crate::details::models_by_brand(&tx)?;
        }
        if *name == "060_credits_and_edits" {
            // Credit from exchanges before this version: what the bills since then used up
            // is taken off, oldest first; what is left waits on Returns & exchanges.
            crate::credits::seed_from_history(&tx)?;
        }
        if *name == "063_capital_details" {
            // Models, sizes, and colours in capitals (RN 8820, FREE SIZE, LIGHT BLUE), on the
            // lists and on products; product names are made again, bills keep theirs.
            crate::details::tidy_casing(&tx)?;
        }
        if *name == "058_name_casing" {
            // Names written one way, however they were typed: vendors in capitals, the
            // rest in proper case, on the lists and on products (bills keep theirs).
            crate::details::tidy_casing(&tx)?;
            crate::parties::tidy_names(&tx)?;
        }
        if *name == "057_tailoring_cash_short" {
            // Cash handed back on 1.0.8 that the tailoring cash did not have came from the
            // shop drawer.
            crate::tailoring_money::repair_short_cash(&tx)?;
        }
        if *name == "051_capital_sizes" {
            // Letter sizes in capitals everywhere: "xl" is "XL".
            crate::details::capital_sizes(&tx)?;
        }
        if *name == "050_items_decide" {
            // Each item products use is sold the way most of its products are.
            crate::items::seed_item_settings(&tx)?;
        }
        if *name == "009_bank_accounts_upi" {
            // The shop's existing Bank account becomes its first bank account.
            crate::bank::seed_first_account(&tx)?;
        }
        if rebuild {
            let broken: i64 = tx.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| r.get(0))?;
            if broken > 0 {
                return crate::invalid("The database has broken links between records; the upgrade stopped without changing anything");
            }
        }
        tx.execute(
            "INSERT INTO schema_migrations(name, applied_at) VALUES (?1, ?2)",
            (name, crate::clock::now_string()),
        )?;
        tx.commit()?;
        if rebuild {
            conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        }
    }
    Ok(())
}

const MIGRATION_001: &str = r#"
CREATE TABLE company (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    name TEXT NOT NULL,
    legal_name TEXT NOT NULL DEFAULT '',
    gst_registered INTEGER NOT NULL,
    gstin TEXT NOT NULL DEFAULT '',
    state_code TEXT NOT NULL,
    address TEXT NOT NULL DEFAULT '',
    phone TEXT NOT NULL DEFAULT '',
    email TEXT NOT NULL DEFAULT '',
    fy_start_month INTEGER NOT NULL DEFAULT 4,
    invoice_prefix TEXT NOT NULL DEFAULT 'INV',
    invoice_footer TEXT NOT NULL DEFAULT '',
    backup_dir TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL
);

CREATE TABLE users (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('owner', 'cashier')),
    pin_hash TEXT NOT NULL,
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL
);

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE accounts (
    code TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('asset', 'liability', 'equity', 'income', 'expense')),
    is_system INTEGER NOT NULL DEFAULT 0,
    active INTEGER NOT NULL DEFAULT 1
);

CREATE TABLE journals (
    id INTEGER PRIMARY KEY,
    date TEXT NOT NULL,
    doc_type TEXT NOT NULL,
    doc_id INTEGER NOT NULL,
    narration TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
CREATE INDEX journals_doc ON journals(doc_type, doc_id);
CREATE INDEX journals_date ON journals(date);

CREATE TABLE journal_lines (
    id INTEGER PRIMARY KEY,
    journal_id INTEGER NOT NULL REFERENCES journals(id),
    account_code TEXT NOT NULL REFERENCES accounts(code),
    debit INTEGER NOT NULL DEFAULT 0 CHECK (debit >= 0),
    credit INTEGER NOT NULL DEFAULT 0 CHECK (credit >= 0),
    memo TEXT NOT NULL DEFAULT ''
);
CREATE INDEX journal_lines_account ON journal_lines(account_code);

CREATE TABLE tax_rules (
    code TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    hsn_prefixes TEXT NOT NULL,
    effective_from TEXT NOT NULL,
    effective_to TEXT,
    slab TEXT NOT NULL CHECK (slab IN ('flat', 'threshold')),
    rate_bps INTEGER NOT NULL DEFAULT 0,
    threshold INTEGER NOT NULL DEFAULT 0,
    rate_above_bps INTEGER NOT NULL DEFAULT 0,
    note TEXT NOT NULL DEFAULT ''
);

CREATE TABLE products (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    brand TEXT NOT NULL DEFAULT '',
    department TEXT NOT NULL DEFAULT '',
    category TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL DEFAULT 'garment' CHECK (kind IN ('garment', 'saree', 'fabric', 'other')),
    hsn TEXT NOT NULL,
    unit TEXT NOT NULL DEFAULT 'PCS',
    reorder_level INTEGER NOT NULL DEFAULT 0,
    attributes TEXT NOT NULL DEFAULT '{}',
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL
);

CREATE TABLE variants (
    id INTEGER PRIMARY KEY,
    product_id INTEGER NOT NULL REFERENCES products(id),
    size TEXT NOT NULL DEFAULT '',
    color TEXT NOT NULL DEFAULT '',
    sku TEXT NOT NULL UNIQUE,
    mrp INTEGER NOT NULL DEFAULT 0,
    price INTEGER NOT NULL,
    rate_override_bps INTEGER,
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL
);
CREATE INDEX variants_product ON variants(product_id);

CREATE TABLE barcodes (
    code TEXT PRIMARY KEY,
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    created_at TEXT NOT NULL
);
CREATE INDEX barcodes_variant ON barcodes(variant_id);

CREATE TABLE stock_balances (
    variant_id INTEGER PRIMARY KEY REFERENCES variants(id),
    qty INTEGER NOT NULL DEFAULT 0,
    value INTEGER NOT NULL DEFAULT 0,
    last_unit_cost INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE stock_movements (
    id INTEGER PRIMARY KEY,
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    qty INTEGER NOT NULL,
    value INTEGER NOT NULL,
    kind TEXT NOT NULL,
    doc_type TEXT NOT NULL,
    doc_id INTEGER NOT NULL,
    at TEXT NOT NULL,
    user_id INTEGER REFERENCES users(id),
    reason TEXT NOT NULL DEFAULT ''
);
CREATE INDEX stock_movements_variant ON stock_movements(variant_id, at);

CREATE TABLE customers (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    phone TEXT UNIQUE,
    email TEXT NOT NULL DEFAULT '',
    address TEXT NOT NULL DEFAULT '',
    state_code TEXT NOT NULL DEFAULT '',
    gstin TEXT NOT NULL DEFAULT '',
    notes TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL
);

CREATE TABLE vendors (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    phone TEXT NOT NULL DEFAULT '',
    state_code TEXT NOT NULL DEFAULT '',
    gstin TEXT NOT NULL DEFAULT '',
    payment_terms_days INTEGER NOT NULL DEFAULT 0,
    notes TEXT NOT NULL DEFAULT '',
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL
);

CREATE TABLE workers (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    phone TEXT NOT NULL DEFAULT '',
    role TEXT NOT NULL CHECK (role IN ('cutter', 'tailor', 'both')),
    notes TEXT NOT NULL DEFAULT '',
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL
);

CREATE TABLE purchase_bills (
    id INTEGER PRIMARY KEY,
    vendor_id INTEGER NOT NULL REFERENCES vendors(id),
    supplier_bill_no TEXT NOT NULL DEFAULT '',
    bill_date TEXT NOT NULL,
    received_date TEXT NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('draft', 'posted')),
    supply TEXT NOT NULL CHECK (supply IN ('intra', 'inter')),
    taxable INTEGER NOT NULL DEFAULT 0,
    cgst INTEGER NOT NULL DEFAULT 0,
    sgst INTEGER NOT NULL DEFAULT 0,
    igst INTEGER NOT NULL DEFAULT 0,
    round_off INTEGER NOT NULL DEFAULT 0,
    total INTEGER NOT NULL DEFAULT 0,
    notes TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    posted_at TEXT,
    posted_by INTEGER REFERENCES users(id)
);

CREATE TABLE purchase_lines (
    id INTEGER PRIMARY KEY,
    bill_id INTEGER NOT NULL REFERENCES purchase_bills(id) ON DELETE CASCADE,
    line_no INTEGER NOT NULL,
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    qty INTEGER NOT NULL,
    rate INTEGER NOT NULL,
    discount_bps INTEGER NOT NULL DEFAULT 0,
    gst_rate_bps INTEGER NOT NULL,
    taxable INTEGER NOT NULL,
    tax INTEGER NOT NULL,
    total INTEGER NOT NULL
);

CREATE TABLE doc_sequences (
    doc_type TEXT NOT NULL,
    fy TEXT NOT NULL,
    next INTEGER NOT NULL,
    PRIMARY KEY (doc_type, fy)
);

CREATE TABLE sales_invoices (
    id INTEGER PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    fy TEXT NOT NULL,
    date TEXT NOT NULL,
    customer_id INTEGER REFERENCES customers(id),
    customer_name TEXT NOT NULL DEFAULT '',
    customer_phone TEXT NOT NULL DEFAULT '',
    customer_gstin TEXT NOT NULL DEFAULT '',
    customer_state TEXT NOT NULL DEFAULT '',
    supply TEXT NOT NULL CHECK (supply IN ('intra', 'inter')),
    status TEXT NOT NULL DEFAULT 'final' CHECK (status IN ('final', 'cancelled')),
    gross INTEGER NOT NULL,
    discount INTEGER NOT NULL,
    taxable INTEGER NOT NULL,
    cgst INTEGER NOT NULL,
    sgst INTEGER NOT NULL,
    igst INTEGER NOT NULL,
    round_off INTEGER NOT NULL,
    total INTEGER NOT NULL,
    paid INTEGER NOT NULL,
    due INTEGER NOT NULL,
    advance_applied INTEGER NOT NULL DEFAULT 0,
    discount_reason TEXT NOT NULL DEFAULT '',
    override_reason TEXT NOT NULL DEFAULT '',
    override_by INTEGER REFERENCES users(id),
    cashier_id INTEGER REFERENCES users(id),
    tailoring_order_id INTEGER,
    client_key TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL
);
CREATE INDEX sales_invoices_date ON sales_invoices(date);
CREATE INDEX sales_invoices_customer ON sales_invoices(customer_id);

CREATE TABLE sales_lines (
    id INTEGER PRIMARY KEY,
    invoice_id INTEGER NOT NULL REFERENCES sales_invoices(id),
    line_no INTEGER NOT NULL,
    variant_id INTEGER REFERENCES variants(id),
    description TEXT NOT NULL,
    hsn TEXT NOT NULL,
    is_service INTEGER NOT NULL DEFAULT 0,
    qty INTEGER NOT NULL,
    unit_price INTEGER NOT NULL,
    gross INTEGER NOT NULL,
    line_discount INTEGER NOT NULL,
    bill_share INTEGER NOT NULL,
    net INTEGER NOT NULL,
    taxable INTEGER NOT NULL,
    rate_bps INTEGER NOT NULL,
    cgst INTEGER NOT NULL,
    sgst INTEGER NOT NULL,
    igst INTEGER NOT NULL,
    rule_code TEXT NOT NULL DEFAULT '',
    explanation TEXT NOT NULL DEFAULT '',
    cost INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX sales_lines_invoice ON sales_lines(invoice_id);
CREATE INDEX sales_lines_variant ON sales_lines(variant_id);

CREATE TABLE held_bills (
    id INTEGER PRIMARY KEY,
    label TEXT NOT NULL,
    payload TEXT NOT NULL,
    created_at TEXT NOT NULL
);

CREATE TABLE payments (
    id INTEGER PRIMARY KEY,
    direction TEXT NOT NULL CHECK (direction IN ('in', 'out')),
    party_type TEXT NOT NULL CHECK (party_type IN ('customer', 'vendor', 'worker', 'none')),
    party_id INTEGER,
    mode TEXT NOT NULL CHECK (mode IN ('cash', 'upi', 'card', 'bank')),
    amount INTEGER NOT NULL CHECK (amount > 0),
    date TEXT NOT NULL,
    doc_type TEXT NOT NULL,
    doc_id INTEGER NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
CREATE INDEX payments_party ON payments(party_type, party_id);
CREATE INDEX payments_date ON payments(date);

CREATE TABLE job_types (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL UNIQUE,
    default_charge INTEGER NOT NULL DEFAULT 0,
    measurement_fields TEXT NOT NULL DEFAULT '',
    active INTEGER NOT NULL DEFAULT 1,
    sort INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE tailoring_orders (
    id INTEGER PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    customer_id INTEGER REFERENCES customers(id),
    customer_name TEXT NOT NULL,
    customer_phone TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL,
    own_use INTEGER NOT NULL DEFAULT 0,
    booked_on TEXT NOT NULL,
    trial_on TEXT,
    due_on TEXT NOT NULL,
    delivered_on TEXT,
    total INTEGER NOT NULL DEFAULT 0,
    advance INTEGER NOT NULL DEFAULT 0,
    notes TEXT NOT NULL DEFAULT '',
    invoice_id INTEGER REFERENCES sales_invoices(id),
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
CREATE INDEX tailoring_orders_status ON tailoring_orders(status, due_on);

CREATE TABLE tailoring_jobs (
    id INTEGER PRIMARY KEY,
    order_id INTEGER NOT NULL REFERENCES tailoring_orders(id),
    line_no INTEGER NOT NULL,
    job_type TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    fabric_source TEXT NOT NULL DEFAULT 'customer' CHECK (fabric_source IN ('customer', 'shop')),
    measurements TEXT NOT NULL DEFAULT '{}',
    instructions TEXT NOT NULL DEFAULT '',
    charge INTEGER NOT NULL DEFAULT 0,
    cutter_id INTEGER REFERENCES workers(id),
    cutter_cost INTEGER NOT NULL DEFAULT 0,
    tailor_id INTEGER REFERENCES workers(id),
    tailor_cost INTEGER NOT NULL DEFAULT 0,
    worker_cost_posted INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX tailoring_jobs_order ON tailoring_jobs(order_id);

CREATE TABLE tailoring_events (
    id INTEGER PRIMARY KEY,
    order_id INTEGER NOT NULL REFERENCES tailoring_orders(id),
    status TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    at TEXT NOT NULL,
    user_id INTEGER REFERENCES users(id)
);

CREATE TABLE customer_measurements (
    id INTEGER PRIMARY KEY,
    customer_id INTEGER NOT NULL REFERENCES customers(id),
    job_type TEXT NOT NULL,
    measurements TEXT NOT NULL,
    taken_on TEXT NOT NULL
);
CREATE INDEX customer_measurements_lookup ON customer_measurements(customer_id, job_type, taken_on);

CREATE TABLE own_use_docs (
    id INTEGER PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    date TEXT NOT NULL,
    reason TEXT NOT NULL CHECK (reason IN ('own_use', 'gift', 'sample')),
    note TEXT NOT NULL DEFAULT '',
    total_cost INTEGER NOT NULL,
    itc_to_reverse INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);

CREATE TABLE own_use_lines (
    id INTEGER PRIMARY KEY,
    doc_id INTEGER NOT NULL REFERENCES own_use_docs(id),
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    qty INTEGER NOT NULL,
    cost INTEGER NOT NULL
);

CREATE TABLE audit_events (
    id INTEGER PRIMARY KEY,
    at TEXT NOT NULL,
    user_id INTEGER REFERENCES users(id),
    action TEXT NOT NULL,
    entity TEXT NOT NULL,
    entity_id INTEGER,
    detail TEXT NOT NULL DEFAULT ''
);
CREATE INDEX audit_events_at ON audit_events(at);

CREATE TABLE backups (
    id INTEGER PRIMARY KEY,
    at TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('first', 'manual', 'automatic')),
    path TEXT NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    verified INTEGER NOT NULL DEFAULT 0,
    error TEXT NOT NULL DEFAULT ''
);
"#;

const MIGRATION_002: &str = r#"
ALTER TABLE sales_invoices ADD COLUMN return_by TEXT;
ALTER TABLE sales_invoices ADD COLUMN exchange_by TEXT;

CREATE TABLE sales_returns (
    id INTEGER PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    invoice_id INTEGER NOT NULL REFERENCES sales_invoices(id),
    date TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('return', 'exchange')),
    reason TEXT NOT NULL,
    destination TEXT NOT NULL CHECK (destination IN ('available', 'inspection', 'damaged')),
    settlement TEXT NOT NULL CHECK (settlement IN ('refund', 'reduce_dues', 'exchange_credit')),
    refund_mode TEXT NOT NULL DEFAULT '',
    taxable INTEGER NOT NULL,
    cgst INTEGER NOT NULL,
    sgst INTEGER NOT NULL,
    igst INTEGER NOT NULL,
    round_off INTEGER NOT NULL DEFAULT 0,
    total INTEGER NOT NULL,
    cost INTEGER NOT NULL DEFAULT 0,
    late_reason TEXT NOT NULL DEFAULT '',
    late_by INTEGER REFERENCES users(id),
    client_key TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
CREATE INDEX sales_returns_invoice ON sales_returns(invoice_id);

CREATE TABLE sales_return_lines (
    id INTEGER PRIMARY KEY,
    return_id INTEGER NOT NULL REFERENCES sales_returns(id),
    invoice_line_id INTEGER NOT NULL REFERENCES sales_lines(id),
    variant_id INTEGER REFERENCES variants(id),
    qty INTEGER NOT NULL CHECK (qty > 0),
    net INTEGER NOT NULL,
    taxable INTEGER NOT NULL,
    cgst INTEGER NOT NULL,
    sgst INTEGER NOT NULL,
    igst INTEGER NOT NULL,
    cost INTEGER NOT NULL
);
CREATE INDEX sales_return_lines_line ON sales_return_lines(invoice_line_id);

CREATE TABLE held_stock (
    id INTEGER PRIMARY KEY,
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    state TEXT NOT NULL CHECK (state IN ('inspection', 'damaged')),
    qty INTEGER NOT NULL,
    value INTEGER NOT NULL,
    return_id INTEGER REFERENCES sales_returns(id),
    at TEXT NOT NULL,
    user_id INTEGER REFERENCES users(id),
    resolved_at TEXT,
    resolution TEXT
);

INSERT OR IGNORE INTO accounts(code, name, kind, is_system)
    SELECT '1210', 'Stock held (returns to check, damaged)', 'asset', 1 WHERE EXISTS (SELECT 1 FROM company);
"#;

const MIGRATION_003: &str = r#"
CREATE TABLE purchase_returns (
    id INTEGER PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    vendor_id INTEGER NOT NULL REFERENCES vendors(id),
    date TEXT NOT NULL,
    reason TEXT NOT NULL,
    settlement TEXT NOT NULL CHECK (settlement IN ('reduce_payable', 'refund')),
    refund_mode TEXT NOT NULL DEFAULT '',
    taxable INTEGER NOT NULL,
    cgst INTEGER NOT NULL,
    sgst INTEGER NOT NULL,
    igst INTEGER NOT NULL,
    total INTEGER NOT NULL,
    cost INTEGER NOT NULL,
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);

CREATE TABLE purchase_return_lines (
    id INTEGER PRIMARY KEY,
    return_id INTEGER NOT NULL REFERENCES purchase_returns(id),
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    qty INTEGER NOT NULL CHECK (qty > 0),
    rate INTEGER NOT NULL,
    gst_rate_bps INTEGER NOT NULL,
    taxable INTEGER NOT NULL,
    tax INTEGER NOT NULL,
    cost INTEGER NOT NULL
);
"#;

const MIGRATION_004: &str = r#"
CREATE TABLE opening_balances (
    id INTEGER PRIMARY KEY,
    party_type TEXT NOT NULL CHECK (party_type IN ('customer', 'vendor')),
    party_id INTEGER NOT NULL,
    amount INTEGER NOT NULL CHECK (amount > 0),
    date TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
CREATE INDEX opening_balances_party ON opening_balances(party_type, party_id);
"#;

// Same-day bill cancellation: the bill keeps its number and is marked cancelled.
const MIGRATION_005: &str = r#"
ALTER TABLE sales_invoices ADD COLUMN cancelled_at TEXT;
ALTER TABLE sales_invoices ADD COLUMN cancelled_by INTEGER REFERENCES users(id);
ALTER TABLE sales_invoices ADD COLUMN cancel_reason TEXT NOT NULL DEFAULT '';
"#;

// Stock corrections: shelf counts, lost or stolen goods, damaged goods thrown away.
const MIGRATION_006: &str = r#"
CREATE TABLE stock_adjustments (
    id INTEGER PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    date TEXT NOT NULL,
    reason TEXT NOT NULL CHECK (reason IN ('count', 'lost', 'damaged')),
    note TEXT NOT NULL DEFAULT '',
    value_down INTEGER NOT NULL DEFAULT 0,
    value_up INTEGER NOT NULL DEFAULT 0,
    itc_to_reverse INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);

CREATE TABLE stock_adjustment_lines (
    id INTEGER PRIMARY KEY,
    adjustment_id INTEGER NOT NULL REFERENCES stock_adjustments(id),
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    expected INTEGER NOT NULL,
    counted INTEGER NOT NULL CHECK (counted >= 0),
    value INTEGER NOT NULL
);
CREATE INDEX stock_adjustment_lines_doc ON stock_adjustment_lines(adjustment_id);
"#;

// End-of-day closing: the cash drawer is counted against the books, any difference goes to
// "Cash short or over", and cash taken home or put in the bank leaves the drawer.
// Shops set up before this migration get the new account here; new shops get it from the
// preset chart when the company is created.
const MIGRATION_007: &str = r#"
INSERT INTO accounts(code, name, kind, is_system)
    SELECT '5950', 'Cash short or over', 'expense', 1
    WHERE EXISTS (SELECT 1 FROM accounts) AND NOT EXISTS (SELECT 1 FROM accounts WHERE code = '5950');

CREATE TABLE day_closings (
    id INTEGER PRIMARY KEY,
    date TEXT NOT NULL UNIQUE,
    expected_cash INTEGER NOT NULL,
    counted_cash INTEGER NOT NULL CHECK (counted_cash >= 0),
    kept_cash INTEGER NOT NULL CHECK (kept_cash >= 0),
    to_owner INTEGER NOT NULL DEFAULT 0 CHECK (to_owner >= 0),
    to_bank INTEGER NOT NULL DEFAULT 0 CHECK (to_bank >= 0),
    note TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
"#;

const MIGRATION_008: &str = r#"
-- The shop's lists of brands, sections, and categories (PRD §19.5). `key` is the value in
-- lower case with single spaces, so "Biba" and "BIBA " are one value.
CREATE TABLE detail_values (
    id INTEGER PRIMARY KEY,
    detail TEXT NOT NULL,
    name TEXT NOT NULL,
    key TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (detail, key)
);
"#;

// UPI QR on bills and bank accounts (UPI QR PRD): each bank account is its own account in
// the books with its UPI IDs; money from bills printed with a UPI QR waits in its own
// account until the cashier sees it arrive. Payments now name the account they moved.
const MIGRATION_009: &str = r#"
INSERT INTO accounts(code, name, kind, is_system)
    SELECT '1040', 'UPI waiting for confirmation', 'asset', 1
    WHERE EXISTS (SELECT 1 FROM accounts) AND NOT EXISTS (SELECT 1 FROM accounts WHERE code = '1040');

CREATE TABLE bank_accounts (
    id INTEGER PRIMARY KEY,
    account_code TEXT NOT NULL UNIQUE REFERENCES accounts(code),
    name TEXT NOT NULL,
    bank TEXT NOT NULL DEFAULT '',
    last4 TEXT NOT NULL DEFAULT '',
    account_number TEXT NOT NULL DEFAULT '',
    ifsc TEXT NOT NULL DEFAULT '',
    is_default INTEGER NOT NULL DEFAULT 0,
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL
);

CREATE TABLE upi_ids (
    id INTEGER PRIMARY KEY,
    bank_account_id INTEGER NOT NULL REFERENCES bank_accounts(id),
    upi_id TEXT NOT NULL,
    payee_name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('business', 'personal')),
    settles TEXT NOT NULL CHECK (settles IN ('direct', 'settlement')),
    clearing_code TEXT REFERENCES accounts(code),
    merchant_code TEXT NOT NULL DEFAULT '',
    is_default INTEGER NOT NULL DEFAULT 0,
    cashier_allowed INTEGER NOT NULL DEFAULT 1,
    tested_on TEXT,
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL
);
CREATE UNIQUE INDEX upi_ids_active ON upi_ids(upi_id) WHERE active = 1;

ALTER TABLE payments ADD COLUMN account_code TEXT REFERENCES accounts(code);
ALTER TABLE payments ADD COLUMN upi_id INTEGER REFERENCES upi_ids(id);
ALTER TABLE payments ADD COLUMN utr TEXT NOT NULL DEFAULT '';
-- Returns set against dues are recorded as payments but move no money, so they name no account.
UPDATE payments SET account_code = CASE mode WHEN 'cash' THEN '1000' WHEN 'upi' THEN '1020' WHEN 'card' THEN '1030' ELSE '1010' END
    WHERE NOT (doc_type = 'due_receipt' AND NOT EXISTS (SELECT 1 FROM journals j WHERE j.doc_type = 'due_receipt' AND j.doc_id = payments.id));

CREATE TABLE upi_waits (
    id INTEGER PRIMARY KEY,
    invoice_id INTEGER NOT NULL REFERENCES sales_invoices(id),
    upi_id INTEGER REFERENCES upi_ids(id),
    amount INTEGER NOT NULL CHECK (amount > 0),
    left_to_settle INTEGER NOT NULL CHECK (left_to_settle >= 0),
    status TEXT NOT NULL DEFAULT 'waiting' CHECK (status IN ('waiting', 'settled', 'cancelled')),
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id),
    settled_at TEXT,
    settled_by INTEGER REFERENCES users(id)
);
CREATE INDEX upi_waits_invoice ON upi_waits(invoice_id);
CREATE INDEX upi_waits_status ON upi_waits(status);
"#;

// Customers and reminders (Customers PRD): more customer details with offers consent,
// reminders the shop sends from its own WhatsApp or by phone, and lists for offers.
const MIGRATION_010: &str = r#"
ALTER TABLE customers ADD COLUMN phone2 TEXT NOT NULL DEFAULT '';
ALTER TABLE customers ADD COLUMN area TEXT NOT NULL DEFAULT '';
-- `MM-DD`, or `YYYY-MM-DD` when the year is known.
ALTER TABLE customers ADD COLUMN birthday TEXT NOT NULL DEFAULT '';
ALTER TABLE customers ADD COLUMN anniversary TEXT NOT NULL DEFAULT '';
ALTER TABLE customers ADD COLUMN language TEXT NOT NULL DEFAULT 'en';
-- '' not asked yet, 'yes', or 'no'; with when and who asked.
ALTER TABLE customers ADD COLUMN offers TEXT NOT NULL DEFAULT '';
ALTER TABLE customers ADD COLUMN offers_on TEXT;
ALTER TABLE customers ADD COLUMN offers_by INTEGER REFERENCES users(id);
ALTER TABLE customers ADD COLUMN no_messages INTEGER NOT NULL DEFAULT 0;
-- Set when a customer with bills is removed: their details are cleared, the bills kept.
ALTER TABLE customers ADD COLUMN removed_at TEXT;

CREATE TABLE reminders (
    id INTEGER PRIMARY KEY,
    customer_id INTEGER NOT NULL REFERENCES customers(id),
    kind TEXT NOT NULL,
    -- The stitching order or offer list it was about, or 0.
    ref INTEGER NOT NULL DEFAULT 0,
    action TEXT NOT NULL CHECK (action IN ('sent', 'called', 'skipped')),
    date TEXT NOT NULL,
    skip_until TEXT,
    note TEXT NOT NULL DEFAULT '',
    amount INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
CREATE INDEX reminders_customer ON reminders(customer_id, kind, date);

CREATE TABLE offer_lists (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    message TEXT NOT NULL,
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
CREATE TABLE offer_list_customers (
    list_id INTEGER NOT NULL REFERENCES offer_lists(id),
    customer_id INTEGER NOT NULL REFERENCES customers(id),
    PRIMARY KEY (list_id, customer_id)
);
"#;

// An accountant role (PRD §3.3): a person who reads the books, reports, and exports with
// their own PIN and changes nothing. The role list is part of the users table, so the
// table is rebuilt with the same rows.
const MIGRATION_011: &str = r#"
CREATE TABLE users_new (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('owner', 'cashier', 'accountant')),
    pin_hash TEXT NOT NULL,
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL
);
INSERT INTO users_new(id, name, role, pin_hash, active, created_at) SELECT id, name, role, pin_hash, active, created_at FROM users;
DROP TABLE users;
ALTER TABLE users_new RENAME TO users;
"#;

// The yearly discount budget (PRD §12): what the owner allows for discounts in each
// financial year, as an amount, a share of sales, or both. A year without its own row uses
// the latest earlier year's; a row of zeros means no budget that year.
const MIGRATION_012: &str = r#"
CREATE TABLE discount_budgets (
    year_start TEXT PRIMARY KEY,
    amount INTEGER NOT NULL DEFAULT 0 CHECK (amount >= 0),
    pct_bps INTEGER NOT NULL DEFAULT 0 CHECK (pct_bps BETWEEN 0 AND 10000),
    -- The marks, in percent of the budget, at which Home warns: '75,90,100'.
    warn_at TEXT NOT NULL DEFAULT '75,90,100',
    set_at TEXT NOT NULL,
    set_by INTEGER REFERENCES users(id)
);
"#;

/// Whole-shop and section counts (PRD §10.5): a count stays open, saved, until it is posted
/// or discarded, so a count that takes hours survives the app closing. Only items that were
/// counted have a line; the rest of the list is worked out from stock each time.
const MIGRATION_013: &str = r#"
CREATE TABLE stock_counts (
    id INTEGER PRIMARY KEY,
    scope TEXT NOT NULL CHECK (scope IN ('shop', 'section')),
    -- The section's name; '' with scope 'section' is the products with no section.
    section TEXT NOT NULL DEFAULT '',
    status TEXT NOT NULL DEFAULT 'counting' CHECK (status IN ('counting', 'posted', 'discarded')),
    started_at TEXT NOT NULL,
    started_by INTEGER REFERENCES users(id),
    finished_at TEXT,
    finished_by INTEGER REFERENCES users(id),
    adjustment_id INTEGER REFERENCES stock_adjustments(id)
);
-- One count open at a time.
CREATE UNIQUE INDEX stock_counts_one_open ON stock_counts(status) WHERE status = 'counting';

CREATE TABLE stock_count_lines (
    count_id INTEGER NOT NULL REFERENCES stock_counts(id),
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    -- The app's stock when the item was counted; if it has changed since, count it again.
    expected INTEGER NOT NULL,
    counted INTEGER NOT NULL CHECK (counted >= 0),
    counted_at TEXT NOT NULL,
    PRIMARY KEY (count_id, variant_id)
);
"#;

// Opening balances (PRD §16.3, §20.1): cash, bank, deposits, and loans on the day the shop
// started with the app, each saving a numbered voucher (OB/2026-27/0001) whose journal moves
// only the change against the Opening balance account. Older shops get the two new accounts.
const MIGRATION_014: &str = r#"
CREATE TABLE opening_vouchers (
    id INTEGER PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    date TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
INSERT INTO accounts(code, name, kind, is_system)
    SELECT '1400', 'Deposits paid', 'asset', 1
    WHERE EXISTS (SELECT 1 FROM accounts) AND NOT EXISTS (SELECT 1 FROM accounts WHERE code = '1400');
INSERT INTO accounts(code, name, kind, is_system)
    SELECT '2300', 'Loans taken', 'liability', 1
    WHERE EXISTS (SELECT 1 FROM accounts) AND NOT EXISTS (SELECT 1 FROM accounts WHERE code = '2300');
"#;

// A second backup folder (PRD §20.2), such as a pen drive or a synced folder: every backup
// is copied there and checked, and each copy is recorded with where it went.
const MIGRATION_015: &str = r#"
ALTER TABLE backups ADD COLUMN place TEXT NOT NULL DEFAULT 'main' CHECK (place IN ('main', 'second'));
"#;

// Returns depth (Returns PRD §10, §11): a return keeps the customer's reason, the item's
// condition, and who is responsible apart; held items can be cleaning, under repair,
// damaged, waiting for the vendor, or still to check, and every decision on them is a
// recorded move. Nothing points at held_stock, so it is rebuilt with the wider states.
const MIGRATION_016: &str = r#"
ALTER TABLE sales_returns ADD COLUMN condition TEXT NOT NULL DEFAULT '';
ALTER TABLE sales_returns ADD COLUMN responsibility TEXT NOT NULL DEFAULT '';

CREATE TABLE held_stock_new (
    id INTEGER PRIMARY KEY,
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    state TEXT NOT NULL CHECK (state IN ('inspection', 'cleaning', 'repair', 'damaged', 'vendor')),
    qty INTEGER NOT NULL,
    value INTEGER NOT NULL,
    return_id INTEGER REFERENCES sales_returns(id),
    at TEXT NOT NULL,
    user_id INTEGER REFERENCES users(id),
    resolved_at TEXT,
    resolution TEXT,
    -- The held row these pieces were split from when only some of them were moved.
    split_from INTEGER,
    note TEXT NOT NULL DEFAULT ''
);
INSERT INTO held_stock_new(id, variant_id, state, qty, value, return_id, at, user_id, resolved_at, resolution)
    SELECT id, variant_id, state, qty, value, return_id, at, user_id, resolved_at, resolution FROM held_stock;
DROP TABLE held_stock;
ALTER TABLE held_stock_new RENAME TO held_stock;

CREATE TABLE held_stock_moves (
    id INTEGER PRIMARY KEY,
    held_id INTEGER NOT NULL REFERENCES held_stock(id),
    at TEXT NOT NULL,
    user_id INTEGER REFERENCES users(id),
    -- 'move' between held states, 'to_stock', 'seconds', 'written_off', or 'vendor_claim'.
    action TEXT NOT NULL,
    from_state TEXT NOT NULL,
    to_state TEXT NOT NULL DEFAULT '',
    qty INTEGER NOT NULL,
    -- The held value of the pieces moved, and what went back into stock (seconds).
    value INTEGER NOT NULL,
    new_value INTEGER NOT NULL DEFAULT 0,
    note TEXT NOT NULL DEFAULT ''
);
CREATE INDEX held_stock_moves_held ON held_stock_moves(held_id);
"#;

// Vendor quality claims (Returns PRD §11.2): defective pieces held for the vendor, traced to
// the vendor bill they came on when known. A claim moves no money until the vendor answers:
// a debit note when they take it back, a replacement piece, or a refusal.
const MIGRATION_017: &str = r#"
CREATE TABLE vendor_claims (
    id INTEGER PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    vendor_id INTEGER NOT NULL REFERENCES vendors(id),
    -- The vendor bill the pieces came on, when known.
    bill_id INTEGER REFERENCES purchase_bills(id),
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    qty INTEGER NOT NULL CHECK (qty > 0),
    value INTEGER NOT NULL,
    held_id INTEGER NOT NULL REFERENCES held_stock(id),
    problem TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'debit_note', 'replaced', 'rejected')),
    opened_at TEXT NOT NULL,
    opened_by INTEGER REFERENCES users(id),
    resolved_at TEXT,
    resolved_by INTEGER REFERENCES users(id),
    resolution_note TEXT NOT NULL DEFAULT '',
    purchase_return_id INTEGER REFERENCES purchase_returns(id)
);
CREATE INDEX vendor_claims_vendor ON vendor_claims(vendor_id);
"#;

// After the return window a return is a defect or service claim (Returns PRD §5.3), kept as
// such; and returns without a bill (§6.3), when the owner allows them, are their own
// documents (NB/2026-27/0001): there is no bill to link a credit note to.
const MIGRATION_018: &str = r#"
ALTER TABLE sales_returns ADD COLUMN claim_kind TEXT NOT NULL DEFAULT '';

CREATE TABLE no_bill_returns (
    id INTEGER PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    date TEXT NOT NULL,
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    qty INTEGER NOT NULL CHECK (qty > 0),
    -- Credit for each piece: the lowest it sold at in the last 90 days, never above today's price.
    unit_value INTEGER NOT NULL,
    total INTEGER NOT NULL,
    cost INTEGER NOT NULL,
    destination TEXT NOT NULL,
    reason TEXT NOT NULL,
    condition TEXT NOT NULL DEFAULT '',
    -- Why the owner accepted it.
    note TEXT NOT NULL,
    customer_name TEXT NOT NULL DEFAULT '',
    customer_phone TEXT NOT NULL DEFAULT '',
    approved_by INTEGER NOT NULL REFERENCES users(id),
    client_key TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
"#;

// Category discount budgets (PRD §12, Discount PRD §9): optional budgets per category under
// the whole-shop one, per financial year, carried over like it. `category` is the list's
// key (lower case, single spaces); a row of zeros means none that year.
const MIGRATION_019: &str = r#"
CREATE TABLE category_budgets (
    year_start TEXT NOT NULL,
    category TEXT NOT NULL,
    amount INTEGER NOT NULL DEFAULT 0 CHECK (amount >= 0),
    pct_bps INTEGER NOT NULL DEFAULT 0 CHECK (pct_bps BETWEEN 0 AND 10000),
    set_at TEXT NOT NULL,
    set_by INTEGER REFERENCES users(id),
    PRIMARY KEY (year_start, category)
);
"#;

// Outcome records (PRD §24 "recommendation outcome data"; Discount PRD §9; Stock PRD §13):
// what the app knew when a line was discounted, and what What should I order? suggested
// against what went on the draft, so later reports can show how they turned out.
const MIGRATION_020: &str = r#"
CREATE TABLE discount_decisions (
    line_id INTEGER PRIMARY KEY REFERENCES sales_lines(id),
    invoice_id INTEGER NOT NULL REFERENCES sales_invoices(id),
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    -- One piece: the listed price, what it sold for, and the safe price (all GST included);
    -- the safe price is 0 when the cost was not known.
    listed INTEGER NOT NULL,
    sold_each INTEGER NOT NULL,
    safe_price INTEGER NOT NULL,
    below_safe INTEGER NOT NULL DEFAULT 0,
    approved_by INTEGER REFERENCES users(id),
    -- Stock just before the sale, days since it first came in (NULL when not known), and
    -- pieces sold in the 30 days before.
    stock_before INTEGER NOT NULL,
    age_days INTEGER,
    sold_30d INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX discount_decisions_invoice ON discount_decisions(invoice_id);

CREATE TABLE reorder_records (
    id INTEGER PRIMARY KEY,
    made_at TEXT NOT NULL,
    made_by INTEGER REFERENCES users(id),
    -- The vendor bill draft it went on (it may be deleted later, so no link is enforced).
    bill_id INTEGER NOT NULL,
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    suggested INTEGER NOT NULL,
    ordered INTEGER NOT NULL,
    on_hand INTEGER NOT NULL,
    sold_before INTEGER NOT NULL,
    lookback_days INTEGER NOT NULL,
    cover_days INTEGER NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    -- The last bill made before the order: later bills are "sold since".
    after_invoice INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX reorder_records_bill ON reorder_records(bill_id);
"#;

// Scheduled sales (Promotion PRD §5.1, §13–§15; PRD §24 promotion data foundations): a sale
// for every customer on chosen goods between two days. Each approved set of terms is a
// version that never changes; bill lines keep the sale, its version, and its part of the
// line's discount.
const MIGRATION_021: &str = r#"
CREATE TABLE sales_campaigns (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'approved' CHECK (status IN ('approved', 'paused', 'ended')),
    version INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
CREATE TABLE campaign_versions (
    campaign_id INTEGER NOT NULL REFERENCES sales_campaigns(id),
    version INTEGER NOT NULL,
    -- The sale's name as this version had it, for bills that used it.
    name TEXT NOT NULL,
    starts_on TEXT NOT NULL,
    ends_on TEXT NOT NULL,
    off_kind TEXT NOT NULL CHECK (off_kind IN ('percent', 'amount')),
    -- Basis points for percent; paise off each piece for amount.
    off_value INTEGER NOT NULL CHECK (off_value > 0),
    scope_kind TEXT NOT NULL CHECK (scope_kind IN ('all', 'section', 'category', 'brand')),
    -- The list's key (lower case, single spaces); empty for all goods.
    scope_value TEXT NOT NULL DEFAULT '',
    -- Whether a counter discount may be added on top.
    stack INTEGER NOT NULL DEFAULT 0,
    terms TEXT NOT NULL,
    approved_at TEXT NOT NULL,
    approved_by INTEGER REFERENCES users(id),
    PRIMARY KEY (campaign_id, version)
);
ALTER TABLE sales_lines ADD COLUMN campaign_id INTEGER;
ALTER TABLE sales_lines ADD COLUMN campaign_version INTEGER;
ALTER TABLE sales_lines ADD COLUMN campaign_discount INTEGER NOT NULL DEFAULT 0;
"#;

// Pieces that need a new tag (switch-over module §3): a size entered as already in the shop
// with no old tag, or whose old tag already belongs to another item. Printed from Home.
const MIGRATION_022: &str = r#"
CREATE TABLE tags_to_print (
    id INTEGER PRIMARY KEY,
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    -- Pieces, in milli-units like stock.
    qty INTEGER NOT NULL CHECK (qty > 0),
    reason TEXT NOT NULL,
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id),
    printed_at TEXT
);
CREATE INDEX tags_to_print_open ON tags_to_print(printed_at);
"#;

// The old program's bills, vendor bills, vendors, and tags (switch-over module §4), kept to
// look back on and apart from the books. The tables are the records file's own; when the
// records were brought in is kept beside them.
pub(crate) const MIGRATION_023: &str = r#"
CREATE TABLE old_vendors (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    gstin TEXT NOT NULL DEFAULT '',
    phone TEXT NOT NULL DEFAULT '',
    address TEXT NOT NULL DEFAULT ''
);
CREATE TABLE old_bills (
    id INTEGER PRIMARY KEY,
    -- The financial year of the old program's year file, e.g. 2025-26.
    fy TEXT NOT NULL,
    number TEXT NOT NULL,
    date TEXT NOT NULL,
    -- 24-hour HH:MM, as the old program recorded it.
    time TEXT NOT NULL DEFAULT '',
    customer TEXT NOT NULL DEFAULT '',
    pay_mode TEXT NOT NULL DEFAULT 'Cash',
    -- Paise: before discount, line discounts, round-off, what the bill came to, and the
    -- VAT or GST inside it where the old program recorded a rate.
    gross INTEGER NOT NULL,
    discount INTEGER NOT NULL,
    round_off INTEGER NOT NULL,
    total INTEGER NOT NULL,
    tax INTEGER NOT NULL,
    -- Milli-units, like stock.
    pieces INTEGER NOT NULL
);
CREATE INDEX old_bills_date ON old_bills(date);
CREATE INDEX old_bills_number ON old_bills(number);
CREATE TABLE old_bill_lines (
    bill_id INTEGER NOT NULL REFERENCES old_bills(id) ON DELETE CASCADE,
    line_no INTEGER NOT NULL,
    -- The item name as it was typed in the old program.
    item TEXT NOT NULL,
    -- The tag code that was scanned, when one was.
    tag TEXT NOT NULL DEFAULT '',
    qty INTEGER NOT NULL,
    rate INTEGER NOT NULL,
    discount INTEGER NOT NULL,
    amount INTEGER NOT NULL,
    tax_bps INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (bill_id, line_no)
);
CREATE TABLE old_purchases (
    id INTEGER PRIMARY KEY,
    fy TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('bill', 'return')),
    vendor_id INTEGER NOT NULL REFERENCES old_vendors(id),
    bill_no TEXT NOT NULL DEFAULT '',
    -- The vendor's bill date (the day it was entered when none was typed).
    bill_date TEXT NOT NULL,
    date TEXT NOT NULL,
    taxable INTEGER NOT NULL,
    tax INTEGER NOT NULL,
    total INTEGER NOT NULL
);
CREATE INDEX old_purchases_date ON old_purchases(bill_date);
CREATE TABLE old_tags (
    code TEXT PRIMARY KEY,
    item TEXT NOT NULL,
    size TEXT NOT NULL DEFAULT '',
    -- The selling price and MRP the tag was printed with.
    price INTEGER NOT NULL,
    mrp INTEGER NOT NULL
);
-- When the records were brought in, and what was counted and left out. Empty in a records file.
CREATE TABLE old_import (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    shop TEXT NOT NULL,
    source TEXT NOT NULL,
    converted_at TEXT NOT NULL,
    left_out TEXT NOT NULL DEFAULT '',
    imported_at TEXT NOT NULL,
    imported_by INTEGER REFERENCES users(id)
);
"#;

/// Credit limits (PRD §14): the most a customer may owe before a bill leaving more due
/// needs the owner. Paise; NULL is the shop's usual limit (a setting), if any.
const MIGRATION_024: &str = r#"
ALTER TABLE customers ADD COLUMN credit_limit INTEGER CHECK (credit_limit IS NULL OR credit_limit >= 0);
"#;

// Clearing old stock (Promotion PRD §5.7, §11.1–§11.2): a sale on chosen sizes and colours,
// each with its own share off, and a day to review how it is going. The versions table is
// rebuilt to allow the new scope (SQLite cannot change a CHECK in place); nothing points at
// it. Each item keeps its stock, value at cost, price, and days without a sale when the
// version was approved, so the sale can say how much old stock it cleared.
const MIGRATION_025: &str = r#"
CREATE TABLE campaign_versions_new (
    campaign_id INTEGER NOT NULL REFERENCES sales_campaigns(id),
    version INTEGER NOT NULL,
    name TEXT NOT NULL,
    starts_on TEXT NOT NULL,
    ends_on TEXT NOT NULL,
    off_kind TEXT NOT NULL CHECK (off_kind IN ('percent', 'amount')),
    -- Basis points for percent; paise off each piece for amount. For chosen items, the most
    -- any item has off.
    off_value INTEGER NOT NULL CHECK (off_value > 0),
    scope_kind TEXT NOT NULL CHECK (scope_kind IN ('all', 'section', 'category', 'brand', 'items')),
    scope_value TEXT NOT NULL DEFAULT '',
    stack INTEGER NOT NULL DEFAULT 0,
    terms TEXT NOT NULL,
    approved_at TEXT NOT NULL,
    approved_by INTEGER REFERENCES users(id),
    -- The day the owner means to look at how the sale is going; NULL for none.
    review_on TEXT,
    PRIMARY KEY (campaign_id, version)
);
INSERT INTO campaign_versions_new(campaign_id, version, name, starts_on, ends_on, off_kind, off_value, scope_kind, scope_value, stack, terms, approved_at, approved_by)
    SELECT campaign_id, version, name, starts_on, ends_on, off_kind, off_value, scope_kind, scope_value, stack, terms, approved_at, approved_by FROM campaign_versions;
DROP TABLE campaign_versions;
ALTER TABLE campaign_versions_new RENAME TO campaign_versions;
CREATE TABLE campaign_items (
    campaign_id INTEGER NOT NULL,
    version INTEGER NOT NULL,
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    off_bps INTEGER NOT NULL CHECK (off_bps BETWEEN 1 AND 9000),
    -- When the version was approved: stock (milli-units), its value at cost, the price, and
    -- the days since it last sold (or came in, when it never sold).
    qty INTEGER NOT NULL,
    value INTEGER NOT NULL,
    price INTEGER NOT NULL,
    days_unsold INTEGER NOT NULL,
    PRIMARY KEY (campaign_id, version, variant_id),
    FOREIGN KEY (campaign_id, version) REFERENCES campaign_versions(campaign_id, version)
);
-- The day the owner last looked at the sale and kept it as it was; a review day after it
-- asks again.
ALTER TABLE sales_campaigns ADD COLUMN reviewed_on TEXT;
"#;

// Vendor bill photos and PDFs (PRD §9.1, §9.3, §20.2): kept inside the shop database, so a
// backup stays one checked file that carries them and a restore brings them back with the
// bills. Photos are made smaller before they are kept; a file goes with its bill when a
// draft is deleted.
const MIGRATION_026: &str = r#"
CREATE TABLE purchase_bill_files (
    id INTEGER PRIMARY KEY,
    bill_id INTEGER NOT NULL REFERENCES purchase_bills(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('jpeg', 'png', 'pdf')),
    size_bytes INTEGER NOT NULL CHECK (size_bytes > 0),
    added_at TEXT NOT NULL,
    added_by INTEGER REFERENCES users(id),
    -- Last, so listing the files never reads them.
    bytes BLOB NOT NULL
);
CREATE INDEX purchase_bill_files_bill ON purchase_bill_files(bill_id);
"#;

// Products from lists (PRD §7.1, decided 2026-11-21): a product is a brand, an item (Vest,
// Pant, Saree), and a model or design, each from a list, and its name is made from them;
// sizes, colours, and every other detail are lists too. `detail_kinds` holds the details the
// owner adds for products (Fabric, Weave, Blouse piece, Sleeve), whose values live in
// `detail_values` like the others. Products saved before keep their name and have no item
// until it is picked in Edit details.
const MIGRATION_027: &str = r#"
ALTER TABLE products ADD COLUMN item TEXT NOT NULL DEFAULT '';
ALTER TABLE products ADD COLUMN model TEXT NOT NULL DEFAULT '';
CREATE TABLE detail_kinds (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    key TEXT NOT NULL UNIQUE,
    created_at TEXT NOT NULL
);
"#;

/// A selling price to set on each vendor bill line when the bill is added to stock (0 keeps
/// the price), the vendor's own code for the item as printed on their bill, and the codes
/// remembered for each vendor and size and colour (PRD §8.2, §9.3a).
const MIGRATION_028: &str = r#"
ALTER TABLE purchase_lines ADD COLUMN sell_price INTEGER NOT NULL DEFAULT 0;
ALTER TABLE purchase_lines ADD COLUMN vendor_code TEXT NOT NULL DEFAULT '';
CREATE TABLE vendor_item_codes (
    id INTEGER PRIMARY KEY,
    vendor_id INTEGER NOT NULL REFERENCES vendors(id),
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    code TEXT NOT NULL,
    key TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE(vendor_id, variant_id)
);
CREATE INDEX vendor_item_codes_key ON vendor_item_codes(vendor_id, key);
"#;

/// Whether a vendor bill line's pieces need the shop's own tag when the bill goes into stock
/// (B4): 1 when they already carry the brand's barcode and the owner asked for none.
const MIGRATION_029: &str = r#"
ALTER TABLE purchase_lines ADD COLUMN no_tags INTEGER NOT NULL DEFAULT 0;
"#;

/// Photos and PDFs of expense receipts (rent, electricity, transport), kept in the shop
/// database like vendor bill files so backups carry them (PRD §15, §20.2). An expense is its
/// payment row.
const MIGRATION_030: &str = r#"
CREATE TABLE expense_files (
    id INTEGER PRIMARY KEY,
    payment_id INTEGER NOT NULL REFERENCES payments(id),
    name TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('jpeg', 'png', 'pdf')),
    size_bytes INTEGER NOT NULL CHECK (size_bytes > 0),
    added_at TEXT NOT NULL,
    added_by INTEGER REFERENCES users(id),
    -- Last, so listing the files never reads them.
    bytes BLOB NOT NULL
);
CREATE INDEX expense_files_payment ON expense_files(payment_id);
"#;

/// Price lists (PRD §11.4, §12): a name and a share off the selling price, the customers on
/// each, and what each bill line got from one.
const MIGRATION_031: &str = r#"
CREATE TABLE price_lists (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    key TEXT NOT NULL UNIQUE,
    off_bps INTEGER NOT NULL CHECK (off_bps > 0 AND off_bps <= 5000),
    active INTEGER NOT NULL DEFAULT 1,
    created_at TEXT NOT NULL
);
ALTER TABLE customers ADD COLUMN price_list_id INTEGER REFERENCES price_lists(id);
ALTER TABLE sales_lines ADD COLUMN price_list_id INTEGER;
ALTER TABLE sales_lines ADD COLUMN price_list_discount INTEGER NOT NULL DEFAULT 0;
"#;

/// Multi-buy (Promotion PRD §5.2): a sale's share off goes on only when the bill has at
/// least this many of its pieces; 1 for every piece, as before.
const MIGRATION_032: &str = r#"
ALTER TABLE campaign_versions ADD COLUMN min_pieces INTEGER NOT NULL DEFAULT 1;
"#;

/// Buy X get Y free (Promotion PRD §5.2): a sale may give pieces free, so the versions table
/// is rebuilt to allow it (SQLite cannot change a CHECK in place; `campaign_items` points at
/// it, so foreign keys are off while it runs and checked after).
const MIGRATION_033: &str = r#"
CREATE TABLE campaign_versions_new (
    campaign_id INTEGER NOT NULL REFERENCES sales_campaigns(id),
    version INTEGER NOT NULL,
    name TEXT NOT NULL,
    starts_on TEXT NOT NULL,
    ends_on TEXT NOT NULL,
    off_kind TEXT NOT NULL CHECK (off_kind IN ('percent', 'amount', 'free')),
    -- Basis points for percent; paise off each piece for amount; pieces free in each group
    -- of min_pieces for free. For chosen items, the most any item has off.
    off_value INTEGER NOT NULL CHECK (off_value > 0),
    scope_kind TEXT NOT NULL CHECK (scope_kind IN ('all', 'section', 'category', 'brand', 'items')),
    scope_value TEXT NOT NULL DEFAULT '',
    stack INTEGER NOT NULL DEFAULT 0,
    terms TEXT NOT NULL,
    approved_at TEXT NOT NULL,
    approved_by INTEGER REFERENCES users(id),
    review_on TEXT,
    min_pieces INTEGER NOT NULL DEFAULT 1,
    PRIMARY KEY (campaign_id, version)
);
INSERT INTO campaign_versions_new(campaign_id, version, name, starts_on, ends_on, off_kind, off_value, scope_kind, scope_value, stack, terms, approved_at, approved_by, review_on, min_pieces)
    SELECT campaign_id, version, name, starts_on, ends_on, off_kind, off_value, scope_kind, scope_value, stack, terms, approved_at, approved_by, review_on, min_pieces FROM campaign_versions;
DROP TABLE campaign_versions;
ALTER TABLE campaign_versions_new RENAME TO campaign_versions;
"#;

/// Spend thresholds (Promotion PRD §5.2): a sale goes on only when the bill's pieces in it
/// come to at least this much (paise) at their listed prices; zero for any amount.
const MIGRATION_034: &str = r#"
ALTER TABLE campaign_versions ADD COLUMN min_spend INTEGER NOT NULL DEFAULT 0;
"#;

/// The owner's call on a sale that is over (Promotion PRD §17.2): run it again, change it,
/// or do not repeat it, with a note and the day.
const MIGRATION_035: &str = r#"
ALTER TABLE sales_campaigns ADD COLUMN verdict TEXT;
ALTER TABLE sales_campaigns ADD COLUMN verdict_note TEXT NOT NULL DEFAULT '';
ALTER TABLE sales_campaigns ADD COLUMN verdict_on TEXT;
"#;

/// Combos (Promotion PRD §5.3): a sale whose terms are two to four parts and one price for a
/// piece of each. The versions table is rebuilt to allow the new kind and scope (foreign keys
/// off while it runs, checked after), and each version keeps its parts.
// Section and category dropped; the item takes their place (PRD §7.1, 2026-11-21): a sale may
// be on an item (scope_kind 'item'), discount budgets are per item (old category rows are
// cleared, as they would never match an item), and the ready-made list values go
// (`details::drop_unused_starters`).
const MIGRATION_038: &str = r#"
CREATE TABLE campaign_versions_new (
    campaign_id INTEGER NOT NULL REFERENCES sales_campaigns(id),
    version INTEGER NOT NULL,
    name TEXT NOT NULL,
    starts_on TEXT NOT NULL,
    ends_on TEXT NOT NULL,
    off_kind TEXT NOT NULL CHECK (off_kind IN ('percent', 'amount', 'free', 'combo')),
    off_value INTEGER NOT NULL CHECK (off_value > 0),
    scope_kind TEXT NOT NULL CHECK (scope_kind IN ('all', 'item', 'section', 'category', 'brand', 'items', 'combo')),
    scope_value TEXT NOT NULL DEFAULT '',
    stack INTEGER NOT NULL DEFAULT 0,
    terms TEXT NOT NULL,
    approved_at TEXT NOT NULL,
    approved_by INTEGER REFERENCES users(id),
    review_on TEXT,
    min_pieces INTEGER NOT NULL DEFAULT 1,
    min_spend INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (campaign_id, version)
);
INSERT INTO campaign_versions_new(campaign_id, version, name, starts_on, ends_on, off_kind, off_value, scope_kind, scope_value, stack, terms, approved_at, approved_by, review_on, min_pieces, min_spend)
    SELECT campaign_id, version, name, starts_on, ends_on, off_kind, off_value, scope_kind, scope_value, stack, terms, approved_at, approved_by, review_on, min_pieces, min_spend FROM campaign_versions;
DROP TABLE campaign_versions;
ALTER TABLE campaign_versions_new RENAME TO campaign_versions;
DELETE FROM category_budgets;
"#;

// Blind drawer counts (Users and Access PRD §6.1): an employee types what is in the drawer
// without seeing what the app expects; the expected cash at that moment is kept beside it for
// the owner's day closing and the By person report.
const MIGRATION_047: &str = r#"
CREATE TABLE drawer_counts (
    id INTEGER PRIMARY KEY,
    date TEXT NOT NULL,
    at TEXT NOT NULL,
    user_id INTEGER NOT NULL REFERENCES users(id),
    counted INTEGER NOT NULL CHECK (counted >= 0),
    expected INTEGER NOT NULL,
    note TEXT NOT NULL DEFAULT ''
);
CREATE INDEX drawer_counts_date ON drawer_counts(date);
"#;

// A vendor's terms beyond credit days (Stock and Vendor Intelligence PRD §4.3): how many days
// their goods take to arrive and the smallest order they take; 0 means not noted yet.
const MIGRATION_048: &str = r#"
ALTER TABLE vendors ADD COLUMN lead_days INTEGER NOT NULL DEFAULT 0;
ALTER TABLE vendors ADD COLUMN min_order INTEGER NOT NULL DEFAULT 0;
"#;

// Each owner's recovery code (Users and Access PRD §15 Q7): kept only as a hash, made at setup
// or by the owner, used once to choose a new PIN from the sign-in screen.
// Letter sizes in capitals (the user, 2026-11-24): the step itself is details::capital_sizes.
const MIGRATION_051: &str = "SELECT 1;";

/// Names written one way (the user, 2026-11-26): the steps are details::tidy_casing and
/// parties::tidy_names.
const MIGRATION_058: &str = "SELECT 1;";

/// Pieces on a stitching job (the user's dad, 2026-11-26): two pants with the same
/// measurements are one job of 2 pieces. The charge and the cutter's and karigar's costs
/// are per piece; old jobs are 1 piece.
const MIGRATION_059: &str = "ALTER TABLE tailoring_jobs ADD COLUMN pieces INTEGER NOT NULL DEFAULT 1 CHECK (pieces >= 1);";

/// The bills with money still due, for today's reminders: a few among all the shop's bills,
/// which were read each time Home opened (2026-11-28, a made-up busy year: 129 ms on the
/// first Home, more each year). Index only: no record changes.
const MIGRATION_062: &str = "
CREATE INDEX IF NOT EXISTS sales_invoices_due ON sales_invoices(customer_id) WHERE due > 0;
";

/// Finding the rows that belong to one document (2026-11-28, measured on a made-up year of
/// 20,000 bills): one journal's lines, a document's payments, a vendor bill's or a return's
/// lines, and an item's vendor bills were found by reading the whole table each time, so the
/// day book for one day took 0.4 s and kept growing with the shop's history. Indexes only:
/// no record changes.
const MIGRATION_061: &str = "
CREATE INDEX IF NOT EXISTS journal_lines_journal ON journal_lines(journal_id);
CREATE INDEX IF NOT EXISTS payments_doc ON payments(doc_type, doc_id);
CREATE INDEX IF NOT EXISTS purchase_lines_bill ON purchase_lines(bill_id);
CREATE INDEX IF NOT EXISTS purchase_lines_variant ON purchase_lines(variant_id);
CREATE INDEX IF NOT EXISTS sales_return_lines_return ON sales_return_lines(return_id);
CREATE INDEX IF NOT EXISTS purchase_return_lines_return ON purchase_return_lines(return_id);
";

/// Exchange credit kept with its credit note (the owner, 2026-11-26: the ₹575 credit was lost
/// on the new bill). Each exchange credit note (CN/…) or return without a bill (NB/…) is a
/// credit with what is left of it, whose customer it is, and the bills it was used on; it can
/// be undone while none of it is used. Bills edited by the owner keep their number: the old
/// version is kept, cancelled, renamed "(edit n)", and points at the new one.
const MIGRATION_060: &str = r#"
CREATE TABLE store_credits (
    id INTEGER PRIMARY KEY,
    source TEXT NOT NULL CHECK (source IN ('return', 'no_bill')),
    source_id INTEGER NOT NULL,
    number TEXT NOT NULL,
    date TEXT NOT NULL,
    amount INTEGER NOT NULL CHECK (amount >= 0),
    used INTEGER NOT NULL DEFAULT 0,
    customer_id INTEGER REFERENCES customers(id),
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'used', 'undone')),
    created_at TEXT NOT NULL,
    undone_at TEXT,
    undone_by INTEGER REFERENCES users(id)
);
CREATE INDEX store_credits_open ON store_credits(status, customer_id);
CREATE TABLE store_credit_uses (
    id INTEGER PRIMARY KEY,
    credit_id INTEGER NOT NULL REFERENCES store_credits(id),
    invoice_id INTEGER REFERENCES sales_invoices(id),
    amount INTEGER NOT NULL,
    at TEXT NOT NULL
);
CREATE INDEX store_credit_uses_invoice ON store_credit_uses(invoice_id);
ALTER TABLE sales_returns ADD COLUMN undone_at TEXT;
ALTER TABLE sales_invoices ADD COLUMN edited_into INTEGER REFERENCES sales_invoices(id);
ALTER TABLE sales_invoices ADD COLUMN edit_of INTEGER REFERENCES sales_invoices(id);
"#;

/// Tailoring cash below zero (1.0.8 handed a UPI advance back in cash from an empty tailoring
/// cash): the step is tailoring_money::repair_short_cash.
const MIGRATION_057: &str = "SELECT 1;";

/// Tailoring kept apart from the shop (Tailoring module §9): stitching cash has its own
/// account, so the shop drawer count never expects it.
const MIGRATION_056: &str = "
INSERT INTO accounts(code, name, kind, is_system)
    SELECT '1005', 'Tailoring cash', 'asset', 1
    WHERE EXISTS (SELECT 1 FROM accounts) AND NOT EXISTS (SELECT 1 FROM accounts WHERE code = '1005');
INSERT INTO accounts(code, name, kind, is_system)
    SELECT '1006', 'Tailoring money in the shop''s account', 'asset', 1
    WHERE EXISTS (SELECT 1 FROM accounts) AND NOT EXISTS (SELECT 1 FROM accounts WHERE code = '1006');
INSERT INTO accounts(code, name, kind, is_system)
    SELECT '2210', 'Money held for tailoring', 'liability', 1
    WHERE EXISTS (SELECT 1 FROM accounts) AND NOT EXISTS (SELECT 1 FROM accounts WHERE code = '2210');
-- Each entry belongs to one book: the shop's, or the tailoring business's (its own CA).
-- Entries made before this stay in the shop's book, as they were.
ALTER TABLE journals ADD COLUMN book TEXT NOT NULL DEFAULT 'shop';
ALTER TABLE journal_lines ADD COLUMN book TEXT NOT NULL DEFAULT 'shop';
CREATE INDEX journal_lines_book ON journal_lines(book, account_code);
-- A stitching bill made in the tailoring book: its own name, no GST, never in the shop's GST.
ALTER TABLE sales_invoices ADD COLUMN tailoring_book INTEGER NOT NULL DEFAULT 0;
CREATE TABLE tailoring_cash_moves (
    id INTEGER PRIMARY KEY,
    date TEXT NOT NULL,
    how TEXT NOT NULL,
    amount INTEGER NOT NULL CHECK (amount > 0),
    note TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
";

/// The 1% a composition shop pays each quarter (CMP-08), one payment per quarter, and the
/// expense account it is booked to.
const MIGRATION_055: &str = "
INSERT INTO accounts(code, name, kind, is_system)
    SELECT '5300', 'GST paid under Composition', 'expense', 1
    WHERE EXISTS (SELECT 1 FROM accounts) AND NOT EXISTS (SELECT 1 FROM accounts WHERE code = '5300');
CREATE TABLE composition_payments (
    id INTEGER PRIMARY KEY,
    quarter_from TEXT NOT NULL UNIQUE,
    quarter_to TEXT NOT NULL,
    turnover INTEGER NOT NULL,
    cgst INTEGER NOT NULL,
    sgst INTEGER NOT NULL,
    paid_on TEXT NOT NULL,
    mode TEXT NOT NULL,
    reference TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
";

/// The shop's GST scheme (GST Composition module): Regular, Composition, or not registered,
/// kept on each bill too so a later change of scheme never changes a bill already made.
const MIGRATION_054: &str = "
ALTER TABLE company ADD COLUMN gst_scheme TEXT NOT NULL DEFAULT 'regular';
UPDATE company SET gst_scheme = CASE WHEN gst_registered = 1 THEN 'regular' ELSE 'none' END;
ALTER TABLE sales_invoices ADD COLUMN gst_scheme TEXT NOT NULL DEFAULT 'regular';
UPDATE sales_invoices SET gst_scheme = COALESCE((SELECT gst_scheme FROM company WHERE id = 1), 'regular');
";

/// A person taken off the list (the user, 2026-11-26): kept only so their name stays on what
/// they did; never shown in Settings and never signs in.
const MIGRATION_053: &str = "ALTER TABLE users ADD COLUMN removed INTEGER NOT NULL DEFAULT 0;";

/// Brand barcodes on each piece (PRD §7.3a): a vendor bill line's barcode slots, one per
/// piece, kept with the draft; slots left empty are not stored.
const MIGRATION_052: &str = "
CREATE TABLE purchase_line_barcodes (
    bill_id INTEGER NOT NULL REFERENCES purchase_bills(id) ON DELETE CASCADE,
    line_no INTEGER NOT NULL,
    slot INTEGER NOT NULL,
    code TEXT NOT NULL,
    PRIMARY KEY (bill_id, line_no, slot)
);
";

// The shop decides its products' shape (PRD §7.1a): each item says how it is sold and its
// usual HSN, and a product may have a sub-item, a kind of its item (Formal for Shirt), whose
// list belongs to the item (`detail_values.detail` = 'subitem:<item>').
const MIGRATION_050: &str = r#"
CREATE TABLE item_settings (
    key TEXT PRIMARY KEY,
    sold_as TEXT NOT NULL DEFAULT 'sizes' CHECK (sold_as IN ('sizes', 'pieces', 'metres')),
    hsn TEXT NOT NULL DEFAULT ''
);
ALTER TABLE products ADD COLUMN sub_item TEXT NOT NULL DEFAULT '';
"#;

const MIGRATION_049: &str = r#"
ALTER TABLE users ADD COLUMN recovery_hash TEXT NOT NULL DEFAULT '';
ALTER TABLE users ADD COLUMN recovery_at TEXT;
"#;

// Lines removed before finishing (Users and Access PRD §11): pieces taken off a bill before it
// was made, with who and when, for the By person report.
const MIGRATION_046: &str = r#"
CREATE TABLE bill_lines_removed (
    id INTEGER PRIMARY KEY,
    at TEXT NOT NULL,
    date TEXT NOT NULL,
    user_id INTEGER NOT NULL REFERENCES users(id),
    variant_id INTEGER REFERENCES variants(id),
    description TEXT NOT NULL,
    qty INTEGER NOT NULL CHECK (qty > 0),
    value INTEGER NOT NULL
);
CREATE INDEX bill_lines_removed_date ON bill_lines_removed(date);
"#;

// Allowances (Users and Access PRD §6): what the owner lets each employee do beyond billing.
// A person with no row has the Counter staff starting point. Cashiers already in the shop keep
// stitching orders, which they could take before. The drawer count and small expenses are kept
// here from the start; the screens that use them come with them.
const MIGRATION_045: &str = r#"
CREATE TABLE user_allowances (
    user_id INTEGER PRIMARY KEY REFERENCES users(id),
    discount_bps INTEGER NOT NULL DEFAULT 0 CHECK (discount_bps BETWEEN 0 AND 10000),
    collect_dues INTEGER NOT NULL DEFAULT 1,
    stitching INTEGER NOT NULL DEFAULT 0,
    add_products INTEGER NOT NULL DEFAULT 0,
    print_tags INTEGER NOT NULL DEFAULT 0,
    all_bills_today INTEGER NOT NULL DEFAULT 0,
    own_total INTEGER NOT NULL DEFAULT 1,
    count_drawer INTEGER NOT NULL DEFAULT 0,
    expense_limit INTEGER NOT NULL DEFAULT 0 CHECK (expense_limit >= 0)
);
INSERT INTO user_allowances(user_id, stitching) SELECT id, 1 FROM users WHERE role = 'cashier';
"#;

// Auto-lock (Users and Access PRD §8): a held bill keeps whose it was, and whether the app held
// it when it locked (given back to that person when they sign in again).
const MIGRATION_044: &str = r#"
ALTER TABLE held_bills ADD COLUMN user_id INTEGER REFERENCES users(id);
ALTER TABLE held_bills ADD COLUMN at_lock INTEGER NOT NULL DEFAULT 0;
"#;

// Users and access 4a (Users and Access PRD §8, §10): a person given a PIN by the owner chooses
// their own at the next sign-in, and the last sign-in is kept. Switching someone off uses the
// existing `active` flag; nobody is deleted.
const MIGRATION_043: &str = r#"
ALTER TABLE users ADD COLUMN must_change_pin INTEGER NOT NULL DEFAULT 0;
ALTER TABLE users ADD COLUMN last_sign_in TEXT;
"#;

// The year's sales (Promotion PRD §11.3): a planned budget on each sale's version, sale
// templates kept apart from sales (terms only, never prices or costs), and the owner's
// festival days for the calendar.
const MIGRATION_042: &str = r#"
ALTER TABLE campaign_versions ADD COLUMN budget INTEGER NOT NULL DEFAULT 0;
CREATE TABLE sale_templates (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    key TEXT NOT NULL UNIQUE,
    off_kind TEXT NOT NULL CHECK (off_kind IN ('percent', 'amount', 'free')),
    off_value INTEGER NOT NULL CHECK (off_value > 0),
    scope_kind TEXT NOT NULL CHECK (scope_kind IN ('all', 'item', 'brand')),
    scope_value TEXT NOT NULL DEFAULT '',
    stack INTEGER NOT NULL DEFAULT 0,
    min_pieces INTEGER NOT NULL DEFAULT 1,
    min_spend INTEGER NOT NULL DEFAULT 0,
    -- How many days it runs, and the review that many days after its first day (NULL for none).
    days INTEGER NOT NULL CHECK (days >= 1),
    review_after INTEGER,
    vendor_id INTEGER REFERENCES vendors(id),
    vendor_share_bps INTEGER NOT NULL DEFAULT 0,
    vendor_cap INTEGER NOT NULL DEFAULT 0,
    budget INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
CREATE TABLE festival_days (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    day TEXT NOT NULL,
    -- Falls on the same date every year (an anniversary); festivals that move are added per year.
    every_year INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
"#;

// Clearance planned ahead (Promotion PRD §5.7, §8, §11.2): a clearance sale's version may go
// deeper from a later day (each item's share then is worked out when it is approved), and the
// owner may stop reordering a product (What should I order? leaves it out).
const MIGRATION_041: &str = r#"
ALTER TABLE products ADD COLUMN stop_reorder INTEGER NOT NULL DEFAULT 0;
ALTER TABLE campaign_versions ADD COLUMN step_on TEXT;
ALTER TABLE campaign_versions ADD COLUMN step_most_bps INTEGER NOT NULL DEFAULT 0;
ALTER TABLE campaign_items ADD COLUMN step_off_bps INTEGER NOT NULL DEFAULT 0;
"#;

// Vendor-funded sales (Promotion PRD §6, §9): a sale's version may name a vendor who pays a
// share of the sale's discount, up to an amount; what the shop claims from them is taken off
// what it owes them, into "Vendor support for sales".
const MIGRATION_040: &str = r#"
ALTER TABLE campaign_versions ADD COLUMN vendor_id INTEGER REFERENCES vendors(id);
ALTER TABLE campaign_versions ADD COLUMN vendor_share_bps INTEGER NOT NULL DEFAULT 0;
ALTER TABLE campaign_versions ADD COLUMN vendor_cap INTEGER NOT NULL DEFAULT 0;
INSERT INTO accounts(code, name, kind, is_system)
    SELECT '4020', 'Vendor support for sales', 'income', 1
    WHERE EXISTS (SELECT 1 FROM accounts) AND NOT EXISTS (SELECT 1 FROM accounts WHERE code = '4020');
CREATE TABLE sale_funding_claims (
    id INTEGER PRIMARY KEY,
    number TEXT NOT NULL UNIQUE,
    campaign_id INTEGER NOT NULL REFERENCES sales_campaigns(id),
    vendor_id INTEGER NOT NULL REFERENCES vendors(id),
    date TEXT NOT NULL,
    amount INTEGER NOT NULL CHECK (amount > 0),
    note TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
"#;

// Curated sets and the combination matrix (Promotion PRD §5.5, §7.2): a combo's part may be
// chosen sizes and colours of one product, a combo keeps the owner's notes, and the owner
// keeps a list of items that go together. Nothing points at `campaign_parts`, so it is
// rebuilt with foreign keys on.
const MIGRATION_039: &str = r#"
CREATE TABLE campaign_parts_new (
    campaign_id INTEGER NOT NULL,
    version INTEGER NOT NULL,
    part_no INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('item', 'category', 'brand', 'section', 'pieces')),
    -- As the shop's list spells it; the product's name for chosen pieces.
    name TEXT NOT NULL,
    PRIMARY KEY (campaign_id, version, part_no),
    FOREIGN KEY (campaign_id, version) REFERENCES campaign_versions(campaign_id, version)
);
INSERT INTO campaign_parts_new(campaign_id, version, part_no, kind, name) SELECT campaign_id, version, part_no, kind, name FROM campaign_parts;
DROP TABLE campaign_parts;
ALTER TABLE campaign_parts_new RENAME TO campaign_parts;
CREATE TABLE campaign_part_pieces (
    campaign_id INTEGER NOT NULL,
    version INTEGER NOT NULL,
    part_no INTEGER NOT NULL,
    variant_id INTEGER NOT NULL REFERENCES variants(id),
    PRIMARY KEY (campaign_id, version, part_no, variant_id),
    FOREIGN KEY (campaign_id, version, part_no) REFERENCES campaign_parts(campaign_id, version, part_no)
);
ALTER TABLE campaign_versions ADD COLUMN note TEXT NOT NULL DEFAULT '';
CREATE TABLE item_pairs (
    id INTEGER PRIMARY KEY,
    -- The items as the Item list spells them.
    lead TEXT NOT NULL,
    companion TEXT NOT NULL,
    note TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    created_by INTEGER REFERENCES users(id)
);
"#;

// Models belong to a brand (PRD §7.1): each brand's models are a list of their own
// (`detail_values.detail` = 'model:<brand>'), filled by `details::models_by_brand`.
const MIGRATION_037: &str = r#"
CREATE INDEX IF NOT EXISTS detail_values_detail ON detail_values(detail);
"#;

const MIGRATION_036: &str = r#"
CREATE TABLE campaign_versions_new (
    campaign_id INTEGER NOT NULL REFERENCES sales_campaigns(id),
    version INTEGER NOT NULL,
    name TEXT NOT NULL,
    starts_on TEXT NOT NULL,
    ends_on TEXT NOT NULL,
    off_kind TEXT NOT NULL CHECK (off_kind IN ('percent', 'amount', 'free', 'combo')),
    -- Basis points for percent; paise off each piece for amount; pieces free in each group
    -- of min_pieces for free; the price of one of each part for combo.
    off_value INTEGER NOT NULL CHECK (off_value > 0),
    scope_kind TEXT NOT NULL CHECK (scope_kind IN ('all', 'section', 'category', 'brand', 'items', 'combo')),
    scope_value TEXT NOT NULL DEFAULT '',
    stack INTEGER NOT NULL DEFAULT 0,
    terms TEXT NOT NULL,
    approved_at TEXT NOT NULL,
    approved_by INTEGER REFERENCES users(id),
    review_on TEXT,
    min_pieces INTEGER NOT NULL DEFAULT 1,
    min_spend INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (campaign_id, version)
);
INSERT INTO campaign_versions_new(campaign_id, version, name, starts_on, ends_on, off_kind, off_value, scope_kind, scope_value, stack, terms, approved_at, approved_by, review_on, min_pieces, min_spend)
    SELECT campaign_id, version, name, starts_on, ends_on, off_kind, off_value, scope_kind, scope_value, stack, terms, approved_at, approved_by, review_on, min_pieces, min_spend FROM campaign_versions;
DROP TABLE campaign_versions;
ALTER TABLE campaign_versions_new RENAME TO campaign_versions;
CREATE TABLE campaign_parts (
    campaign_id INTEGER NOT NULL,
    version INTEGER NOT NULL,
    part_no INTEGER NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('item', 'category', 'brand', 'section')),
    -- As the shop's list spells it.
    name TEXT NOT NULL,
    PRIMARY KEY (campaign_id, version, part_no),
    FOREIGN KEY (campaign_id, version) REFERENCES campaign_versions(campaign_id, version)
);
"#;

/// Models, sizes, and colours in capitals (the user's dad, 2026-11-29: "model ID should always
/// be caps… sizes strictly caps… colour caps"): the step itself is details::tidy_casing, with
/// details::spelling's new rule. Bills already made keep the names they were made with.
const MIGRATION_063: &str = "SELECT 1;";

/// A discount on the whole vendor bill, before GST (the user, 2026-12-06): as typed, a
/// percentage or rupees, and what it came to. Each line's taxable value is already after its
/// share, so stock costs and the books follow without anything else.
const MIGRATION_065: &str = r#"
ALTER TABLE purchase_bills ADD COLUMN bill_discount_bps INTEGER NOT NULL DEFAULT 0;
ALTER TABLE purchase_bills ADD COLUMN bill_discount_amount INTEGER NOT NULL DEFAULT 0;
ALTER TABLE purchase_bills ADD COLUMN bill_discount INTEGER NOT NULL DEFAULT 0;
"#;

/// Older and newer pieces at different prices (the user, 2026-12-06: "old ones sell at the
/// old price, new ones at the new price"). When a vendor bill changes a size's price while
/// older pieces of it are in the shop, the new pieces get a row of their own; the older rows
/// point at the size's current row and sell until their pieces are gone.
/// When each size's selling price began, so Edit product can say "Price now, since 6 Dec" and
/// "Older price, since 12 Jun" (the user, 2026-12-06). Empty means since the size was made.
/// Sizes whose price was changed before take the time of their last price change.
/// Barcode generator (PRD §7.3b): the labels printed there, to print again. Not items: no
/// stock, bill, or book points at them.
const MIGRATION_068: &str = r#"
CREATE TABLE custom_labels (
    id INTEGER PRIMARY KEY,
    barcode INTEGER NOT NULL DEFAULT 0,
    code TEXT NOT NULL,
    show_code INTEGER NOT NULL DEFAULT 1,
    top_line TEXT NOT NULL DEFAULT '',
    brand TEXT NOT NULL DEFAULT '',
    item TEXT NOT NULL DEFAULT '',
    sub_item TEXT NOT NULL DEFAULT '',
    model TEXT NOT NULL DEFAULT '',
    size TEXT NOT NULL DEFAULT '',
    colour TEXT NOT NULL DEFAULT '',
    other TEXT NOT NULL DEFAULT '',
    price TEXT NOT NULL DEFAULT '',
    mrp TEXT NOT NULL DEFAULT '',
    copies INTEGER NOT NULL DEFAULT 0,
    printed_at TEXT NOT NULL,
    -- Rises with every print, so the list is newest first within the same second too.
    turn INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX custom_labels_code ON custom_labels(code);
"#;

const MIGRATION_067: &str = r#"
ALTER TABLE variants ADD COLUMN price_since TEXT;
UPDATE variants SET price_since = x.at
FROM (SELECT entity_id, MAX(at) AS at FROM audit_events WHERE action = 'variant.price' AND entity = 'variant' GROUP BY entity_id) AS x
WHERE x.entity_id = variants.id;
"#;

const MIGRATION_066: &str = r#"
ALTER TABLE variants ADD COLUMN newer_id INTEGER REFERENCES variants(id);
CREATE INDEX variants_newer ON variants(newer_id);
"#;

/// Each vendor bill line's tags are chosen on purpose (the owner, 2026-11-29). Lines of drafts
/// not yet in stock that had our tag only by default ask again.
const MIGRATION_064: &str = r#"
ALTER TABLE purchase_lines ADD COLUMN undecided INTEGER NOT NULL DEFAULT 0;
UPDATE purchase_lines SET undecided = 1 WHERE no_tags = 0 AND bill_id IN (SELECT id FROM purchase_bills WHERE status = 'draft');
"#;

// Cloud backup (PRD §20.2, §24 Phase 5 B1): a locked copy of each backup in a OneDrive or
// Google Drive folder is recorded as its own place. SQLite cannot change a CHECK in place, so
// the table is made again with the same rows; nothing points at it.
const MIGRATION_069: &str = r#"
CREATE TABLE backups_new (
    id INTEGER PRIMARY KEY,
    at TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('first', 'manual', 'automatic')),
    path TEXT NOT NULL,
    size_bytes INTEGER NOT NULL DEFAULT 0,
    verified INTEGER NOT NULL DEFAULT 0,
    error TEXT NOT NULL DEFAULT '',
    place TEXT NOT NULL DEFAULT 'main' CHECK (place IN ('main', 'second', 'cloud'))
);
INSERT INTO backups_new (id, at, kind, path, size_bytes, verified, error, place)
    SELECT id, at, kind, path, size_bytes, verified, error, place FROM backups;
DROP TABLE backups;
ALTER TABLE backups_new RENAME TO backups;
"#;

const MIGRATION_070: &str = r#"
CREATE TABLE paired_phones (
    owner_id INTEGER PRIMARY KEY REFERENCES users(id),
    device TEXT NOT NULL,
    key_id TEXT NOT NULL UNIQUE,
    port INTEGER NOT NULL CHECK (port BETWEEN 1 AND 65535)
);
"#;

const MIGRATION_071: &str = r#"
CREATE TABLE phone_decisions (
    event_id INTEGER PRIMARY KEY REFERENCES audit_events(id),
    owner_id INTEGER NOT NULL REFERENCES users(id),
    cashier TEXT NOT NULL,
    customer TEXT NOT NULL,
    total INTEGER NOT NULL,
    reason TEXT NOT NULL,
    receipt TEXT NOT NULL,
    invoice_number TEXT
);
CREATE INDEX phone_decisions_by_owner ON phone_decisions(owner_id, event_id DESC);
"#;

/// A payment on what was left on one bill names that bill; one on the customer's account
/// names none and clears the oldest bills first, as every payment before this did.
const MIGRATION_072: &str = r#"
ALTER TABLE payments ADD COLUMN bill_id INTEGER REFERENCES sales_invoices(id);
CREATE INDEX payments_bill ON payments(bill_id) WHERE bill_id IS NOT NULL;
"#;
