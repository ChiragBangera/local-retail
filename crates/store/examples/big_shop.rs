//! A big made-up shop for measuring speed (2026-11-28): about a busy year of a garment shop
//! (bills, customers, vendor bills with their tags waiting to print),
//! made through the same commands the screens use, so the books balance and the stock
//! matches. Nothing in it is real.
//!
//!   cargo run --release -p retail_store --example big_shop -- <out.sqlite3> [bills]
//!
//! Then open it without touching the shop's data, for example:
//!   LR_TIMING=1 ./target/release/local-retail --data <out.sqlite3> --snapshot products out.png
//! (owner PIN 2580).

use std::time::Instant;

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::Store;
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::details::Detail;
use retail_store::parties::VendorInput;
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, new_client_key};
use retail_store::setup::CompanySetup;

/// A small fixed random sequence, so every run makes the same shop.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const BRANDS: [&str; 24] = [
    "Aarav", "Bindu", "Chitra", "Daksh", "Ekta", "Falguni", "Gauri", "Hari", "Indu", "Jaya", "Kiran", "Lata", "Madhu", "Neel", "Ojas", "Prema", "Raga", "Sona", "Tara", "Uma", "Vani", "Yash", "Zoya", "Kaveri",
];
const ITEMS: [&str; 20] = ["Shirt", "Pant", "Kurti", "Saree", "T-shirt", "Vest", "Brief", "Nighty", "Leggings", "Churidar", "Dhoti", "Lungi", "Frock", "Jeans", "Shorts", "Jacket", "Dupatta", "Blouse", "Skirt", "Track pant"];
const SIZES: [&str; 6] = ["S", "M", "L", "XL", "XXL", "Free"];
const COLOURS: [&str; 10] = ["Black", "White", "Red", "Blue", "Green", "Yellow", "Pink", "Grey", "Maroon", "Teal"];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let out = args.next().ok_or("usage: big_shop <out.sqlite3> [bills]")?;
    let bills: usize = args.next().and_then(|b| b.parse().ok()).unwrap_or(20_000);
    let products = (bills / 6).max(50);
    for ext in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{out}{ext}"));
    }
    let started = Instant::now();
    let mut s = Store::open(std::path::Path::new(&out))?;
    // Made-up data: no need to wait for the disk after every bill while making it.
    s.conn().execute_batch("PRAGMA synchronous = OFF;")?;
    let owner = s.create_company(&CompanySetup {
        name: "Big Test Garments".into(),
        gst_registered: true,
        composition: true,
        gstin: "29AAAAA0000A1ZY".into(),
        state_code: "29".into(),
        owner_name: "Owner".into(),
        owner_pin: "2580".into(),
        invoice_prefix: "INV".into(),
        ..Default::default()
    })?;
    s.make_recovery_code(&owner)?;
    for b in BRANDS {
        s.add_detail_value(&owner, Detail::Brand, b)?;
    }
    for i in ITEMS {
        s.add_detail_value(&owner, Detail::Item, i)?;
    }
    for z in SIZES {
        s.add_detail_value(&owner, Detail::Size, z)?;
    }
    for c in COLOURS {
        s.add_detail_value(&owner, Detail::Colour, c)?;
    }

    let mut dice = Dice(0x5eed_1234_abcd_9876);
    let mut variants: Vec<(i64, i64)> = Vec::new();
    for n in 0..products {
        let brand = BRANDS[dice.below(BRANDS.len())];
        let item = ITEMS[dice.below(ITEMS.len())];
        let model = format!("{}{}", &brand[..2].to_uppercase(), 1000 + n);
        s.add_detail_value(&owner, Detail::Model(brand.into()), &model)?;
        let price = 199 + 50 * dice.below(60) as i64;
        let first_size = dice.below(3);
        let sizes = &SIZES[first_size..first_size + 2 + dice.below(3)];
        let colour_count = 1 + dice.below(2);
        let first_colour = dice.below(COLOURS.len() - colour_count);
        let colours = &COLOURS[first_colour..first_colour + colour_count];
        let mut vs = Vec::new();
        for c in colours {
            for z in sizes {
                vs.push(VariantInput { size: z.to_string(), color: c.to_string(), mrp: Paise::from_rupees(price), price: Paise::from_rupees(price), ..Default::default() });
            }
        }
        let pid = s.create_product(
            &owner,
            &ProductInput { item: item.into(), brand: brand.into(), model, kind: ProductKind::Garment, hsn: "620520".into(), unit: "PCS".into(), reorder_level: 2, variants: vs, ..Default::default() },
        )?;
        for v in s.product_variants(pid)? {
            s.post_opening_stock(&owner, v.variant_id, Qty::units(40), Paise::from_rupees(price * 6 / 10))?;
            variants.push((v.variant_id, Paise::from_rupees(price).0));
        }
    }
    eprintln!("{} products, {} sizes and colours in {:.1} s", products, variants.len(), started.elapsed().as_secs_f64());

    let customers: Vec<CartCustomer> = (0..bills / 25).map(|i| CartCustomer { name: format!("Customer {i}"), phone: format!("98450{:05}", i), ..Default::default() }).collect();
    let mut made = 0;
    for n in 0..bills {
        let mut lines = Vec::new();
        for _ in 0..1 + dice.below(4) {
            // Some items sell far more than others.
            let pick = if dice.below(3) == 0 { dice.below(variants.len()) } else { dice.below(variants.len() / 5 + 1) };
            let (vid, price) = variants[pick];
            let v = s.variant(vid)?;
            let discount = match dice.below(6) {
                0 => CartDiscount::Percent(1_000),
                1 => CartDiscount::Percent(500),
                _ => CartDiscount::None,
            };
            lines.push(CartLine { variant_id: Some(vid), description: v.display_name(), hsn: v.hsn, is_service: false, unit_price: price, qty: Qty::ONE.0, discount, rate_override_bps: None });
        }
        let customer = (dice.below(3) == 0).then(|| customers[dice.below(customers.len())].clone());
        let cart = Cart { lines, customer, discount_reason: "Regular".into(), ..Default::default() };
        let total: i64 = s.preview_sale(&cart).map(|p| p.totals.grand_total.0).unwrap_or(0);
        let mode = if dice.below(3) == 0 { PaymentMode::Bank } else { PaymentMode::Cash };
        // One named bill in five has half of it left to pay.
        let paid = if cart.customer.is_some() && n % 5 == 0 { Paise(total / 2) } else { Paise(total) };
        let co = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(mode, paid)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
        if s.finalize_sale(&owner, &cart, &co).is_ok() {
            made += 1;
        }
        if n % 5_000 == 4_999 {
            eprintln!("{} bills in {:.1} s", n + 1, started.elapsed().as_secs_f64());
        }
    }

    // Vendor bills through the year, about one for every 40 bills, each with a few sizes from
    // one of 30 vendors, added to stock (2026-11-28). Their tags are left waiting, as at the
    // switch-over when the whole shop waits for its tags.
    let mut vendors = Vec::new();
    for i in 0..30 {
        vendors.push(s.save_vendor(&owner, None, &VendorInput { name: format!("Vendor {:02} Textiles", i + 1), state_code: "29".into(), ..Default::default() })?);
    }
    let purchases = (bills / 40).max(1);
    let today = retail_store::clock::today();
    for n in 0..purchases {
        let vendor_id = vendors[dice.below(vendors.len())];
        let day = today - time::Duration::days(230 - (n * 230 / purchases) as i64);
        let mut lines: Vec<PurchaseLineDraft> = Vec::new();
        for _ in 0..3 + dice.below(10) {
            let (variant_id, price) = variants[dice.below(variants.len())];
            if lines.iter().all(|l| l.variant_id != variant_id) {
                lines.push(PurchaseLineDraft { variant_id, qty: Qty::units(2 + dice.below(9) as i64), rate: Paise(price * 6 / 10), gst_rate_bps: 500, ..Default::default() });
            }
        }
        let draft = PurchaseDraft { vendor_id, supplier_bill_no: format!("VB-{}", 1000 + n), bill_date: day, received_date: day, bill_discount: Default::default(), round_off: Paise::ZERO, notes: String::new(), lines };
        let id = s.save_purchase_draft(&owner, None, &draft)?;
        s.post_purchase(&owner, id, &[])?;
    }
    eprintln!("{purchases} vendor bills in {:.1} s", started.elapsed().as_secs_f64());

    // Spread the bills over the year so far (oldest first), and the opening stock before them.
    // The vendor bills keep their own days.
    s.conn().execute_batch(
        "BEGIN;
         UPDATE sales_invoices SET date = date('now', 'localtime', '-' || (((SELECT MAX(id) FROM sales_invoices) - id) * 235 / (SELECT COUNT(*) FROM sales_invoices)) || ' days');
         UPDATE sales_invoices SET created_at = date || substr(created_at, 11);
         UPDATE journals SET date = (SELECT date FROM sales_invoices s WHERE s.id = journals.doc_id) WHERE doc_type = 'sale';
         UPDATE payments SET date = (SELECT date FROM sales_invoices s WHERE s.id = payments.doc_id) WHERE doc_type = 'sale';
         UPDATE stock_movements SET at = (SELECT date FROM sales_invoices s WHERE s.id = stock_movements.doc_id) || substr(at, 11) WHERE doc_type = 'sale';
         UPDATE stock_movements SET at = (SELECT received_date FROM purchase_bills p WHERE p.id = stock_movements.doc_id) || substr(at, 11) WHERE doc_type = 'purchase_bill';
         UPDATE journals SET date = date('now', 'localtime', '-236 days') WHERE doc_type NOT IN ('sale', 'purchase_bill');
         UPDATE stock_movements SET at = date('now', 'localtime', '-236 days') || substr(at, 11) WHERE doc_type NOT IN ('sale', 'purchase_bill');
         COMMIT;
         PRAGMA synchronous = FULL;
         PRAGMA wal_checkpoint(TRUNCATE);",
    )?;
    eprintln!("{made} bills made; books balance: {}; done in {:.1} s", s.books_balance()?, started.elapsed().as_secs_f64());
    Ok(())
}
