//! `--demo`: a fictional shop in a temporary folder, for trying the app and for screenshots.
//! Never touches the real shop database. Owner PIN for the demo: 2580.

use retail_domain::accounting::PaymentMode;
use retail_domain::{Paise, Qty};
use retail_store::bank::{BankAccountInput, UpiIdInput};
use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
use retail_store::parties::{CustomerInput, VendorInput};
use retail_store::purchase::{PurchaseDraft, PurchaseLineDraft};
use retail_store::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, new_client_key};
use retail_store::setup::CompanySetup;
use retail_store::tailoring::{JobInput, TailoringOrderInput};
use retail_store::{Store, StoreResult};

use crate::Shared;

pub const DEMO_PIN: &str = "2580";

/// A made-up photo of a vendor's bill for the demo and the self-test: a page with a heading,
/// lines where the words would be, and a table of items. No real bill is in the repository.
pub fn sample_bill_photo(rows: u32) -> Vec<u8> {
    let (w, h) = (1240u32, 1754u32);
    let mut img = image::RgbImage::from_pixel(w, h, image::Rgb([247, 245, 240]));
    let mut fill = |x: u32, y: u32, bw: u32, bh: u32, c: [u8; 3]| {
        for yy in y..(y + bh).min(h) {
            for xx in x..(x + bw).min(w) {
                img.put_pixel(xx, yy, image::Rgb(c));
            }
        }
    };
    let ink = [52, 56, 64];
    let grey = [150, 152, 158];
    fill(90, 90, 520, 44, ink);
    fill(90, 156, 380, 18, grey);
    fill(90, 190, 300, 18, grey);
    fill(820, 96, 330, 22, ink);
    fill(820, 136, 260, 18, grey);
    fill(90, 260, 1060, 3, ink);
    for r in 0..=rows {
        let y = 300 + r * 70;
        fill(90, y, 1060, 2, grey);
        if r < rows {
            fill(110, y + 26, 360 + (r * 53) % 180, 18, ink);
            fill(700, y + 26, 60, 18, ink);
            fill(830, y + 26, 110, 18, ink);
            fill(1000, y + 26, 130, 18, ink);
        }
    }
    let y = 300 + rows * 70 + 60;
    fill(760, y, 390, 3, ink);
    fill(780, y + 30, 160, 26, ink);
    fill(990, y + 30, 150, 26, ink);
    fill(90, h - 220, 300, 18, grey);
    fill(860, h - 260, 240, 60, [60, 90, 160]);
    let mut out = Vec::new();
    let _ = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85).encode_image(&img);
    out
}

/// A one-page PDF saying it is a made-up vendor bill, for the demo and the self-test.
pub fn sample_bill_pdf(title: &str) -> Vec<u8> {
    let text = title.replace(['(', ')', '\\'], " ");
    let stream = format!("BT /F1 20 Tf 72 760 Td ({text}) Tj ET\nBT /F1 12 Tf 72 730 Td (Made-up demo bill. Not a real document.) Tj ET\n");
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_string(),
        format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = vec![];
    for (i, o) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.push_str(&format!("{} 0 obj\n{o}\nendobj\n", i + 1));
    }
    let xref = pdf.len();
    pdf.push_str(&format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1));
    for o in offsets {
        pdf.push_str(&format!("{o:010} 00000 n \n"));
    }
    pdf.push_str(&format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objects.len() + 1));
    pdf.into_bytes()
}

/// A person by name, signed in without their PIN: the demo shows screens as they see them.
fn person(ctx: &Shared, name: &str) -> Option<retail_store::setup::User> {
    ctx.store.borrow().users().ok()?.into_iter().find(|u| u.name == name)
}

fn rs(r: i64) -> Paise {
    Paise::from_rupees(r)
}

/// The size `size` of the item the words find (a search for "m" alone also finds Mustard).
fn sized(ctx: &Shared, words: &str, size: &str) -> Option<retail_store::catalog::VariantInfo> {
    ctx.store.borrow().search_variants(words, 100).ok()?.into_iter().find(|v| v.size.eq_ignore_ascii_case(size))
}

/// Shows one section of Settings, scrolled down by `y` pixels.
fn settings_section(ctx: &Shared, section: i32, y: f32) {
    crate::ctx::go(ctx, "settings");
    let ui = ctx.ui();
    let a = slint::ComponentHandle::global::<crate::Admin>(&ui);
    a.set_settings_section(section);
    a.set_settings_scroll(y);
}

pub fn seed(s: &mut Store) -> StoreResult<()> {
    let owner = s.create_company(&CompanySetup {
        name: "Demo Silks & Readymades".into(),
        gst_registered: true,
        gstin: "29AAAAA0000A1ZY".into(),
        state_code: "29".into(),
        address: "12 Market Road, Mysuru 570001".into(),
        phone: "0821 2400000".into(),
        owner_name: "Ramesh".into(),
        owner_pin: DEMO_PIN.into(),
        invoice_prefix: "INV".into(),
        backup_dir: std::env::temp_dir().join("local-retail-demo").join("backups").display().to_string(),
        ..Default::default()
    })?;
    // The demo owner already has a recovery code, so the demo does not stop to show one.
    s.make_recovery_code(&owner)?;

    // Two bank accounts, each with a UPI ID (UPI QR PRD §4). The demo UPI IDs use a bank
    // handle that does not exist, so a demo QR can never send anyone real money.
    let sbi = s.bank_accounts()?[0].id;
    s.edit_bank_account(&owner, sbi, &BankAccountInput { name: "SBI current account".into(), bank: "State Bank of India".into(), last4: "4321".into(), ifsc: "SBIN0001234".into(), ..Default::default() })?;
    let hdfc = s.add_bank_account(&owner, &BankAccountInput { name: "HDFC savings".into(), bank: "HDFC Bank".into(), last4: "7788".into(), ..Default::default() })?;
    let counter_upi = s.add_upi_id(&owner, &UpiIdInput { bank_account_id: sbi, upi_id: "demosilks@demobank".into(), payee_name: "Demo Silks".into(), business: true, direct: true, merchant_code: String::new(), cashier_allowed: true })?;
    s.mark_upi_tested(&owner, counter_upi)?;
    s.add_upi_id(&owner, &UpiIdInput { bank_account_id: hdfc, upi_id: "ramesh.demosilks@demobank".into(), payee_name: "Demo Silks".into(), business: true, direct: true, merchant_code: String::new(), cashier_allowed: false })?;

    let matrix = |sizes: &[&str], colors: &[&str], mrp: i64, price: i64| -> Vec<VariantInput> {
        let mut v = Vec::new();
        for c in colors {
            for sz in sizes {
                v.push(VariantInput { size: sz.to_string(), color: c.to_string(), mrp: rs(mrp), price: rs(price), ..Default::default() });
            }
        }
        v
    };
    let product = |item: &str, model: &str, brand: &str, dept: &str, cat: &str, kind: ProductKind, hsn: &str, reorder: i64, attrs: Vec<(&str, &str)>, variants: Vec<VariantInput>| ProductInput {
        sub_item: String::new(),
        item: item.into(),
        model: model.into(),
        brand: brand.into(),
        // Section and category were dropped on 2026-11-21; the demo keeps its words for them
        // only in its own calls.
        department: { let _ = dept; String::new() },
        category: { let _ = cat; String::new() },
        kind,
        hsn: hsn.into(),
        unit: "PCS".into(),
        reorder_level: reorder,
        attributes: attrs.into_iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
        variants,
    };

    // The shop's own lists (PRD §7.1): a new shop starts with none, so the demo owner has
    // added these brands, items, sizes, and colours, and the saree details as an example of
    // details the owner adds.
    use retail_store::details::Detail;
    for b in ["Demo Basics", "Demo Formal", "Demo Occasion", "Demo Ethnic"] {
        s.add_detail_value(&owner, Detail::Brand, b)?;
    }
    for item in ["T-shirt", "Pant", "Kurti", "Saree", "Shirt", "Full sleeve shirt", "Vest"] {
        s.add_detail_value(&owner, Detail::Item, item)?;
    }
    for size in ["S", "M", "L", "XL", "XXL", "30", "32", "34", "36", "38", "40", "42"] {
        s.add_detail_value(&owner, Detail::Size, size)?;
    }
    for colour in ["Black", "Navy", "Grey", "Khaki", "Maroon", "Mustard", "Teal", "Blue", "Red", "Yellow", "White", "Peacock green"] {
        s.add_detail_value(&owner, Detail::Colour, colour)?;
    }
    for (kind, values) in [("Fabric", &["Cotton", "Rayon", "Pure silk", "Denim"][..]), ("Weave", &["Mysore silk", "Kanjeevaram", "Printed"][..]), ("Blouse piece", &["Included", "Not included"][..])] {
        s.add_detail_kind(&owner, kind)?;
        for v in values {
            s.add_detail_value(&owner, Detail::Other(kind.into()), v)?;
        }
    }
    // Products are a brand, an item, and a model or design from the lists (PRD §7.1); the
    // demo shop added a dress to its items and these models and designs, each brand its own
    // (the sarees have no brand).
    s.add_detail_value(&owner, Detail::Item, "Dress")?;
    for (brand, model) in [
        ("Demo Basics", "Everyday"),
        ("Demo Basics", "Polo"),
        ("Demo Formal", "Classic"),
        ("Demo Formal", "Slim fit"),
        ("Demo Occasion", "Festive"),
        ("Demo Ethnic", "Straight"),
        ("Demo Ethnic", "Anarkali"),
        ("", "Mysore silk"),
        ("", "Kanjeevaram"),
        ("", "Printed cotton"),
    ] {
        s.add_detail_value(&owner, Detail::Model(brand.into()), model)?;
    }
    let tee = s.create_product(&owner, &product("T-shirt", "Everyday", "Demo Basics", "Menswear", "T-Shirts", ProductKind::Garment, "610910", 4, vec![("Fabric", "Cotton")], matrix(&["S", "M", "L", "XL"], &["Black", "Navy"], 999, 799)))?;
    let trouser = s.create_product(&owner, &product("Pant", "Classic", "Demo Formal", "Menswear", "Trousers", ProductKind::Garment, "620342", 3, vec![("Fabric", "Cotton")], matrix(&["30", "32", "34", "36"], &["Grey", "Khaki"], 1_899, 1_499)))?;
    let dress = s.create_product(&owner, &product("Dress", "Festive", "Demo Occasion", "Womenswear", "Dresses", ProductKind::Garment, "620443", 2, vec![("Fabric", "Rayon")], matrix(&["S", "M", "L"], &["Maroon"], 3_299, 2_799)))?;
    let kurti = s.create_product(&owner, &product("Kurti", "Straight", "Demo Ethnic", "Womenswear", "Kurtis", ProductKind::Garment, "620444", 3, vec![("Fabric", "Cotton")], matrix(&["M", "L", "XL"], &["Mustard", "Teal"], 1_199, 949)))?;
    let mysore = s.create_product(&owner, &product("Saree", "Mysore silk", "", "Sarees", "Silk", ProductKind::Saree, "5007", 0, vec![("Fabric", "Pure silk"), ("Weave", "Mysore silk"), ("Blouse piece", "Included")], vec![VariantInput { color: "Maroon".into(), mrp: rs(8_500), price: rs(7_900), ..Default::default() }, VariantInput { color: "Peacock green".into(), mrp: rs(8_500), price: rs(7_900), ..Default::default() }]))?;
    let kanji = s.create_product(&owner, &product("Saree", "Kanjeevaram", "", "Sarees", "Silk", ProductKind::Saree, "5007", 0, vec![("Fabric", "Pure silk"), ("Weave", "Kanjeevaram"), ("Blouse piece", "Included")], vec![VariantInput { color: "Blue".into(), mrp: rs(18_500), price: rs(16_900), ..Default::default() }]))?;
    let cotton = s.create_product(&owner, &product("Saree", "Printed cotton", "", "Sarees", "Cotton", ProductKind::Saree, "5208", 2, vec![("Fabric", "Cotton"), ("Weave", "Printed"), ("Blouse piece", "Included")], matrix(&[""], &["Blue", "Red", "Yellow"], 1_499, 1_250)))?;

    let v1 = s.save_vendor(&owner, None, &VendorInput { name: "Metro Apparel Wholesale".into(), state_code: "29".into(), gstin: "29BBBBB0000B1ZP".into(), payment_terms_days: 30, ..Default::default() })?;
    let v2 = s.save_vendor(&owner, None, &VendorInput { name: "Kanchi Silk Weavers".into(), state_code: "33".into(), payment_terms_days: 21, ..Default::default() })?;

    let lines_for = |s: &Store, pid: i64, qty: i64, rate: i64| -> StoreResult<Vec<PurchaseLineDraft>> {
        Ok(s.product_variants(pid)?
            .into_iter()
            .map(|v| PurchaseLineDraft { variant_id: v.variant_id, qty: Qty::units(qty), rate: rs(rate), discount_bps: 0, gst_rate_bps: 500, ..Default::default() })
            .collect())
    };
    let today = retail_store::clock::today();
    let mut lines = lines_for(s, tee, 8, 420)?;
    lines.extend(lines_for(s, trouser, 5, 780)?);
    lines.extend(lines_for(s, dress, 3, 1_650)?);
    lines.extend(lines_for(s, kurti, 4, 520)?);
    let b1 = s.save_purchase_draft(&owner, None, &PurchaseDraft { vendor_id: v1, supplier_bill_no: "MAW-2611-014".into(), bill_date: today, received_date: today, bill_discount: Default::default(), round_off: Paise::ZERO, notes: String::new(), lines })?;
    s.post_purchase(&owner, b1, &[(PaymentMode::Bank, rs(20_000))])?;
    // The photo of their bill, and a PDF they sent for the silk weavers' bill (PRD §9.3).
    if let Ok(photo) = crate::bill_files::prepare("IMG-20261121-WA0007.jpg", sample_bill_photo(9)) {
        s.attach_bill_file(&owner, b1, &photo)?;
    }
    let mut lines = lines_for(s, mysore, 1, 5_600)?;
    lines.extend(lines_for(s, kanji, 1, 12_400)?);
    lines.extend(lines_for(s, cotton, 4, 760)?);
    let b2 = s.save_purchase_draft(&owner, None, &PurchaseDraft { vendor_id: v2, supplier_bill_no: "KSW/1187".into(), bill_date: today, received_date: today, bill_discount: Default::default(), round_off: Paise::ZERO, notes: String::new(), lines })?;
    s.post_purchase(&owner, b2, &[])?;
    s.attach_bill_file(&owner, b2, &retail_store::bill_files::NewBillFile { name: "KSW-1187 tax invoice.pdf".into(), bytes: sample_bill_pdf("Kanchi Silk Weavers - Tax invoice KSW/1187") })?;
    // A draft waiting for the owner.
    let lines = lines_for(s, tee, 6, 410)?.into_iter().take(2).collect();
    s.save_purchase_draft(&owner, None, &PurchaseDraft { vendor_id: v1, supplier_bill_no: "MAW-2611-031".into(), bill_date: today, received_date: today, bill_discount: Default::default(), round_off: Paise::ZERO, notes: "Check quantity before adding".into(), lines })?;

    let lakshmi = s.save_customer(&owner, None, &CustomerInput { name: "Lakshmi Rao".into(), phone: "9845012345".into(), ..Default::default() })?;
    let _meena = s.save_customer(&owner, None, &CustomerInput { name: "Meena Shetty".into(), phone: "9880011223".into(), ..Default::default() })?;

    let line = |s: &Store, pid: i64, idx: usize, qty: i64, discount: CartDiscount| -> StoreResult<CartLine> {
        let v = s.product_variants(pid)?.remove(idx);
        Ok(CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount, rate_override_bps: None })
    };
    let co = |pays: Vec<(PaymentMode, Paise)>| Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: pays, client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    let c1 = Cart { lines: vec![line(s, tee, 1, 2, CartDiscount::Percent(1_000))?], discount_reason: "Customer negotiation".into(), ..Default::default() };
    let t = s.preview_sale(&c1)?.totals.grand_total;
    s.finalize_sale(&owner, &c1, &co(vec![(PaymentMode::Cash, t)]))?;
    let c2 = Cart { lines: vec![line(s, mysore, 0, 1, CartDiscount::None)?, line(s, kurti, 1, 1, CartDiscount::None)?], ..Default::default() };
    let t = s.preview_sale(&c2)?.totals.grand_total;
    s.finalize_sale(&owner, &c2, &co(vec![(PaymentMode::Upi, t)]))?;
    let lk = s.customer(lakshmi)?;
    let c3 = Cart {
        lines: vec![line(s, cotton, 0, 1, CartDiscount::None)?],
        customer: Some(CartCustomer { id: Some(lk.id), name: lk.name.clone(), phone: lk.phone.clone(), ..Default::default() }),
        ..Default::default()
    };
    s.finalize_sale(&owner, &c3, &co(vec![(PaymentMode::Cash, rs(500))]))?;

    let blouse = |desc: &str, charge: i64| JobInput {
        job_type: "Blouse".into(),
        description: desc.into(),
        fabric_source: "shop".into(),
        measurements: vec![("Bust".into(), "34".into()), ("Waist".into(), "30".into()), ("Shoulder".into(), "14".into()), ("Sleeve Length".into(), "10".into()), ("Front Neck".into(), "7".into()), ("Back Neck".into(), "9".into()), ("Blouse Length".into(), "14 1/2".into())],
        instructions: "Boat neck, cotton lining, hooks at front".into(),
        charge: rs(charge),
        pieces: 1,
    };
    let (o1, _) = s.create_tailoring_order(&owner, &TailoringOrderInput {
        customer: CartCustomer { id: Some(lakshmi), ..Default::default() },
        due_on: Some(today + time::Duration::days(3)),
        trial_on: Some(today + time::Duration::days(2)),
        jobs: vec![blouse("From the indigo cotton saree", 650), JobInput { job_type: "Saree Fall and Pico".into(), fabric_source: "shop".into(), charge: rs(150), ..Default::default() }],
        advance: vec![(PaymentMode::Cash, rs(300))],
        ..Default::default()
    })?;
    let (o2, _) = s.create_tailoring_order(&owner, &TailoringOrderInput {
        customer: CartCustomer { name: "Meena Shetty".into(), phone: "9880011223".into(), ..Default::default() },
        due_on: Some(today),
        jobs: vec![JobInput { job_type: "Salwar / Churidar".into(), fabric_source: "customer".into(), measurements: vec![("Length".into(), "40".into()), ("Waist".into(), "32".into())], charge: rs(700), ..Default::default() }],
        advance: vec![(PaymentMode::Upi, rs(200))],
        ..Default::default()
    })?;
    s.set_tailoring_status(&owner, o2, "ready", "")?;
    let (o3, _) = s.create_tailoring_order(&owner, &TailoringOrderInput {
        customer: CartCustomer { name: "Kavya".into(), phone: "9845099887".into(), ..Default::default() },
        due_on: Some(today),
        jobs: vec![JobInput { job_type: "Alteration".into(), description: "Shorten sleeves of kurti".into(), fabric_source: "customer".into(), charge: rs(100), ..Default::default() }],
        ..Default::default()
    })?;
    // Two pants on the same measurements are one job of 2 pieces, charged and paid per piece.
    s.create_tailoring_order(&owner, &TailoringOrderInput {
        customer: CartCustomer { name: "Suresh Kumar".into(), phone: "9845066554".into(), ..Default::default() },
        due_on: Some(today + time::Duration::days(5)),
        jobs: vec![JobInput {
            job_type: "Pant / Trouser".into(),
            description: "Grey and navy suiting".into(),
            fabric_source: "shop".into(),
            measurements: vec![("Length".into(), "40".into()), ("Waist".into(), "34".into()), ("Hip".into(), "40".into()), ("Bottom".into(), "16".into())],
            charge: rs(500),
            pieces: 2,
            ..Default::default()
        }],
        advance: vec![(PaymentMode::Cash, rs(500))],
        ..Default::default()
    })?;
    // The tailoring business has its own name on its bills (Tailoring module §9).
    s.save_tailoring_business(&owner, &retail_store::tailoring_money::TailoringBusiness { name: "Demo Tailors".into(), ..Default::default() })?;
    // One handed over today with ₹100 left to pay: its stitching bill and its due are in
    // Tailoring, never the shop's Bills or dues.
    let (o4, _) = s.create_tailoring_order(&owner, &TailoringOrderInput {
        customer: CartCustomer { name: "Priya Rao".into(), phone: "9845077665".into(), ..Default::default() },
        due_on: Some(today),
        jobs: vec![blouse("Silk blouse, princess cut", 550)],
        advance: vec![(PaymentMode::Cash, rs(200))],
        ..Default::default()
    })?;
    s.deliver_tailoring_order(&owner, o4, &[(PaymentMode::Cash, rs(250))], &retail_store::sales::new_client_key())?;
    // Three were booked, and their advances paid, some days ago, and one of them is late now
    // (an order cannot normally be booked in the past).
    for (order, ago) in [(o1, "-4 day"), (o3, "-6 day"), (o4, "-5 day")] {
        let c = s.conn();
        c.execute("UPDATE tailoring_orders SET booked_on = date(booked_on, ?2) WHERE id = ?1", (order, ago))?;
        c.execute("UPDATE tailoring_events SET at = datetime(at, ?2) WHERE order_id = ?1 AND status = 'booked'", (order, ago))?;
        c.execute("UPDATE customer_measurements SET taken_on = date(taken_on, ?2) WHERE customer_id = (SELECT customer_id FROM tailoring_orders WHERE id = ?1)", (order, ago))?;
        c.execute("UPDATE payments SET date = date(date, ?2) WHERE doc_type = 'tailoring_advance' AND doc_id = ?1", (order, ago))?;
        c.execute("UPDATE journals SET date = date(date, ?2) WHERE doc_type = 'tailoring_advance' AND doc_id = ?1", (order, ago))?;
    }
    s.conn().execute("UPDATE tailoring_orders SET due_on = date(due_on, '-2 day') WHERE id = ?1", [o3])?;

    // Customers and reminders (Customers PRD): Lakshmi's details, with a birthday today and
    // offers agreed; Suma owes from a bill three weeks old, so she is due a dues reminder.
    let t = today;
    s.save_customer_details(
        &owner,
        lakshmi,
        &retail_store::customers::CustomerDetails {
            phone2: "9845099001".into(),
            area: "Kuvempunagar".into(),
            birthday: format!("{:02}-{:02}-1984", t.day(), t.month() as u8),
            anniversary: "5 Dec".into(),
            language: "kn".into(),
            ..Default::default()
        },
    )?;
    s.set_offers(&owner, lakshmi, true)?;
    // Each bill: what was bought, what was paid, and how long ago. Ravi has two unpaid bills,
    // Meena asked for no messages, and Kamala's dues are from before the app, without a mobile.
    for (name, phone, pieces, paid, days) in [
        ("Suma Hegde", "9844400112", vec![(kurti, 0), (cotton, 1)], 500, 21),
        ("Ravi Kumar", "9844400113", vec![(cotton, 0)], 0, 64),
        ("Ravi Kumar", "9844400113", vec![(kurti, 1)], 400, 9),
        ("Meena Pai", "9844400114", vec![(kurti, 0)], 200, 3),
    ] {
        let owed = Cart {
            lines: pieces.into_iter().map(|(pid, at)| line(s, pid, at, 1, CartDiscount::None)).collect::<StoreResult<_>>()?,
            customer: Some(CartCustomer { name: name.into(), phone: phone.into(), ..Default::default() }),
            ..Default::default()
        };
        let sale = s.finalize_sale(&owner, &owed, &co(if paid > 0 { vec![(PaymentMode::Cash, rs(paid))] } else { vec![] }))?;
        let ago = format!("-{days} day");
        s.conn().execute("UPDATE sales_invoices SET date = date(date, ?2) WHERE id = ?1", (sale.invoice_id, &ago))?;
        s.conn().execute("UPDATE journals SET date = date(date, ?2) WHERE doc_type = 'sale' AND doc_id = ?1", (sale.invoice_id, &ago))?;
        s.conn().execute("UPDATE payments SET date = date(date, ?2) WHERE doc_type = 'sale' AND doc_id = ?1", (sale.invoice_id, &ago))?;
    }
    s.conn().execute("UPDATE customers SET no_messages = 1 WHERE phone = '9844400114'", [])?;
    let kamala = s.save_customer(&owner, None, &retail_store::parties::CustomerInput { name: "Kamala Bai".into(), ..Default::default() })?;
    s.add_opening_balance(&owner, "customer", kamala, rs(1_200), "Old khata")?;

    // A yearly discount budget (PRD §12), far from its first warning.
    s.set_discount_budget(&owner, &retail_store::budget::DiscountBudget { amount: rs(60_000), ..Default::default() })?;

    // Opening balances (PRD §16.3) on the day before the demo's first entry: the drawer,
    // both banks, the shop's rent deposit, and a bank loan.
    let first: Option<String> = s.conn().query_row("SELECT MIN(date) FROM journals", [], |r| r.get(0))?;
    let start = first.as_deref().map(retail_store::clock::parse_date).transpose()?.unwrap_or_else(retail_store::clock::today) - time::Duration::days(1);
    let codes: Vec<String> = s.bank_accounts()?.into_iter().map(|b| b.account_code).collect();
    let mut opening = vec![(retail_domain::accounting::acct::CASH.to_string(), rs(8_000))];
    opening.extend(codes.into_iter().zip([rs(60_000), rs(25_000)]));
    opening.push((retail_domain::accounting::acct::DEPOSITS.to_string(), rs(1_00_000)));
    opening.push((retail_domain::accounting::acct::LOANS.to_string(), rs(1_50_000)));
    s.save_opening_balances(&owner, start, &opening, "From the old cash book")?;
    // Like the shop: no returns for a refund, exchange only. The bills above were sold
    // before, with refunds within 7 days, and keep those dates.
    s.set_refund_returns(&owner, false)?;
    // Today's running costs, two with their receipts (PRD §15).
    {
        use retail_domain::accounting::{PaymentMode, acct};
        let receipt = |name: &str, bytes: Vec<u8>| crate::bill_files::prepare(name, bytes).ok().into_iter().collect::<Vec<_>>();
        s.record_expense_with_files(&owner, acct::RENT, PaymentMode::Bank, rs(15_000), "November", &receipt("Rent receipt November.pdf", sample_bill_pdf("Rent receipt - November - Shop 12, Market Road")))?;
        s.record_expense_with_files(&owner, acct::ELECTRICITY, PaymentMode::Upi, rs(2_340), "BESCOM, October", &receipt("IMG-20261121-WA0021.jpg", sample_bill_photo(5)))?;
        s.record_expense(&owner, acct::MISC_EXPENSE, PaymentMode::Cash, rs(120), "Auto to the tailor")?;
    }
    // The tags for the pieces on the bills above were printed when they came in (B4).
    let printed: Vec<i64> = s.tags_to_print()?.iter().map(|t| t.id).collect();
    s.mark_tags_printed(&owner, &printed)?;
    Ok(())
}

/// Types into the window as the keyboard would: `\t` moves to the next field.
pub fn type_keys(ctx: &Shared, text: &str) {
    use slint::ComponentHandle;
    use slint::platform::WindowEvent;
    let ui = ctx.ui();
    // Keys reach the focused field only in the active window.
    ui.window().dispatch_event(WindowEvent::WindowActiveChanged(true));
    for ch in text.chars() {
        let key: slint::SharedString = ch.to_string().into();
        ui.window().dispatch_event(WindowEvent::KeyPressed { text: key.clone() });
        ui.window().dispatch_event(WindowEvent::KeyReleased { text: key });
    }
}

/// [`type_keys`] once a page just opened is on screen and its first field has focus.
fn type_soon(ctx: &Shared, text: String) {
    let c = ctx.clone();
    slint::Timer::single_shot(std::time::Duration::from_millis(250), move || type_keys(&c, &text));
}

/// Made-up old records for the demo and the self-test (switch-over module §4): four financial
/// years before the running one and the running year up to two days ago, about two bills a
/// day (more at Diwali and in the wedding months), item names typed the old program's way,
/// three vendors, and a few old tags. Not the shop's data.
pub fn sample_old_records(t: time::Date) -> retail_store::old_records::OldRecords {
    use retail_store::old_records::{OldBill, OldBillLine, OldPurchase, OldPurchaseKind, OldRecords, OldTag, OldVendor};
    const ITEMS: [(&str, &str, i64); 6] = [("FORMAL SHIRT 40", "A0001S40899", 899), ("COTTON TROUSER 32", "A0002S321199", 1199), ("JOCKEY VEST 8820 L", "A8901326067277", 249), ("T SHIRT ROUND NECK M", "A0004SM399", 399), ("DHOTI 4 MTR", "A0005S4MTR450", 450), ("LEATHER BELT", "A0006S350", 350)];
    let (_, running) = retail_domain::numbering::financial_year(t, time::Month::April);
    let start = crate::admin::year_before(crate::admin::year_before(crate::admin::year_before(crate::admin::year_before(running))));
    let end = t - time::Duration::days(2);
    let mut seed: u64 = 20_141_001;
    let mut next = |n: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n
    };
    let gstin = |base: &str| "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ".chars().map(|c| format!("{base}{c}")).find(|g| retail_domain::gst::validate_gstin(g).is_ok()).unwrap_or_default();
    let mut rec = OldRecords {
        shop: "DEMO SILKS AND READYMADES".into(),
        source: "Made-up sample".into(),
        converted_at: retail_store::clock::now_string(),
        vendors: vec![
            OldVendor { name: "KAVERI TEXTILES".into(), gstin: gstin("29AACCK1234F1Z"), phone: "9845012345".into(), address: "Market Road, Mysuru".into() },
            OldVendor { name: "RAVI AGENCIES".into(), phone: "0821 2441122".into(), ..Default::default() },
            OldVendor { name: "SURAT SAREE HOUSE".into(), gstin: gstin("24AAGFS5678K1Z"), ..Default::default() },
        ],
        tags: ITEMS.iter().map(|(item, code, price)| OldTag { code: code.to_string(), item: item.to_string(), size: String::new(), price: Paise::from_rupees(*price), mrp: Paise::from_rupees(*price) }).collect(),
        left_out: vec!["3 customer returns (not sales, and not taken off the sales)".into()],
        ..Default::default()
    };
    let mut d = start;
    let mut numbers: std::collections::BTreeMap<String, i64> = Default::default();
    while d <= end {
        let (fy, _) = retail_domain::numbering::financial_year(d, time::Month::April);
        let busy = matches!(d.month(), time::Month::October | time::Month::November | time::Month::May) as u64;
        let growth = ((d.year() - start.year()) as u64).min(4);
        for _ in 0..1 + next(2 + busy * 2 + growth / 2) {
            let n = numbers.entry(fy.clone()).or_default();
            *n += 1;
            let lines: Vec<OldBillLine> = (0..1 + next(3))
                .map(|_| {
                    let (item, tag, price) = ITEMS[next(ITEMS.len() as u64) as usize];
                    let qty = 1 + next(2) as i64;
                    let rate = Paise::from_rupees(price);
                    let gross = Paise(rate.0 * qty);
                    let discount = if next(2) == 0 { Paise(gross.0 % 5_000) } else { Paise::ZERO };
                    OldBillLine { item: item.into(), tag: tag.into(), qty: Qty::units(qty), rate, discount, amount: gross - discount, tax_bps: if fy.as_str() < "2020-21" { 500 } else { 0 } }
                })
                .collect();
            let amount: Paise = lines.iter().map(|l| l.amount).sum();
            let discount: Paise = lines.iter().map(|l| l.discount).sum();
            let tax = Paise(lines.iter().map(|l| retail_domain::money::div_round(l.amount.0 as i128 * l.tax_bps as i128, 10_000 + l.tax_bps as i128)).sum());
            rec.bills.push(OldBill {
                id: 0,
                fy: fy.clone(),
                number: format!("{:06}", *n),
                date: retail_store::clock::fmt_date(d),
                time: format!("{:02}:{:02}", 10 + next(10), next(60)),
                customer: if next(40) == 0 { "Suresh".into() } else { String::new() },
                pay_mode: "Cash".into(),
                gross: amount + discount,
                discount,
                round_off: Paise::ZERO,
                total: amount,
                tax,
                pieces: lines.iter().map(|l| l.qty).fold(Qty::ZERO, |a, b| a + b),
                lines,
            });
        }
        if d.day() == 5 {
            let v = next(3) as usize;
            let taxable = Paise::from_rupees(8_000 + next(20) as i64 * 500);
            let tax = taxable.mul_bps(500);
            rec.purchases.push(OldPurchase { fy: fy.clone(), kind: OldPurchaseKind::Bill, vendor: v, bill_no: format!("V-{}", rec.purchases.len() + 1), bill_date: retail_store::clock::fmt_date(d), date: retail_store::clock::fmt_date(d), taxable, tax, total: taxable + tax });
        }
        d = d.next_day().unwrap_or(end + time::Duration::days(1));
    }
    rec
}

/// Brings the made-up old records in, or the records file `LR_OLD_RECORDS` names (to check
/// screens against real records on the development Mac; they stay in the demo's temporary
/// database).
fn bring_in_old_records(ctx: &Shared) {
    let rec = match std::env::var("LR_OLD_RECORDS") {
        Ok(path) => retail_store::old_records::read_file(std::path::Path::new(&path)).unwrap_or_else(|e| {
            eprintln!("LR_OLD_RECORDS: {e}");
            sample_old_records(retail_store::clock::today())
        }),
        Err(_) => sample_old_records(retail_store::clock::today()),
    };
    let owner = ctx.actor();
    if let Err(e) = ctx.store.borrow_mut().import_old_records(&owner, &rec) {
        eprintln!("old records: {e}");
    }
    crate::old_records::refresh(ctx);
}

/// The demo shop's stock all came in today; dates the silk weavers' bill 120 days back (on
/// the demo database only) so its sarees have had time to be slow.
fn age_silk_bill(ctx: &Shared) {
    let back = retail_store::clock::fmt_date(retail_store::clock::today() - time::Duration::days(120));
    let st = ctx.store.borrow();
    let _ = st.conn().execute("UPDATE purchase_bills SET bill_date = ?1, received_date = ?1 WHERE supplier_bill_no = 'KSW/1187'", [&back]);
    let _ = st.conn().execute("UPDATE journals SET date = ?1 WHERE doc_type = 'purchase_bill' AND doc_id = (SELECT id FROM purchase_bills WHERE supplier_bill_no = 'KSW/1187')", [&back]);
}

/// Bill A: Lakshmi's kurti with 10% off, in cash. Bill B: a walk-in's saree by UPI QR,
/// received. The kurti comes back for credit, and Lakshmi's bill C (a saree, costing more)
/// uses it with the rest in cash. Returns bill A's id and Lakshmi's.
fn revenue_day(ctx: &Shared) -> Option<(i64, i64)> {
    let owner = ctx.actor();
    let find = |q: &str| ctx.store.borrow().search_variants(q, 1).ok().and_then(|v| v.into_iter().next());
    // The printed sarees are the ones the demo has in stock.
    let (kurti, saree) = (find("kurti teal")?, find("saree printed")?);
    let saree2 = saree.clone();
    let line = |v: &retail_store::catalog::VariantInfo, discount: CartDiscount| CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount, rate_override_bps: None };
    let co = |payments: Vec<(PaymentMode, Paise)>, waiting: Paise| Checkout { upi_id: None, upi_waiting: waiting, payments, client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    let lakshmi = Some(CartCustomer { name: "Lakshmi Rao".into(), phone: "9845012345".into(), ..Default::default() });
    let cart = Cart { lines: vec![line(&kurti, CartDiscount::Percent(1_000))], customer: lakshmi, discount_reason: "Regular customer".into(), ..Default::default() };
    let total = ctx.store.borrow().preview_sale(&cart).ok()?.totals.grand_total;
    let a = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &co(vec![(PaymentMode::Cash, total)], Paise::ZERO)).ok()?;
    let cart = Cart { lines: vec![line(&saree, CartDiscount::None)], ..Default::default() };
    let total = ctx.store.borrow().preview_sale(&cart).ok()?.totals.grand_total;
    ctx.store.borrow_mut().finalize_sale(&owner, &cart, &co(vec![], total)).ok()?;
    let w = ctx.store.borrow().upi_waiting().ok()?.into_iter().last()?.id;
    ctx.store.borrow_mut().upi_received(&owner, w, total, "").ok()?;
    let l = ctx.store.borrow().return_info(a.invoice_id).ok()?.lines.first()?.line_id;
    let req = retail_store::returns::ReturnRequest {
        invoice_id: a.invoice_id,
        lines: vec![(l, Qty::ONE)],
        reason: "Size does not fit".into(),
        destination: retail_store::returns::Destination::Available,
        settlement: retail_store::returns::Settlement::ExchangeCredit,
        client_key: new_client_key(),
        late_override: None,
        condition: String::new(),
        responsibility: String::new(),
        claim: String::new(),
    };
    let r = ctx.store.borrow_mut().post_return(&owner, &req).ok()?;
    let credit = ctx.store.borrow().credit_by_number(&r.number).ok()??;
    let who = credit.customer_id?;
    let cart = Cart { lines: vec![line(&saree2, CartDiscount::None)], credits: vec![credit.id], customer: Some(CartCustomer { id: Some(who), ..Default::default() }), ..Default::default() };
    let total = ctx.store.borrow().preview_sale(&cart).ok()?.totals.grand_total;
    ctx.store.borrow_mut().finalize_sale(&owner, &cart, &co(vec![(PaymentMode::Cash, (total - credit.amount).max(Paise::ZERO))], Paise::ZERO)).ok()?;
    Some((a.invoice_id, who))
}

/// A walk-in's T-shirt exchanged for another at the same price: the first bill, its credit
/// note, and the new bill paid with the credit. Returns the new bill's id.
fn exchange_used(ctx: &Shared) -> Option<i64> {
    let owner = ctx.actor();
    let tee = ctx.store.borrow().search_variants("t-shirt black m", 1).ok()?.into_iter().next()?;
    let line = || CartLine { variant_id: Some(tee.variant_id), description: tee.display_name(), hsn: tee.hsn.clone(), is_service: false, unit_price: tee.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None };
    let cash = |amount: Paise| Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: if amount.0 > 0 { vec![(PaymentMode::Cash, amount)] } else { vec![] }, client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
    let cart = Cart { lines: vec![line()], ..Default::default() };
    let total = ctx.store.borrow().preview_sale(&cart).ok()?.totals.grand_total;
    let first = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &cash(total)).ok()?;
    let l = ctx.store.borrow().return_info(first.invoice_id).ok()?.lines.first()?.line_id;
    let req = retail_store::returns::ReturnRequest {
        invoice_id: first.invoice_id,
        lines: vec![(l, Qty::ONE)],
        reason: "Size does not fit".into(),
        destination: retail_store::returns::Destination::Available,
        settlement: retail_store::returns::Settlement::ExchangeCredit,
        client_key: new_client_key(),
        late_override: None,
        condition: String::new(),
        responsibility: String::new(),
        claim: String::new(),
    };
    let r = ctx.store.borrow_mut().post_return(&owner, &req).ok()?;
    let credit = ctx.store.borrow().credit_by_number(&r.number).ok()??;
    let cart = Cart { lines: vec![line()], credits: vec![credit.id], ..Default::default() };
    ctx.store.borrow_mut().finalize_sale(&owner, &cart, &cash(Paise::ZERO)).ok().map(|s| s.invoice_id)
}

/// Puts screens into an interesting state for screenshots.
pub fn prepare_snapshot(ctx: &Shared, page: &str, extra: &str) {
    use slint::ComponentHandle;
    let ui = ctx.ui();
    // Reuse the populated owner scenes to check the same reports under the accountant login.
    if matches!(page, "reports" | "vendors") && let Some(scene) = extra.strip_prefix("accountant-") {
        prepare_snapshot(ctx, page, scene);
        let _ = ctx.store.borrow_mut().add_accountant(&ctx.actor(), "CA Mehta", "2468");
        *ctx.user.borrow_mut() = person(ctx, "CA Mehta");
        crate::home::apply_user(ctx);
        match (page, scene) {
            ("reports", _) => ui.global::<crate::Admin>().invoke_report_changed(),
            ("vendors", "history") => crate::vendors::refresh_vendor(ctx),
            ("vendors", "compare") => crate::vendors::refresh_compare(ctx),
            _ => {}
        }
        return;
    }
    // The scenes below show refunds, so they sell with refunds within 7 days; these show the
    // shop's no returns.
    if !matches!((page, extra), ("settings", "") | ("settings", "returns") | ("returns", "noreturns")) {
        let owner = ctx.actor();
        let _ = ctx.store.borrow_mut().set_refund_returns(&owner, true);
    }
    match (page, extra) {
        // Barcode generator (PRD §7.3b): two labels printed before, and one being typed.
        // The same, with a shop item's code typed in: the warning, and the panel scrolling.
        ("barcodes", "printed") | ("barcodes", "shopcode") => {
            use retail_domain::labels::Label;
            let owner = ctx.actor();
            let code = |n| retail_domain::labels::made_code(n);
            let gift = Label { code: code(1), show_code: true, item: "Gift Box".into(), size: "Large".into(), price: "120".into(), ..Default::default() };
            let blouse = Label { code: code(2), show_code: true, brand: "Meera Tailors".into(), item: "Blouse".into(), sub_item: "Princess Cut".into(), size: "38".into(), colour: "MAROON".into(), price: "450".into(), ..Default::default() };
            let _ = ctx.store.borrow_mut().label_printed(&owner, &gift, 10);
            let _ = ctx.store.borrow_mut().label_printed(&owner, &blouse, 4);
            let l = ui.global::<crate::Labels>();
            l.set_brand("Lakshmi Handlooms".into());
            l.set_item("Saree".into());
            l.set_sub_item("Kanjivaram".into());
            l.set_colour("GOLD".into());
            l.set_price("8500".into());
            l.set_mrp("9900".into());
            l.set_other("Pure Silk".into());
            l.set_code("".into());
            crate::labels::refresh_now(ctx);
            l.set_code(ctx.store.borrow().next_label_code("").unwrap_or_default().into());
            if extra == "shopcode" {
                let sku = ctx.store.borrow().search_variants("kurti", 1).ok().and_then(|v| v.into_iter().next()).map(|v| v.sku).unwrap_or_default();
                l.set_code(sku.into());
            }
            crate::labels::refresh_now(ctx);
        }
        ("reports", "gstfiles") => {
            // A bill to a boutique with a GSTIN, so the B2B section has something to show.
            let owner = ctx.actor();
            let base = "29CCCCC1111C1Z";
            let gstin = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ".chars().map(|c| format!("{base}{c}")).find(|g| retail_domain::gst::validate_gstin(g).is_ok()).unwrap_or_default();
            let found = ctx.store.borrow().search_variants("kurti", 1).ok().and_then(|v| v.into_iter().next());
            if let Some(v) = found {
                let cart = Cart {
                    lines: vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::units(2).0, discount: CartDiscount::None, rate_override_bps: None }],
                    customer: Some(CartCustomer { id: None, name: "Sri Lakshmi Boutique".into(), phone: String::new(), gstin, state_code: "29".into() }),
                    ..Default::default()
                };
                let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total);
                if let Ok(total) = total {
                    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Bank, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
                    let sale = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &co);
                    // The boutique sends one kurti back: a credit note against a B2B bill.
                    let line = sale.ok().and_then(|r| ctx.store.borrow().return_info(r.invoice_id).ok().map(|i| (r.invoice_id, i.lines[0].line_id)));
                    if let Some((invoice_id, line_id)) = line {
                        let req = retail_store::returns::ReturnRequest {
                            invoice_id,
                            lines: vec![(line_id, Qty::ONE)],
                            reason: "Size does not fit".into(),
                            destination: retail_store::returns::Destination::Available,
                            settlement: retail_store::returns::Settlement::Refund(PaymentMode::Bank),
                            client_key: new_client_key(),
                            late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
                        };
                        let _ = ctx.store.borrow_mut().post_return(&owner, &req);
                    }
                }
            }
            let a = ui.global::<crate::Admin>();
            a.set_report(2);
            a.set_period(crate::admin::P_MONTH);
            a.invoke_report_changed();
            a.invoke_gx_show();
            // The demo shop's bills are all from today.
            a.set_gx_month(0);
            a.invoke_gx_month_changed();
        }
        ("reports", "bymonth") => {
            // A year and a half of bills before today, busiest around Diwali and in the
            // wedding months, a little more this year (on the demo database only; the demo
            // shop's own bills are all from today, so these are moved to their months).
            let owner = ctx.actor();
            let t = retail_store::clock::today();
            let found: Vec<_> = ["t-shirt black m", "kurti mustard m", "printed cotton saree red", "trouser khaki 32"]
                .iter()
                .filter_map(|q| ctx.store.borrow().search_variants(q, 1).ok().and_then(|v| v.into_iter().next()))
                .collect();
            let metro = ctx.store.borrow().vendors("Metro").ok().and_then(|v| v.first().map(|x| x.id));
            if let (Some(vendor_id), false) = (metro, found.is_empty()) {
                let draft = PurchaseDraft {
                    vendor_id,
                    supplier_bill_no: "MAW-SEASON".into(),
                    bill_date: t,
                    received_date: t,
                    bill_discount: Default::default(),
                    round_off: Paise::ZERO,
                    notes: String::new(),
                    lines: found.iter().map(|v| PurchaseLineDraft { variant_id: v.variant_id, qty: Qty::units(150), rate: rs(400), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }).collect(),
                };
                let mut st = ctx.store.borrow_mut();
                if let Ok(id) = st.save_purchase_draft(&owner, None, &draft) {
                    let _ = st.post_purchase(&owner, id, &[]);
                }
            }
            // Bills in each calendar month, January first.
            const BILLS: [i64; 12] = [5, 6, 4, 7, 8, 3, 3, 4, 5, 11, 12, 6];
            let (_, year_start) = retail_domain::numbering::financial_year(t, time::Month::April);
            let mut month = crate::admin::year_before(year_start);
            let this_month = time::Date::from_calendar_date(t.year(), t.month(), 1).unwrap_or(t);
            let mut n = 0i64;
            while month < this_month {
                let extra = if month >= year_start { 1 } else { 0 };
                for i in 0..BILLS[month.month() as usize - 1] + extra {
                    n += 1;
                    let v = &found[(n as usize) % found.len()];
                    let cart = Cart {
                        lines: vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::units(1 + n % 3).0, discount: CartDiscount::None, rate_override_bps: None }],
                        ..Default::default()
                    };
                    let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total);
                    let Ok(total) = total else { continue };
                    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
                    let sale = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &co);
                    if let Ok(sale) = sale {
                        let day = month + time::Duration::days((i * 5 + n) % 27);
                        let _ = ctx.store.borrow().conn().execute(&format!("UPDATE sales_invoices SET date = ?1 WHERE id = {}", sale.invoice_id), [retail_store::clock::fmt_date(day)]);
                    }
                }
                let next = month + time::Duration::days(32);
                month = time::Date::from_calendar_date(next.year(), next.month(), 1).unwrap_or(next);
            }
            let a = ui.global::<crate::Admin>();
            a.set_report(0);
            a.set_r_sales(0);
            a.set_r_span(crate::admin::SPAN_MONTH);
            a.set_r_year(0);
            a.invoke_report_changed();
        }
        ("reports", "boughtsold") | ("reports", "boughtsize") | ("reports", "boughtbrand") => {
            // More of the day's selling, and two kurtis sent back to the vendor, so the
            // sell-through spreads out (on the demo database only).
            let owner = ctx.actor();
            let sell = |q: &str, qty: i64| {
                let found = ctx.store.borrow().search_variants(q, 1).ok().and_then(|v| v.into_iter().next());
                let Some(v) = found else { return };
                let cart = Cart {
                    lines: vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::units(qty).0, discount: CartDiscount::None, rate_override_bps: None }],
                    ..Default::default()
                };
                let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total);
                if let Ok(total) = total {
                    let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
                    let _ = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &co);
                }
            };
            for (q, n) in [("t-shirt black m", 8), ("t-shirt navy l", 6), ("t-shirt black l", 5), ("trouser khaki 32", 4), ("trouser grey 30", 2), ("dress maroon m", 2), ("kanjeevaram", 1), ("printed cotton saree red", 2)] {
                sell(q, n);
            }
            let kurti = ctx.store.borrow().search_variants("kurti mustard xl", 1).ok().and_then(|v| v.into_iter().next());
            let vendor = ctx.store.borrow().vendors("Metro").ok().and_then(|v| v.into_iter().next());
            if let (Some(k), Some(vendor)) = (kurti, vendor) {
                let line = retail_store::purchase::PurchaseReturnLine { variant_id: k.variant_id, qty: Qty::units(2), rate: Paise::from_rupees(520), gst_rate_bps: 500 };
                let _ = ctx.store.borrow_mut().post_purchase_return(&owner, vendor.id, &[line], "Stitching came undone", None);
            }
            let a = ui.global::<crate::Admin>();
            a.set_report(0);
            a.set_r_sales(crate::admin::S_BOUGHT);
            a.set_r_cut(match extra {
                "boughtsize" => 1,
                "boughtbrand" => 2,
                _ => 0,
            });
            crate::admin::show_all(&a);
            a.set_period(crate::admin::P_MONTH);
            a.invoke_report_changed();
        }
        ("reports", "bybrand") | ("reports", "brandin") | ("reports", "byprice") | ("reports", "byfabric") => {
            // Sales by item grouped by brand or price range, and the first brand's items
            // (`brandin`), with the way back to all brands (PRD §19.5).
            let a = ui.global::<crate::Admin>();
            a.set_report(0);
            a.set_r_sales(crate::admin::S_ITEMS);
            let kinds = ctx.store.borrow().detail_kinds().unwrap_or_default();
            a.set_r_cut(match extra {
                "byprice" => retail_store::cuts::ItemCut::PriceRange.index(&[]),
                // One of the shop's own details (B1b).
                "byfabric" => retail_store::cuts::ItemCut::Other("Fabric".into()).index(&kinds),
                _ => 2,
            });
            crate::admin::show_all(&a);
            a.set_period(crate::admin::P_MONTH);
            a.invoke_report_changed();
            if extra == "brandin" {
                a.invoke_r_open(0);
            }
        }
        ("reports", "valuation") | ("reports", "yearend") => {
            // `valuation`: today, so the demo shop's stock shows. `yearend`: the default date,
            // the last 31 March, before the demo shop had any stock.
            let a = ui.global::<crate::Admin>();
            a.set_report(4);
            a.set_r_stock(2);
            a.set_r_as_of(if extra == "valuation" { retail_store::clock::display_date(retail_store::clock::today()).into() } else { "".into() });
            a.invoke_report_changed();
            // DOCS_SAMPLE_DIR=<folder> also keeps the A4 PDF to look at.
            if let (Ok(dir), Ok(doc)) = (std::env::var("DOCS_SAMPLE_DIR"), crate::admin::report_doc(ctx)) {
                if let Ok(pdf) = retail_docs::Renderer::new().report(&doc) {
                    let _ = std::fs::write(std::path::Path::new(&dir).join("stock-valuation-demo.pdf"), pdf);
                }
            }
        }
        ("reports", "print") | ("reports", "totals") => {
            // Reports with the Print or save (PDF) button, ending on the day book for the
            // financial year (`totals`: on the balance sheet, whose total lines are shaded).
            // DOCS_SAMPLE_DIR=<folder> keeps each report's A4 PDF to look at.
            let a = ui.global::<crate::Admin>();
            a.set_period(crate::admin::P_YEAR);
            let dir = std::env::var("DOCS_SAMPLE_DIR").ok();
            for (report, acct, sales, book) in [(1, 0, 0, 0), (5, 0, 0, 0), (6, 0, 0, 0), (7, 0, 0, 0), (7, 3, 0, 0), (0, 0, 1, 0), (0, 0, 3, 0), (9, 0, 0, 0), (8, 0, 0, 0)] {
                a.set_report(report);
                a.set_r_acct(acct);
                a.set_r_sales(sales);
                a.set_r_book(book);
                a.invoke_report_changed();
                if let (Some(dir), Ok(doc)) = (&dir, crate::admin::report_doc(ctx)) {
                    if let Ok(pdf) = retail_docs::Renderer::new().report(&doc) {
                        let _ = std::fs::write(std::path::Path::new(dir).join(crate::admin::report_pdf_name(ctx)), pdf);
                    }
                }
            }
            if extra == "totals" {
                a.set_report(6);
                a.invoke_report_changed();
            }
        }
        ("reports", "pack") => {
            // The demo shop's stock all came in today; date the silk weavers' bill (and what
            // was paid with it) to the middle of last March, on the demo database only, so
            // the last financial year has something in it. DOCS_SAMPLE_DIR=<folder> also keeps
            // last year's files to look at.
            let m = ctx.store.borrow().company().map(|c| c.fy_start_month).unwrap_or(4);
            let year_end = crate::admin::last_year_end(retail_store::clock::today(), time::Month::try_from(m).unwrap_or(time::Month::April));
            let back = retail_store::clock::fmt_date(year_end - time::Duration::days(15));
            {
                let st = ctx.store.borrow();
                let bill = "(SELECT id FROM purchase_bills WHERE supplier_bill_no = 'KSW/1187')";
                let _ = st.conn().execute("UPDATE purchase_bills SET bill_date = ?1, received_date = ?1 WHERE supplier_bill_no = 'KSW/1187'", [&back]);
                let _ = st.conn().execute(&format!("UPDATE journals SET date = ?1 WHERE doc_type = 'purchase_bill' AND doc_id = {bill}"), [&back]);
                let _ = st.conn().execute(&format!("UPDATE payments SET date = ?1 WHERE doc_type = 'purchase_bill' AND doc_id = {bill}"), [&back]);
            }
            let a = ui.global::<crate::Admin>();
            a.invoke_yp_show();
            if let Ok(dir) = std::env::var("DOCS_SAMPLE_DIR") {
                let years = crate::year_pack::years(ctx.store.borrow().first_entry_date().ok().flatten(), retail_store::clock::today(), time::Month::try_from(m).unwrap_or(time::Month::April));
                if let Some(y) = years.get(crate::year_pack::default_choice(&years)) {
                    if let Ok(pack) = crate::year_pack::build(&ctx.store.borrow(), y) {
                        let _ = crate::year_pack::write(std::path::Path::new(&dir), &pack);
                    }
                }
            }
        }
        ("reports", "explain") | ("reports", "explaindues") | ("reports", "explainpl") | ("reports", "explainstock") => {
            // What do these numbers mean? `explain`: Discount Watch after two kurtis sold at
            // 35% off with the owner's approval (on the demo database only); `explaindues`:
            // customer dues by age, where nothing stands out; `explainpl`: profit and loss,
            // which has no checks, only meanings.
            let a = ui.global::<crate::Admin>();
            a.set_period(crate::admin::P_TODAY);
            match extra {
                "explain" => {
                    let owner = ctx.actor();
                    let found = ctx.store.borrow().search_variants("kurti", 1).ok().and_then(|v| v.into_iter().next());
                    if let Some(v) = found {
                        let cart = Cart {
                            lines: vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::units(2).0, discount: CartDiscount::Percent(3_500), rate_override_bps: None }],
                            discount_reason: "Festival offer".into(),
                            ..Default::default()
                        };
                        let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total);
                        if let Ok(total) = total {
                            let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO,
                                payments: vec![(PaymentMode::Cash, total)],
                                client_key: new_client_key(),
                                stock_override: Some(retail_store::sales::OwnerOverride { owner: owner.clone(), reason: "Festival offer".into() }),
                                tailoring_order_id: None,
                                advance_applied: Paise::ZERO,
                            };
                            let _ = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &co);
                        }
                    }
                    a.set_report(1);
                    a.set_r_tops(false);
                    a.set_r_group(0);
                }
                "explaindues" => {
                    a.set_report(7);
                    a.set_r_acct(1);
                }
                "explainstock" => {
                    // Seven sizes sold one more than the shop had, with the owner's approval,
                    // so stock on hand has more below zero than the dialog lists.
                    let owner = ctx.actor();
                    let found = ctx.store.borrow().search_variants("", 7).unwrap_or_default();
                    let cart = Cart {
                        lines: found
                            .iter()
                            .map(|v| CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: (v.on_hand + Qty::ONE).0, discount: CartDiscount::None, rate_override_bps: None })
                            .collect(),
                        ..Default::default()
                    };
                    let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total);
                    if let Ok(total) = total {
                        let co = Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO,
                            payments: vec![(PaymentMode::Cash, total)],
                            client_key: new_client_key(),
                            stock_override: Some(retail_store::sales::OwnerOverride { owner: owner.clone(), reason: "Sold before the vendor bill was entered".into() }),
                            tailoring_order_id: None,
                            advance_applied: Paise::ZERO,
                        };
                        let _ = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &co);
                    }
                    a.set_report(4);
                    a.set_r_stock(0);
                }
                _ => a.set_report(5),
            }
            a.invoke_report_changed();
            a.invoke_ex_show();
        }
        ("customers", "import") | ("vendors", "import") => {
            // A customers file with one already in the shop, or a vendors file with a row to fix.
            let (k, text) = if page == "customers" {
                (0, "name,mobile,area,birthday,old dues\nKavya Shetty,9845100200,Gokulam,12 Mar,1200\nPriya Nayak,9845100300,Vijayanagar,,\nLakshmi R,9845012345,,,800\n")
            } else {
                (1, "name,state,payment days,old dues\nKanchi Silks,Tamil Nadu,45,48000\nBombay Dyeing,,30,\nRaymond,Maharashtra,thirty,\n")
            };
            crate::people::check_party_text(ctx, k, text.to_string());
        }
        ("backup", "cloud") | ("backup", "cloudsetup") | ("backup", "cloudnewkey") | ("backup", "cloudcheck") | ("backup", "cloudbehind") | ("backup", "cloudoff") | ("home", "cloudkey") => {
            // Cloud backup (PRD §20.2, B1): on, with a locked copy in a made-up OneDrive folder;
            // the window that turns it on; the key check that worked; a copy ten days behind
            // and a key not checked for four months; and asking before turning it off. Turning
            // it on is not offered to shops yet (the phone app will keep the key), so these
            // scenes offer it.
            ui.global::<crate::Cloud>().set_offered(true);
            let owner = ctx.actor();
            let dir = std::env::temp_dir().join("local-retail-demo").join("OneDrive").join("Local Retail backups");
            let _ = std::fs::remove_dir_all(&dir);
            if extra == "cloudsetup" {
                crate::ctx::go(ctx, page);
                crate::cloud::open_setup(ctx, false);
            } else {
                let _ = std::fs::create_dir_all(&dir);
                let key = retail_store::cloud::new_key();
                let _ = ctx.store.borrow_mut().turn_on_cloud_backup(&owner, &dir, &key.secret, &key.lock);
                let main = crate::admin::demo_backup_dir(ctx);
                let made = ctx.store.borrow_mut().backup_now(&main, "manual");
                if let Ok(b) = made {
                    crate::cloud::copy_after(ctx, &b, false, crate::cloud::When::Now);
                }
                if extra == "cloudbehind" || extra == "cloudkey" {
                    let c = ctx.store.borrow();
                    let _ = c.conn().execute("UPDATE backups SET at = datetime(at, '-10 days') WHERE place = 'cloud'", []);
                    let _ = c.conn().execute("UPDATE settings SET value = date(value, '-120 days') WHERE key IN ('backup.cloud_key_made', 'backup.cloud_key_checked')", []);
                    let _ = c.conn().execute("INSERT INTO backups(at, kind, path, size_bytes, verified, error, place) VALUES (datetime('now', '-2 days'), 'automatic', '', 0, 0, 'the cloud folder is not there (is OneDrive or Google Drive still on this computer?)', 'cloud')", []);
                }
                crate::ctx::go(ctx, page);
                match extra {
                    "cloudnewkey" => crate::cloud::open_setup(ctx, true),
                    "cloudcheck" => crate::cloud::demo_checked(ctx),
                    "cloudoff" => ui.global::<crate::Cloud>().set_off_open(true),
                    _ => {}
                }
            }
        }
        ("backup", "second") | ("backup", "behind") | ("home", "behind") => {
            // A second backup folder with a checked copy, or one whose last copy is ten days old.
            let dir = std::env::temp_dir().join("local-retail-demo").join("pen-drive");
            crate::admin::set_second_dir(ctx, Some(dir));
            if extra == "behind" {
                let _ = ctx.store.borrow().conn().execute("UPDATE backups SET at = datetime(at, '-10 days') WHERE place = 'second'", []);
                crate::admin::backup_now(ctx, "automatic");
                let _ = ctx.store.borrow().conn().execute("DELETE FROM backups WHERE place = 'second' AND at > datetime('now', '-1 day')", []);
            }
            crate::ctx::go(ctx, page);
        }
        ("settings", "catbudget") | ("reports", "dwcat") => {
            // Item budgets (PRD §12): Kurti by amount, Saree by share of sales.
            let owner = ctx.actor();
            let _ = ctx.store.borrow_mut().set_category_budget(&owner, "Kurti", rs(1_000), 0);
            let _ = ctx.store.borrow_mut().set_category_budget(&owner, "Saree", Paise::ZERO, 800);
            if page == "settings" {
                crate::budget::refresh_categories(ctx);
                settings_section(ctx, 3, -330.0);
            } else {
                let a = ui.global::<crate::Admin>();
                a.set_report(1);
                a.set_r_tops(false);
                a.set_r_group(2 + retail_store::cuts::ItemCut::Name.index(&[]));
                a.set_period(crate::admin::P_YEAR);
                a.invoke_report_changed();
            }
        }
        ("settings", "sales") | ("settings", "plan") | ("bill", "sale") | ("settings", "calendar") | ("settings", "planclash") | ("settings", "testbill") => {
            // Scheduled sales: 20% off Sarees this week with a bill made in it, and a
            // shop-wide sale planned for later; or the plan dialog checking one.
            let owner = ctx.actor();
            let t = retail_store::clock::today();
            let sarees = retail_store::campaigns::SaleTerms {
                name: "Wedding season".into(),
                starts: t,
                ends: t + time::Duration::days(6),
                off: retail_store::campaigns::SaleOff::Percent(2_000),
                scope: retail_store::campaigns::SaleScope::Item("Saree".into()),
                stack: false,
                review: None,
                min_pieces: 1,
                min_spend: retail_domain::Paise::ZERO,
                plan: Default::default(),
            };
            if extra != "plan" && extra != "testbill" {
                let _ = ctx.store.borrow_mut().approve_sale(&owner, &sarees);
                let later = retail_store::campaigns::SaleTerms {
                    name: "Diwali sale".into(),
                    starts: t + time::Duration::days(20),
                    ends: t + time::Duration::days(26),
                    off: retail_store::campaigns::SaleOff::Amount(rs(100)),
                    scope: retail_store::campaigns::SaleScope::All,
                    stack: true,
                    review: None,
                    min_pieces: 1,
                    min_spend: retail_domain::Paise::ZERO,
                    plan: Default::default(),
                };
                let _ = ctx.store.borrow_mut().approve_sale(&owner, &later);
            }
            if extra == "calendar" {
                // The year's sales (Promotion PRD §11.3): a weekend offer on the same sarees as the
                // Wedding season (Demo Silks' sarees have no brand), a review day, and a sale that
                // ended today.
                let base = sarees.clone();
                let weekend = retail_store::campaigns::SaleTerms { name: "Weekend silk offer".into(), starts: t + time::Duration::days(2), ends: t + time::Duration::days(3), off: retail_store::campaigns::SaleOff::Percent(1_000), scope: retail_store::campaigns::SaleScope::Item("Saree".into()), ..base.clone() };
                let _ = ctx.store.borrow_mut().approve_sale(&owner, &weekend);
                let season = retail_store::campaigns::SaleTerms { name: "End of season".into(), starts: t + time::Duration::days(60), ends: t + time::Duration::days(80), review: Some(t + time::Duration::days(70)), off: retail_store::campaigns::SaleOff::Percent(1_500), scope: retail_store::campaigns::SaleScope::Brand("Demo Formal".into()), ..base.clone() };
                let _ = ctx.store.borrow_mut().approve_sale(&owner, &season);
                let kurti = retail_store::campaigns::SaleTerms { name: "Kurti week".into(), ends: t + time::Duration::days(5), off: retail_store::campaigns::SaleOff::Percent(1_000), scope: retail_store::campaigns::SaleScope::Item("Kurti".into()), ..base };
                let id = ctx.store.borrow_mut().approve_sale(&owner, &kurti);
                if let Ok(id) = id {
                    let _ = ctx.store.borrow_mut().end_sale(&owner, id);
                }
            }
            let found = ctx.store.borrow().search_variants("printed cotton saree", 1).ok().and_then(|v| v.into_iter().next());
            if page == "bill" {
                if let (Some(v), Some(st)) = (found, ctx.bill_state.borrow().clone()) {
                    let kurti = ctx.store.borrow().search_variants("kurti teal", 1).ok().and_then(|v| v.into_iter().next());
                    let mut lines = vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }];
                    if let Some(k) = kurti {
                        lines.push(CartLine { variant_id: Some(k.variant_id), description: k.display_name(), hsn: k.hsn.clone(), is_service: false, unit_price: k.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None });
                    }
                    crate::bill::load_cart(ctx, &st, Cart { lines, ..Default::default() });
                }
                return;
            }
            if let Some(v) = found {
                let cart = Cart { lines: vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }], ..Default::default() };
                let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total).unwrap_or_default();
                let checkout = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
                if extra != "plan" && extra != "testbill" {
                    let _ = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &checkout);
                }
            }
            crate::ctx::go(ctx, "offers");
            if extra == "planclash" {
                // A new sale on sarees during the Wedding season: only one goes on a piece.
                crate::campaigns::open_plan(ctx);
                let p = ui.global::<crate::Promo>();
                p.set_name("Saree days".into());
                p.set_off_value("10".into());
                p.set_ends(retail_store::clock::display_date(t + time::Duration::days(3)).into());
                p.set_scope_kind(1);
                p.invoke_scope_changed();
                let silk = (0..slint::Model::row_count(&p.get_scope_values())).find(|i| slint::Model::row_data(&p.get_scope_values(), *i).is_some_and(|x| x == "Saree")).unwrap_or(0);
                p.set_scope_value(silk as i32);
                p.invoke_changed();
            }
            if extra == "plan" || extra == "testbill" {
                crate::campaigns::open_plan(ctx);
                let p = ui.global::<crate::Promo>();
                p.set_name("Wedding season".into());
                p.set_off_value("20".into());
                p.set_scope_kind(1);
                p.invoke_scope_changed();
                let sarees = (0..slint::Model::row_count(&p.get_scope_values())).find(|i| slint::Model::row_data(&p.get_scope_values(), *i).is_some_and(|x| x == "Saree")).unwrap_or(0);
                p.set_scope_value(sarees as i32);
                p.invoke_changed();
                if extra == "testbill" {
                    // Try on a bill… (Promotion PRD §6 step 9): two sarees and a kurti.
                    crate::test_bill::open(ctx, false);
                    for q in ["mysore silk", "printed cotton saree", "kurti teal l"] {
                        crate::test_bill::add_found(ctx, q);
                    }
                }
            }
        }
        ("settings", "tags") | ("settings", "tagbar") | ("settings", "tagerror") => {
            // Tag design (PRD §7.3): the shop's 50.8 × 24 mm stickers with a QR code and the test
            // tag scanned; a barcode two across, upside down; and three 60 mm labels, too wide.
            crate::tags::open(ctx);
            let t = ui.global::<crate::Tags>();
            t.invoke_preset(0);
            match extra {
                "tagbar" => {
                    t.set_code(1);
                    t.set_across(1);
                    t.set_gap("3".into());
                    t.set_upside_down(true);
                    t.invoke_changed();
                }
                "tagerror" => {
                    t.set_across(2);
                    t.set_width("60".into());
                    t.invoke_changed();
                }
                _ => {
                    t.set_scan(crate::tags::TEST_CODE.into());
                    t.invoke_scan_done(crate::tags::TEST_CODE.into());
                    // Section and Fabric ticked: one line under size and colour.
                    let m = t.get_extras();
                    use slint::Model;
                    for i in 0..m.row_count() {
                        if m.row_data(i).is_some_and(|x| x.key == "section" || x.key == "other:fabric") {
                            t.invoke_toggle_extra(i as i32, true);
                        }
                    }
                }
            }
        }
        ("settings", "oldrecords") | ("settings", "oldpreview") => {
            // Settings → Old program's records, brought in, scrolled into view; or the preview
            // of a records file about to be brought in.
            if extra == "oldpreview" {
                let dir = std::env::temp_dir().join("local-retail-demo");
                let _ = std::fs::create_dir_all(&dir);
                let file = dir.join("sample.oldrecords");
                let rec = match std::env::var("LR_OLD_RECORDS") {
                    Ok(p) => retail_store::old_records::read_file(std::path::Path::new(&p)).unwrap_or_else(|_| sample_old_records(retail_store::clock::today())),
                    Err(_) => sample_old_records(retail_store::clock::today()),
                };
                let _ = retail_store::old_records::write_file(&file, &rec);
                std::mem::forget(crate::old_records::preview_file(ctx, file));
            } else {
                bring_in_old_records(ctx);
                settings_section(ctx, 6, -240.0);
            }
        }
        ("bills", "old") | ("bills", "oldbill") => {
            // Bills → Old program, and one old bill opened.
            bring_in_old_records(ctx);
            let p = ui.global::<crate::People>();
            p.set_bill_range(4);
            p.invoke_bills_changed();
            if extra == "oldbill" {
                let first = slint::Model::row_data(&p.get_bills(), 0).map(|r| r.id);
                if let Some(id) = first {
                    p.invoke_open_bill(id);
                }
            }
        }
        ("reports", "alltime") | ("reports", "dates") | ("reports", "datesbad") | ("reports", "topalltime") | ("reports", "daysalltime") => {
            // Lifetime sales (PRD §19.5): Sales by brand over all time, with the old program's
            // records in and three bills moved into the last financial year so each brand
            // shows its years; Choose dates over the last year; a day that is not a date;
            // Top customers and Sales by day over all time.
            bring_in_old_records(ctx);
            {
                let s = ctx.store.borrow();
                let ids: Vec<i64> = s.conn().prepare("SELECT id FROM sales_invoices WHERE status = 'final' ORDER BY id LIMIT 3").and_then(|mut st| st.query_map([], |r| r.get(0))?.collect()).unwrap_or_default();
                for id in ids {
                    let _ = s.conn().execute("UPDATE sales_invoices SET date = date(date, '-300 day') WHERE id = ?1", [id]);
                    let _ = s.conn().execute("UPDATE journals SET date = date(date, '-300 day') WHERE doc_type = 'sale' AND doc_id = ?1", [id]);
                    let _ = s.conn().execute("UPDATE payments SET date = date(date, '-300 day') WHERE doc_type = 'sale' AND doc_id = ?1", [id]);
                }
            }
            let a = ui.global::<crate::Admin>();
            let t = retail_store::clock::today();
            a.set_report(0);
            a.set_r_sales(match extra {
                "topalltime" => crate::admin::S_CUSTOMERS,
                "daysalltime" => crate::admin::S_DAYS,
                _ => crate::admin::S_ITEMS,
            });
            a.set_r_span(crate::admin::SPAN_DAY);
            a.set_r_cust(1);
            a.set_r_cut(2);
            crate::admin::show_all(&a);
            match extra {
                "dates" => {
                    a.set_r_from(retail_store::clock::display_date(t - time::Duration::days(365)).into());
                    a.set_r_to(retail_store::clock::display_date(t).into());
                    a.set_period(crate::admin::P_DATES);
                }
                "datesbad" => {
                    a.set_r_from("31-02-2026".into());
                    a.set_r_to(retail_store::clock::display_date(t).into());
                    a.set_period(crate::admin::P_DATES);
                }
                _ => a.set_period(crate::admin::P_ALL),
            }
            a.invoke_report_changed();
        }
        ("reports", "byyear") | ("reports", "byyearsame") | ("reports", "oldmonths") | ("reports", "oldpurchases") => {
            // Sales by year, the same days of each year, a past year by month, and Purchases
            // by vendor with the old program's vendor bills.
            bring_in_old_records(ctx);
            let a = ui.global::<crate::Admin>();
            a.set_report(if extra == "oldpurchases" { crate::admin::R_PURCHASES } else { 0 });
            a.set_r_sales(0);
            a.set_r_purch(0);
            a.set_r_span(match extra {
                "oldmonths" => crate::admin::SPAN_MONTH,
                "oldpurchases" => crate::admin::SPAN_DAY,
                _ => crate::admin::SPAN_YEAR,
            });
            a.set_r_same_days(extra == "byyearsame");
            a.set_r_year(1);
            a.set_period(crate::admin::P_YEAR);
            a.invoke_report_changed();
        }
        ("settings", "panel") => {
            // Opening balances, in Starting out.
            settings_section(ctx, 6, 0.0);
        }
        ("settings", "screensize") => {
            // Screen size for the whole shop at its smallest (the user, 2026-12-06).
            let _ = ctx.store.borrow_mut().set_setting("ui.zoom", "80");
            crate::admin::refresh_settings(ctx);
            crate::admin::apply_zoom(ctx);
            settings_section(ctx, 7, 0.0);
        }
        ("settings", "easier") => {
            // Easier to see: bigger text, high contrast, less movement.
            settings_section(ctx, 7, 0.0);
        }
        ("settings", "opening") => {
            // Opening balances with the drawer's cash corrected, waiting to be confirmed.
            let o = ui.global::<crate::Opening>();
            o.invoke_set_amount(retail_domain::accounting::acct::CASH.into(), "8500".into());
            o.invoke_review();
        }
        ("reports", "budget") | ("home", "budget") | ("settings", "budget") => {
            // The yearly discount budget (PRD §12): set so the demo shop's discount fills about
            // two thirds of it (Discount Watch, Settings), or 92% (Home's warning).
            let owner = ctx.actor();
            let used = ctx.store.borrow().discount_budget_status(retail_store::clock::today()).map(|s| s.used()).unwrap_or_default();
            let share = if page == "home" { 92 } else { 66 };
            let amount = Paise((used.0 * 100 / share + 99) / 100 * 100);
            let budget = retail_store::budget::DiscountBudget { amount, pct_bps: if page == "settings" { 500 } else { 0 }, ..Default::default() };
            let _ = ctx.store.borrow_mut().set_discount_budget(&owner, &budget);
            match page {
                "reports" => {
                    let a = ui.global::<crate::Admin>();
                    a.set_report(1);
                    a.set_r_group(0);
                    a.set_period(crate::admin::P_YEAR);
                    a.invoke_report_changed();
                }
                _ => crate::ctx::go(ctx, page),
            }
        }
        ("reports", "dwbrand") | ("reports", "dwin") | ("reports", "stockbrand") | ("reports", "stockin") | ("reports", "lowbrand") | ("reports", "valin") => {
            // Group by on Discount Watch and the stock reports (PRD §19.5): by brand, the first
            // brand opened (`dwin`, `stockin`), items running low by brand, and Value on a date
            // today with its first section opened (`valin`).
            let a = ui.global::<crate::Admin>();
            crate::admin::show_all(&a);
            a.set_period(crate::admin::P_MONTH);
            if extra.starts_with("dw") {
                a.set_report(1);
                a.set_r_tops(false);
                a.set_r_group(4);
            } else {
                a.set_report(4);
                a.set_r_stock(if extra == "valin" { 2 } else { 0 });
                a.set_r_stock_cut(2);
                a.set_r_low_only(extra == "lowbrand");
                a.set_r_as_of(retail_store::clock::display_date(retail_store::clock::today()).into());
            }
            a.invoke_report_changed();
            if extra.ends_with("in") {
                a.invoke_r_open(0);
            }
        }
        ("reports", "slow") | ("reports", "slowbrand") | ("reports", "clear") => {
            // The silk weavers' sarees, 120 days in the shop with no sale; `clear` makes every
            // vendor bill that old, for a long list, and plans a clearance sale on them
            // (Promotion PRD §5.7).
            age_silk_bill(ctx);
            if extra == "clear" {
                let back = retail_store::clock::fmt_date(retail_store::clock::today() - time::Duration::days(120));
                let st = ctx.store.borrow();
                let _ = st.conn().execute("UPDATE purchase_bills SET bill_date = ?1, received_date = ?1", [&back]);
                let _ = st.conn().execute("UPDATE journals SET date = ?1 WHERE doc_type = 'purchase_bill'", [&back]);
            }
            let a = ui.global::<crate::Admin>();
            a.set_report(4);
            a.set_r_stock(3);
            a.set_r_slow(1);
            a.set_r_stock_cut(if extra == "slowbrand" { 2 } else { crate::admin::CUT_VARIANT });
            a.invoke_report_changed();
            if extra == "clear" {
                crate::campaigns::open_clearance(ctx);
            }
        }
        ("settings", "clearsale") | ("settings", "clearchange") | ("home", "review") | ("home", "salesreview") => {
            // A clearance sale on the slow sarees, a saree sold in it, and its review day
            // today: the Sales for customers row, Change… going deeper, Home's reminder, and
            // the reminder opening Settings at the panel.
            age_silk_bill(ctx);
            let owner = ctx.actor();
            let t = retail_store::clock::today();
            let items = ctx.store.borrow().clearance_candidates(t, 90, None, 2_000).unwrap_or_default();
            let pick: Vec<retail_store::campaigns::SaleItem> = items.iter().filter(|i| i.off_bps > 0).map(|i| retail_store::campaigns::SaleItem { variant_id: i.variant_id, off_bps: i.off_bps }).collect();
            let terms = retail_store::campaigns::SaleTerms {
                name: "Clearance sale".into(),
                starts: t,
                ends: t + time::Duration::days(29),
                off: retail_store::campaigns::SaleOff::Percent(2_000),
                scope: retail_store::campaigns::SaleScope::Items(pick.clone()),
                stack: false,
                review: Some(t),
                min_pieces: 1,
                min_spend: retail_domain::Paise::ZERO,
                plan: Default::default(),
            };
            let id = ctx.store.borrow_mut().approve_sale(&owner, &terms).ok();
            if let Some(first) = pick.first().and_then(|i| ctx.store.borrow().variant(i.variant_id).ok()) {
                let cart = Cart { lines: vec![CartLine { variant_id: Some(first.variant_id), description: first.display_name(), hsn: first.hsn.clone(), is_service: false, unit_price: first.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }], ..Default::default() };
                let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total).unwrap_or_default();
                let checkout = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
                let _ = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &checkout);
            }
            match (page, extra) {
                ("home", "review") => crate::ctx::go(ctx, "home"),
                ("home", _) => ui.global::<crate::Home>().invoke_open("sales".into()),
                _ => {
                    crate::ctx::go(ctx, "offers");
                    if let (Some(id), "clearchange") = (id, extra) {
                        crate::campaigns::open_change(ctx, id);
                        let p = ui.global::<crate::Promo>();
                        p.set_most("40".into());
                        p.invoke_most_changed();
                    }
                }
            }
        }
        ("money", "closing") | ("money", "confirm") | ("money", "closed") => {
            // ₹50 short; keep ₹500 for tomorrow and the owner takes the rest home.
            let a = ui.global::<crate::Admin>();
            let expected = ctx.store.borrow().expected_cash().unwrap_or_default();
            a.set_cl_counted((expected - retail_domain::Paise::from_rupees(50)).to_plain().into());
            a.set_cl_keep("500".into());
            a.set_cl_rest(0);
            a.set_cl_note("Counted twice".into());
            a.invoke_cl_edited();
            if extra != "closing" {
                a.invoke_cl_review();
            }
            if extra == "closed" {
                a.invoke_close_day();
            }
        }
        // Part paid: cash below the total, ticked, asking who pays the rest, split, saved, and
        // the bill open again; "qrediting" is a bill whose QR nobody has paid yet. On Bills:
        // the list, the bill with money left, Collect, and all of it paid.
        ("bill", "partcash" | "partpaid" | "partwho" | "partsplit" | "partdone" | "partediting" | "qrediting") | ("bills", "partlist" | "part" | "collect" | "partprinted" | "partfull" | "partfullprinted" | "whose" | "whosefind" | "whoseother" | "whosenew" | "whosewalkin" | "whosestuck" | "whosepaid" | "whoseover" | "whoselong" | "whosedone") => {
            let Some(state) = ctx.bill_state.borrow().clone() else { return };
            crate::ctx::go(ctx, "bill");
            for q in ["kurti teal", "saree red"] {
                if let Some(v) = ctx.store.borrow().search_variants(q, 1).unwrap_or_default().first() {
                    crate::bill::add_after_new_product(ctx, &state, v.variant_id);
                }
            }
            let b = ui.global::<crate::Bill>();
            let p = ui.global::<crate::People>();
            let newest = || ctx.store.borrow().invoices("", None, None, 1).ok().and_then(|v| v.first().map(|i| i.id as i32)).unwrap_or(0);
            if extra == "qrediting" {
                b.set_walk_in(true);
                b.set_pay_mode(1);
                b.invoke_payment_changed();
                b.invoke_print_with_qr();
                b.invoke_new_bill();
                p.invoke_open_bill(newest());
                return p.invoke_edit_bill();
            }
            if extra != "partwho" {
                b.set_cust_phone("9845012345".into());
                b.invoke_customer_phone_changed("9845012345".into());
                b.invoke_customer_save();
            }
            b.set_cash_given("500".into());
            b.invoke_cash_changed();
            if extra == "partcash" {
                return;
            }
            b.set_part_paid(true);
            b.invoke_part_paid_changed();
            if extra == "partsplit" {
                b.set_pay_mode(3);
                b.set_split_cash("300".into());
                b.set_split_card("200".into());
                b.invoke_payment_changed();
            }
            if extra == "partwho" {
                b.set_ask_who(true);
                ui.global::<crate::Nav>().invoke_go("bill-customer".into());
            }
            if matches!(extra, "partpaid" | "partwho" | "partsplit") {
                return;
            }
            b.invoke_finish();
            if extra == "partdone" {
                return;
            }
            b.invoke_new_bill();
            let id = newest();
            if extra == "partediting" {
                p.invoke_open_bill(id);
                return p.invoke_edit_bill();
            }
            crate::ctx::go(ctx, "bills");
            p.invoke_bills_changed();
            if extra == "partlist" {
                return;
            }
            p.invoke_open_bill(id);
            // Change customer: the name corrected, someone found, chosen, or new, a bill of a
            // walk-in, one that cannot move, one that takes them past their limit (as staff see
            // it), a very long name, and the bill afterwards.
            if extra.starts_with("whose") {
                let w = ui.global::<crate::Whose>();
                if extra == "whosewalkin" {
                    let walk_in = ctx.store.borrow().invoices("Walk-in", None, None, 1).unwrap_or_default();
                    if let Some(i) = walk_in.first() {
                        p.invoke_open_bill(i.id as i32);
                    }
                }
                if extra == "whosestuck" {
                    // All but ₹100 of what she owes, paid on her account.
                    let owes = ctx.store.borrow().customer_by_phone("9845012345").ok().flatten();
                    if let Some(x) = owes {
                        p.invoke_collect(x.id as i32);
                        p.set_collect_amount(retail_domain::Paise(x.dues.0 - 100_00).to_plain().into());
                        p.invoke_save_collect();
                        p.invoke_open_bill(id);
                    }
                }
                if extra == "whosepaid" {
                    p.invoke_bd_collect();
                    p.invoke_save_collect();
                }
                if extra == "whoseover" {
                    let owner = ctx.actor();
                    let _ = ctx.store.borrow_mut().set_usual_credit_limit(&owner, Some(retail_domain::Paise::from_rupees(500)));
                    ui.global::<crate::App>().set_is_owner(false);
                }
                p.invoke_bd_change_customer();
                if extra == "whoselong" {
                    w.set_name("Lakshmi Venkataramana Subramaniam Rao Of Gokulam Third Stage Extension Behind The Temple".into());
                    return w.invoke_save(false);
                }
                if extra == "whosepaid" {
                    // Nothing left to pay: it can be nobody's by name.
                    return w.set_choice(2);
                }
                if extra != "whose" {
                    w.set_choice(1);
                }
                let typed = match extra {
                    "whosefind" => "988",
                    "whoseother" | "whoseover" | "whosedone" => "9880011223",
                    "whosenew" => "9876500011",
                    _ => return,
                };
                w.set_find(typed.into());
                w.invoke_find_edited(typed.into());
                if matches!(extra, "whoseother" | "whoseover") {
                    w.invoke_find_enter(typed.into());
                }
                if extra == "whosenew" {
                    w.set_new_name("Anita Kulkarni".into());
                }
                if extra == "whosedone" {
                    w.invoke_save(false);
                }
                return;
            }
            if extra != "part" && extra != "partprinted" {
                p.invoke_bd_collect();
            }
            if extra.starts_with("partfull") {
                p.set_collect_mode(1);
                p.invoke_save_collect();
            }
            if extra.ends_with("printed") {
                p.set_bd_view(1);
                p.invoke_bd_view_changed();
            }
        }
        ("bill", "upi") | ("bill", "qr") | ("bill", "qrdone") => {
            // Three items paid by UPI: the QR on screen, or the bill printed with a QR and
            // waiting for the money.
            let state = ctx.bill_state.borrow().clone();
            let Some(state) = state else { return };
            for q in ["kurti teal", "trouser grey 32"] {
                if let Some(v) = ctx.store.borrow().search_variants(q, 1).unwrap_or_default().first() {
                    crate::bill::add_after_new_product(ctx, &state, v.variant_id);
                }
            }
            let b = ui.global::<crate::Bill>();
            b.set_pay_mode(1);
            b.invoke_payment_changed();
            match extra {
                "qr" => b.invoke_show_qr(),
                "qrdone" => b.invoke_print_with_qr(),
                _ => {}
            }
        }
        ("home", "waiting") | ("home", "received") | ("home", "notpaid") | ("money", "waiting") => {
            // Two bills printed with a UPI QR: one walk-in, one for Lakshmi.
            let owner = ctx.actor();
            for (q, customer) in [("kurti teal", None), ("trouser grey 32", Some(("Lakshmi Rao", "9845012345")))] {
                let Some(v) = ctx.store.borrow().search_variants(q, 1).unwrap_or_default().into_iter().next() else { continue };
                let cart = Cart {
                    lines: vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }],
                    customer: customer.map(|(n, p)| CartCustomer { name: n.into(), phone: p.into(), ..Default::default() }),
                    ..Default::default()
                };
                let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total).unwrap_or_default();
                let co = Checkout { upi_id: None, upi_waiting: total, payments: vec![], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
                let _ = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &co);
            }
            crate::ctx::go(ctx, page);
            let waits = ctx.store.borrow().upi_waiting().unwrap_or_default();
            let u = ui.global::<crate::Upi>();
            match extra {
                "received" => u.invoke_received(waits[0].id as i32),
                "notpaid" => {
                    u.invoke_not_paid(waits[0].id as i32);
                    u.set_np_how(3);
                }
                _ if page == "home" => u.invoke_open_waiting(),
                _ => {}
            }
        }
        ("settings", "testqr") | ("settings", "addupi") | ("settings", "bank") => {
            let u = ui.global::<crate::Upi>();
            let id = ctx.store.borrow().default_upi_id().ok().flatten().map(|u| u.id).unwrap_or(0);
            match extra {
                "testqr" => u.invoke_test_qr(id as i32),
                "addupi" => {
                    let bank = ctx.store.borrow().bank_accounts().ok().and_then(|b| b.get(1).map(|b| b.id)).unwrap_or(0);
                    u.invoke_add_id(bank as i32);
                    u.set_id_upi("demosilks@hdfcbank".into());
                }
                _ => {
                    let bank = ctx.store.borrow().bank_accounts().ok().and_then(|b| b.first().map(|b| b.id)).unwrap_or(0);
                    u.invoke_edit_bank(bank as i32);
                }
            }
        }
        ("bill", "approve" | "approvereason" | "ownerdiscount" | "pending" | "waiting" | "queued") => {
            if extra != "ownerdiscount" {
                prepare_snapshot(ctx, page, "employee");
            }
            let state = ctx.bill_state.borrow().clone();
            let Some(state) = state else { return };
            if let Some(v) = ctx.store.borrow().search_variants("kurti teal", 1).unwrap_or_default().first() {
                crate::bill::add_after_new_product(ctx, &state, v.variant_id);
            }
            let b = ui.global::<crate::Bill>();
            b.set_walk_in(true);
            b.set_discount_open(true);
            b.set_bill_discount("60%".into());
            b.invoke_apply_discount();
            let phone = matches!(extra, "pending" | "waiting" | "queued");
            if extra == "queued" {
                ui.global::<crate::Phones>().set_can_queue(true);
            } else if phone {
                ui.global::<crate::Phones>().set_reviewers(1);
            }
            b.invoke_finish();
            if extra == "ownerdiscount" { return; }
            if phone {
                b.invoke_review("ask".into());
                if extra == "pending" {
                    b.invoke_review("hold".into());
                    let next = ctx.store.borrow().search_variants("shirt", 1).unwrap_or_default();
                    if let Some(v) = next.first() {
                        crate::bill::add_after_new_product(ctx, &state, v.variant_id);
                    }
                    b.invoke_open_held();
                }
                return;
            }
            let app = ui.global::<crate::App>();
            if extra == "approve" {
                app.set_pin_entry("25".into());
            } else {
                // OK pressed with the PIN typed but no reason written.
                app.set_pin_entry("2580".into());
                app.invoke_pin_submitted("2580".into());
            }
        }
        ("bill", "short") => {
            // Lines the owner has to approve: more than in stock, and a price below the safe price.
            let state = ctx.bill_state.borrow().clone();
            let Some(state) = state else { return };
            for q in ["saree maroon", "kurti teal"] {
                if let Some(v) = ctx.store.borrow().search_variants(q, 1).unwrap_or_default().first() {
                    crate::bill::add_after_new_product(ctx, &state, v.variant_id);
                }
            }
            let b = ui.global::<crate::Bill>();
            b.invoke_set_qty(0, "40".into());
            b.invoke_set_discount(1, "60%".into());
        }
        ("bill", "custfind") | ("bill", "custnew") | ("bill", "askwho") | ("bill", "walkin") => {
            // The customer bar: a mobile typed part way and the customers it finds; a whole
            // mobile no customer has, to add with a name; Finish asking who the bill is for.
            let b = ui.global::<crate::Bill>();
            let typed = match extra { "custfind" => "98450", "custnew" => "9876500999", _ => "" };
            b.set_cust_search(typed.into());
            b.invoke_customer_typed(typed.into());
            if extra == "askwho" {
                b.set_ask_who(true);
            }
            b.set_walk_in(extra == "walkin");
            ui.global::<crate::Nav>().invoke_go(if extra == "custfind" { "bill-customer".into() } else { "bill-scan".into() });
        }
        ("bill", "compempty") => {
            // A new bill in a composition shop, before its first item: no GST lines.
            let owner = ctx.actor();
            let _ = ctx.store.borrow_mut().set_gst_scheme(&owner, retail_domain::gst::GstScheme::Composition, "", true);
            crate::ctx::go(ctx, "bill");
        }
        ("bill", "demo") | ("bill", "search") | ("bill", "done") | ("bill", "composition") | ("bill", "long") => {
            if extra == "long" {
                // An item whose name is longer than the Item column: it takes a second line.
                let owner = ctx.actor();
                use retail_store::details::Detail;
                let mut st = ctx.store.borrow_mut();
                for (d, v) in [(Detail::Brand, "Jockey"), (Detail::Item, "Vest"), (Detail::Model("Jockey".into()), "RN Underwear 8820 Round Neck Sleeveless"), (Detail::Size, "M")] {
                    let _ = st.add_detail_value(&owner, d, v);
                }
                let input = retail_store::catalog::ProductInput {
                    item: "Vest".into(),
                    model: "RN Underwear 8820 Round Neck Sleeveless".into(),
                    brand: "Jockey".into(),
                    kind: retail_store::catalog::ProductKind::Garment,
                    hsn: "610910".into(),
                    unit: "PCS".into(),
                    variants: vec![retail_store::catalog::VariantInput { size: "M".into(), price: Paise::from_rupees(499), mrp: Paise::from_rupees(499), ..Default::default() }],
                    ..Default::default()
                };
                let _ = st.create_product(&owner, &input);
            }
            if extra == "composition" {
                // The counter of a composition shop: no GST lines.
                let owner = ctx.actor();
                let _ = ctx.store.borrow_mut().set_gst_scheme(&owner, retail_domain::gst::GstScheme::Composition, "", true);
            }
            let state = ctx.bill_state.borrow().clone();
            let Some(state) = state else { return };
            // A finished bill leaves out the saree that is out of stock, which asks for the
            // owner's PIN.
            let items: &[(&str, usize)] = if extra == "long" {
                &[("jockey 8820", 1), ("kurti teal", 2)]
            } else if extra == "done" { &[("kurti teal", 2), ("trouser grey 32", 1)] } else { &[("saree mysore", 1), ("kurti teal", 2), ("trouser grey 32", 1)] };
            for &(q, n) in items {
                let found = ctx.store.borrow().search_variants(q, 1).unwrap_or_default();
                for _ in 0..n {
                    if let Some(v) = found.first() {
                        crate::bill::add_after_new_product(ctx, &state, v.variant_id);
                    }
                }
            }
            if extra == "search" {
                let b = ui.global::<crate::Bill>();
                b.set_scan_text("kurti".into());
                b.invoke_search_changed("kurti".into());
            }
            if extra == "done" {
                ui.global::<crate::Bill>().invoke_finish();
            }
        }
        ("bill", "exchange") | ("bill", "editing") | ("returns", "credits") | ("bill", "exchangecomp") => {
            if extra == "exchangecomp" {
                let owner = ctx.actor();
                let _ = ctx.store.borrow_mut().set_gst_scheme(&owner, retail_domain::gst::GstScheme::Composition, "", true);
            }
            let extra = if extra == "exchangecomp" { "exchange" } else { extra };
            // A kurti sold to Lakshmi with 10% off comes back for a saree (the owner,
            // 2026-11-26): the new bill shows the exchange; or the owner edits a bill.
            let owner = ctx.actor();
            let Some(state) = ctx.bill_state.borrow().clone() else { return };
            let kurti = ctx.store.borrow().search_variants("kurti teal", 1).ok().and_then(|v| v.into_iter().next());
            let saree = ctx.store.borrow().search_variants("saree mysore", 1).ok().and_then(|v| v.into_iter().next());
            let (Some(kurti), Some(saree)) = (kurti, saree) else { return };
            let cart = Cart {
                lines: vec![CartLine { variant_id: Some(kurti.variant_id), description: kurti.display_name(), hsn: kurti.hsn.clone(), is_service: false, unit_price: kurti.price.0, qty: Qty::ONE.0, discount: CartDiscount::Percent(1_000), rate_override_bps: None }],
                customer: Some(CartCustomer { name: "Lakshmi Rao".into(), phone: "9845012345".into(), ..Default::default() }),
                discount_reason: "Regular customer".into(),
                ..Default::default()
            };
            let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total).unwrap_or_default();
            let co = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
            let sale = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &co);
            let Ok(sale) = sale else { return };
            if extra == "editing" {
                let _ = crate::bill::start_edit(ctx, &state, sale.invoice_id, owner);
                crate::bill::add_after_new_product(ctx, &state, saree.variant_id);
                crate::ctx::go(ctx, "bill");
                return;
            }
            let line = ctx.store.borrow().return_info(sale.invoice_id).ok().and_then(|i| i.lines.first().map(|l| l.line_id)).unwrap_or(0);
            let req = retail_store::returns::ReturnRequest {
                invoice_id: sale.invoice_id,
                lines: vec![(line, Qty::ONE)],
                reason: "Size does not fit".into(),
                destination: retail_store::returns::Destination::Available,
                settlement: retail_store::returns::Settlement::ExchangeCredit,
                client_key: new_client_key(),
                late_override: None,
                condition: String::new(),
                responsibility: String::new(),
                claim: String::new(),
            };
            let res = ctx.store.borrow_mut().post_return(&owner, &req);
            let Ok(res) = res else { return };
            if extra == "credits" {
                crate::ctx::go(ctx, "returns");
                return;
            }
            if let Ok(Some(c)) = ctx.store.borrow().credit_by_number(&res.number) {
                crate::bill::add_credit(ctx, &state, c.id);
            }
            crate::bill::add_after_new_product(ctx, &state, saree.variant_id);
            crate::ctx::go(ctx, "bill");
        }
        ("reports", "lastmonth") => {
            // Last month's GST: a vendor bill dated last month, and one demo bill moved there
            // (the demo shop's bills are all from today).
            let t = retail_store::clock::today();
            let (from, _, _) = crate::admin::period_range(crate::admin::P_LAST_MONTH, t, time::Month::April);
            let owner = ctx.actor();
            let metro = ctx.store.borrow().vendors("Metro").ok().and_then(|v| v.first().map(|x| x.id));
            let tee = ctx.store.borrow().search_variants("t-shirt black m", 1).ok().and_then(|v| v.first().map(|x| x.variant_id));
            if let (Some(vendor_id), Some(variant_id)) = (metro, tee) {
                let day = from + time::Duration::days(6);
                let draft = PurchaseDraft { vendor_id, supplier_bill_no: "MAW-2610-009".into(), bill_date: day, received_date: day, bill_discount: Default::default(), round_off: Paise::ZERO, notes: String::new(), lines: vec![PurchaseLineDraft { variant_id, qty: Qty::units(10), rate: rs(410), discount_bps: 0, gst_rate_bps: 500, ..Default::default() }] };
                let mut st = ctx.store.borrow_mut();
                if let Ok(id) = st.save_purchase_draft(&owner, None, &draft) {
                    let _ = st.post_purchase(&owner, id, &[]);
                }
            }
            let _ = ctx.store.borrow().conn().execute(
                "UPDATE sales_invoices SET date = ?1 WHERE id IN (SELECT id FROM sales_invoices WHERE status = 'final' AND id NOT IN (SELECT invoice_id FROM sales_returns) ORDER BY id LIMIT 2)",
                [retail_store::clock::fmt_date(from + time::Duration::days(11))],
            );
            let a = ui.global::<crate::Admin>();
            a.set_report(2);
            a.set_period(crate::admin::P_LAST_MONTH);
            a.invoke_report_changed();
        }
        ("reports", "hsn") => {
            // Cancel one of today's bills so the documents-issued line shows it.
            let newest = ctx.store.borrow().invoices("", Some(retail_store::clock::today()), None, 1).ok().and_then(|v| v.first().map(|i| i.id));
            if let Some(id) = newest {
                let owner = ctx.actor();
                let ok = retail_store::sales::OwnerOverride { owner: owner.clone(), reason: "Scanned the wrong colour".into() };
                let _ = ctx.store.borrow_mut().cancel_bill(&owner, id, &ok);
            }
            let a = ui.global::<crate::Admin>();
            a.set_report(3);
            a.invoke_report_changed();
        }
        ("reports", "profit") | ("reports", "balance") | ("reports", "discounts") | ("reports", "daybook") | ("reports", "cashbook") | ("reports", "ageing") | ("reports", "items") | ("reports", "purchases") | ("reports", "returns") | ("reports", "modes") | ("reports", "bankbook") | ("reports", "writeoffs") | ("reports", "trial") | ("reports", "ledger") | ("reports", "closings") | ("reports", "purchitems") | ("reports", "purchbrand") | ("reports", "purchbills") | ("reports", "dwtops") | ("reports", "dwpct") | ("reports", "dwwho") => {
            if extra == "closings" {
                let owner = ctx.actor();
                let expected = ctx.store.borrow().expected_cash().unwrap_or_default();
                let _ = ctx.store.borrow_mut().close_day(&owner, expected - retail_domain::Paise::from_rupees(50), retail_domain::Paise::from_rupees(500), retail_store::closing::CashOut::Owner, "Counted twice");
            }
            if extra == "writeoffs" {
                // A shelf count with one kurti missing, a dupatta torn, and a saree given as a gift.
                let owner = ctx.actor();
                let find = |q: &str| ctx.store.borrow().search_variants(q, 1).ok().and_then(|v| v.first().map(|x| (x.variant_id, x.on_hand)));
                if let Some((vid, on_hand)) = find("kurti teal") {
                    let line = retail_store::adjust::CountLine { variant_id: vid, expected: on_hand, counted: on_hand - retail_domain::Qty::ONE };
                    let _ = ctx.store.borrow_mut().post_stock_adjustment(&owner, &[line], retail_store::adjust::AdjustReason::Count, "Monthly count");
                }
                if let Some((vid, on_hand)) = find("trouser grey 32") {
                    let line = retail_store::adjust::CountLine { variant_id: vid, expected: on_hand, counted: on_hand - retail_domain::Qty::ONE };
                    let _ = ctx.store.borrow_mut().post_stock_adjustment(&owner, &[line], retail_store::adjust::AdjustReason::Damaged, "Stain that would not wash out");
                }
                if let Some((vid, _)) = find("saree mysore") {
                    let _ = ctx.store.borrow_mut().post_own_use(&owner, &[(vid, retail_domain::Qty::ONE)], retail_store::ownuse::OwnUseReason::Gift, "Wedding gift for a relative");
                }
            }
            if extra == "returns" {
                let newest = ctx.store.borrow().invoices("", Some(retail_store::clock::today()), None, 1).ok().and_then(|v| v.first().map(|i| i.id));
                if let Some(id) = newest {
                    let owner = ctx.actor();
                    let ok = retail_store::sales::OwnerOverride { owner: owner.clone(), reason: "Customer changed mind at the counter".into() };
                    let _ = ctx.store.borrow_mut().cancel_bill(&owner, id, &ok);
                }
            }
            let a = ui.global::<crate::Admin>();
            a.set_report(match extra {
                "discounts" | "dwtops" | "dwpct" | "dwwho" => 1,
                "purchases" | "purchitems" | "purchbrand" | "purchbills" => crate::admin::R_PURCHASES,
                "profit" => 5,
                "daybook" | "cashbook" | "bankbook" | "modes" | "closings" => 8,
                "ageing" | "trial" | "ledger" => 7,
                "items" | "returns" => 0,
                "writeoffs" => 4,
                _ => 6,
            });
            a.set_r_book(match extra {
                "cashbook" => 1,
                "bankbook" => 2,
                "modes" => 4,
                "closings" => 5,
                _ => 0,
            });
            a.set_r_acct(match extra {
                "ageing" => 2,
                "ledger" => 3,
                _ => 0,
            });
            if extra == "ledger" {
                let accounts = ctx.store.borrow().account_balances().unwrap_or_default();
                let i = accounts.iter().position(|x| x.code == retail_domain::accounting::acct::PAYABLES).unwrap_or(0);
                a.set_r_ledger(i as i32);
            }
            a.set_r_sales(match extra {
                "items" => crate::admin::S_ITEMS,
                "returns" => crate::admin::S_RETURNS,
                _ => crate::admin::S_DAYS,
            });
            // Purchases: by vendor, what you bought by each item or by brand, every vendor bill.
            a.set_r_purch(match extra {
                "purchitems" | "purchbrand" => 1,
                "purchbills" => 2,
                _ => 0,
            });
            a.set_r_purch_cut(if extra == "purchbrand" { 2 } else { 0 });
            // Discount Watch: Highest discounts (by rupees, or by share off), or by reason.
            a.set_r_tops(extra != "dwwho");
            a.set_r_outcomes(false);
            a.set_r_group(0);
            a.set_r_sort(if extra == "dwpct" { 1 } else { 0 });
            a.set_r_stock(if extra == "writeoffs" { 1 } else { 0 });
            a.set_period(crate::admin::P_MONTH);
            a.invoke_report_changed();
        }
        // A bill paid by UPI from its printed QR, seen with the money in (its UPI reference on
        // the copy), the owner taking back UPI that never came, and the bill waiting again.
        // "upiediting": the owner has it open to take ₹30 more off; "upiedited": its new copy.
        ("bills", "upiediting") | ("bills", "upiedited") | ("bills", "upi") | ("bills", "upiprinted") | ("bills", "upinotcame") | ("bills", "upiagain") | ("bills", "upilist") => {
            let owner = ctx.actor();
            let found = ctx.store.borrow().search_variants("kurti teal", 1).unwrap_or_default().into_iter().next();
            if let Some(v) = found {
                let cart = Cart {
                    lines: vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }],
                    customer: Some(CartCustomer { name: "Asha Nair".into(), phone: "9845098450".into(), ..Default::default() }),
                    ..Default::default()
                };
                let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total).unwrap_or_default();
                let co = Checkout { upi_id: None, upi_waiting: total - Paise::from_rupees(200), payments: vec![(PaymentMode::Cash, Paise::from_rupees(200))], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
                let sale = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &co);
                if let Ok(sale) = sale {
                    let wait = ctx.store.borrow().upi_waiting().ok().and_then(|w| w.into_iter().find(|w| w.invoice_id == sale.invoice_id));
                    if let Some(w) = wait {
                        let _ = ctx.store.borrow_mut().upi_received(&owner, w.id, w.left, "4123 4567 8901");
                    }
                    if extra == "upiagain" {
                        let upi = ctx.store.borrow().invoice(sale.invoice_id).ok().and_then(|d| d.parts.iter().find(|p| p.mode == PaymentMode::Upi).map(|p| p.id));
                        if let Some(pid) = upi {
                            let ok = retail_store::sales::OwnerOverride { owner: owner.clone(), reason: "The customer's app showed failed".into() };
                            let _ = ctx.store.borrow_mut().upi_not_arrived(&owner, &ok, pid);
                        }
                    }
                    let mut sale = sale;
                    if extra == "upiedited" || extra == "upiediting" {
                        let cart = ctx.store.borrow().cart_for_edit(sale.invoice_id).ok().map(|c| Cart { bill_discount: 3_000, discount_reason: "Regular customer".into(), ..c });
                        let co = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
                        if let Some(r) = cart.and_then(|cart| ctx.store.borrow_mut().edit_bill(&owner, sale.invoice_id, &cart, &co, "").ok()) {
                            sale = r.sale;
                        }
                    }
                    let p = ui.global::<crate::People>();
                    if extra == "upiediting" {
                        p.invoke_open_bill(sale.invoice_id as i32);
                        p.invoke_edit_bill();
                        return;
                    }
                    p.invoke_bills_changed();
                    crate::upi::refresh_waiting(ctx);
                    if extra != "upilist" {
                        p.invoke_open_bill(sale.invoice_id as i32);
                    }
                    if matches!(extra, "upiprinted" | "upiagain" | "upiedited") {
                        p.set_bd_view(1);
                        p.invoke_bd_view_changed();
                    }
                    if extra == "upinotcame" {
                        p.set_bd_na_reason("The customer's app showed failed".into());
                        p.set_bd_na_open(true);
                    }
                }
            }
        }
        ("bills", "open") | ("bills", "printed") | ("bills", "cancel") | ("bills", "cancelled") | ("bills", "edited") | ("bills", "editedcomp") => {
            if extra == "editedcomp" {
                // The same, in a Composition shop like the user's: no GST lines.
                let owner = ctx.actor();
                let _ = ctx.store.borrow_mut().set_gst_scheme(&owner, retail_domain::gst::GstScheme::Composition, "", true);
            }
            let extra = if extra == "editedcomp" { "edited" } else { extra };
            let newest = ctx.store.borrow().invoices("", Some(retail_store::clock::today()), None, 1).ok().and_then(|v| v.first().map(|i| i.id));
            // "edited": the owner added one more of the first item; the bill keeps its number.
            let newest = match (extra, newest) {
                ("edited", Some(id)) => {
                    let owner = ctx.actor();
                    let cart = ctx.store.borrow().cart_for_edit(id).ok();
                    cart.and_then(|mut cart| {
                        cart.lines[0].qty += Qty::ONE.0;
                        let unit = cart.lines[0].unit_price;
                        let co = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, Paise(unit))], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
                        ctx.store.borrow_mut().edit_bill(&owner, id, &cart, &co, "Customer took one more").ok().map(|r| r.sale.invoice_id)
                    })
                }
                (_, n) => n,
            };
            if let Some(id) = newest {
                let p = ui.global::<crate::People>();
                p.invoke_bills_changed();
                if extra == "cancelled" {
                    let owner = ctx.actor();
                    let ok = retail_store::sales::OwnerOverride { owner: owner.clone(), reason: "Scanned the wrong colour".into() };
                    let _ = ctx.store.borrow_mut().cancel_bill(&owner, id, &ok);
                    p.invoke_bills_changed();
                }
                p.invoke_open_bill(id as i32);
                if extra == "printed" {
                    p.set_bd_view(1);
                    p.invoke_bd_view_changed();
                }
                if extra == "cancel" {
                    p.set_bd_confirm(true);
                    p.set_bd_reason("Scanned the wrong colour".into());
                }
            }
        }
        ("home", "revenue") | ("bills", "revenue") | ("money", "revenue") | ("reports", "revenue") | ("reports", "revenueperson") | ("customer-detail", "revenue") | ("bills", "revenuebill") => {
            // The user's case (2026-11-27), in a Composition shop like theirs: bill A in cash,
            // bill B by UPI QR, A brought back for credit, the credit used on bill C. Only B and
            // C are sales.
            let owner = ctx.actor();
            let _ = ctx.store.borrow_mut().set_gst_scheme(&owner, retail_domain::gst::GstScheme::Composition, "", true);
            let Some((a, lakshmi)) = revenue_day(ctx) else { return };
            match (page, extra) {
                ("customer-detail", _) => ui.global::<crate::People>().invoke_open_customer(lakshmi as i32),
                ("bills", _) => {
                    let p = ui.global::<crate::People>();
                    p.set_bill_range(0);
                    p.invoke_bills_changed();
                    if extra == "revenuebill" {
                        p.invoke_open_bill(a as i32);
                    }
                }
                ("reports", _) => {
                    let ad = ui.global::<crate::Admin>();
                    if extra == "revenueperson" {
                        ad.set_report(9);
                        ad.set_r_act_view(1);
                    } else {
                        ad.set_report(0);
                        ad.set_r_sales(0);
                    }
                    ad.invoke_report_changed();
                }
                _ => crate::ctx::go(ctx, page),
            }
        }
        ("bills", "exchange") | ("bills", "exchangebill") | ("returns", "done") => {
            // The shop's case (the user, 2026-11-27): a T-shirt sold for cash, swapped for
            // another the same day; the credit pays the new bill.
            let Some(new_bill) = exchange_used(ctx) else { return };
            if page == "returns" {
                crate::ctx::go(ctx, "returns");
                return;
            }
            let p = ui.global::<crate::People>();
            p.set_bill_range(1);
            p.invoke_bills_changed();
            if extra == "exchangebill" {
                p.invoke_open_bill(new_bill as i32);
            }
        }
        ("stock-count", "start") => {
            // Choosing a section or the whole shop to count (PRD §10.5).
            let count = ui.global::<crate::Count>();
            count.set_mode(1);
            count.invoke_mode_changed();
        }
        ("stock-count", "full") | ("stock-count", "review") | ("stock-count", "home") => {
            // A count of the section with the most items: half counted (one short, one over),
            // or for the review all but two, then a scan of the next piece.
            let owner = ctx.actor();
            let scope = ctx.store.borrow().count_scopes().unwrap_or_default().into_iter().skip(1).max_by_key(|s| s.items).map(|s| s.scope);
            let started = scope.and_then(|scope| ctx.store.borrow_mut().start_full_count(&owner, &scope).ok());
            let mut next = None;
            if let Some(full) = &started {
                let n = if extra == "review" { full.items.len().saturating_sub(2) } else { full.items.len() / 2 };
                for (i, it) in full.items.iter().take(n).enumerate() {
                    let q = match i {
                        1 => it.on_hand - Qty::ONE,
                        3 => it.on_hand + Qty::ONE,
                        _ => it.on_hand,
                    };
                    let _ = ctx.store.borrow_mut().set_count(&owner, full.id, it.variant_id, Some(q.max(Qty::ZERO)));
                }
                next = full.items.iter().skip(n).find(|it| !it.by_metre()).and_then(|it| ctx.store.borrow().variant(it.variant_id).ok()).map(|v| v.barcode);
            }
            if extra == "home" {
                crate::ctx::go(ctx, "home");
                return;
            }
            crate::ctx::go(ctx, "stock-count");
            let count = ui.global::<crate::Count>();
            if let Some(code) = next.filter(|_| extra == "full") {
                count.invoke_f_scan(code.into());
            }
            if extra == "review" {
                count.invoke_f_review();
                count.set_fr_missing(0);
                count.invoke_fr_changed();
            }
        }
        ("stock-count", "demo") | ("stock-count", "done") => {
            // A shelf count in progress: one kurti missing, a trouser found, a saree matching.
            let count = ui.global::<crate::Count>();
            for (i, (q, delta)) in [("kurti teal", -1i64), ("trouser grey 32", 1), ("saree mysore", 0)].into_iter().enumerate() {
                let found = ctx.store.borrow().search_variants(q, 1).unwrap_or_default();
                if let Some(v) = found.first() {
                    count.invoke_add(v.variant_id as i32);
                    let shelf = (v.on_hand + retail_domain::Qty::units(delta)).max(retail_domain::Qty::ZERO);
                    count.invoke_edit(i as i32, shelf.to_string().into());
                }
            }
            count.set_note("Monthly count".into());
            if extra == "done" {
                count.invoke_save();
            }
        }
        ("product-detail", "history") | ("product-detail", "costs") | ("product-detail", "costscomp") => {
            if extra == "costscomp" {
                composition(ctx);
            }
            // A kurti that came in on a vendor bill, was sold, and was counted.
            let v = ctx.store.borrow().search_variants("kurti teal", 1).ok().and_then(|v| v.first().map(|x| (x.product_id, x.variant_id)));
            if let Some((pid, vid)) = v {
                if extra != "history" {
                    // Two older bills: the same vendor at a lower rate, and another vendor with a discount.
                    let owner = ctx.actor();
                    let mut st = ctx.store.borrow_mut();
                    let metro = st.vendors("Metro").ok().and_then(|v| v.first().map(|x| x.id));
                    let jaipur = st.save_vendor(&owner, None, &retail_store::parties::VendorInput { name: "Jaipur Block Prints".into(), state_code: "08".into(), ..Default::default() }).ok();
                    for (vendor, no, days, rate, disc) in [(metro, "MAW-2609-022", 60, 495, 0), (jaipur, "JBP/77", 30, 540, 1_000)] {
                        let Some(vendor) = vendor else { continue };
                        let day = retail_store::clock::today() - time::Duration::days(days);
                        let draft = retail_store::purchase::PurchaseDraft {
                            vendor_id: vendor,
                            supplier_bill_no: no.into(),
                            bill_date: day,
                            received_date: day,
                            bill_discount: Default::default(),
                            round_off: retail_domain::Paise::ZERO,
                            notes: String::new(),
                            lines: vec![retail_store::purchase::PurchaseLineDraft { variant_id: vid, qty: retail_domain::Qty::units(3), rate: retail_domain::Paise::from_rupees(rate), discount_bps: disc, gst_rate_bps: 500, ..Default::default() }],
                        };
                        if let Ok(id) = st.save_purchase_draft(&owner, None, &draft) {
                            let _ = st.post_purchase(&owner, id, &[]);
                        }
                    }
                }
                crate::products::open_detail(ctx, pid);
                crate::products::open_history(ctx, vid);
                if extra != "history" {
                    ui.global::<crate::Products>().set_history_view(1);
                }
            }
        }
        ("products", "itemsetting") => {
            // How is Saree sold? (PRD §7.1a), opened from Lists → Items.
            let p = ui.global::<crate::Products>();
            p.invoke_open_details();
            let at = ctx.store.borrow().all_details().unwrap_or_default().iter().position(|x| *x == retail_store::details::Detail::Item).unwrap_or(0) as i32;
            p.set_details_view(at);
            p.invoke_details_view_changed(at);
            let row = ctx.store.borrow().detail_values(retail_store::details::Detail::Item).unwrap_or_default().iter().position(|v| v.name == "Saree").unwrap_or(0) as i32;
            p.invoke_details_row_open(row);
        }
        ("product-detail", "correct") => {
            let first = ctx.store.borrow().products("kurti").ok().and_then(|p| p.first().map(|x| x.id));
            if let Some(id) = first {
                crate::products::open_detail(ctx, id);
                let vid = ctx.store.borrow().product_variants(id).ok().and_then(|v| v.first().map(|x| x.variant_id)).unwrap_or(0);
                ui.global::<crate::Products>().invoke_open_correct(vid as i32);
            }
        }
        ("product-detail", "tagprint") => {
            let first = ctx.store.borrow().products("kurti").ok().and_then(|p| p.first().map(|x| x.id));
            if let Some(id) = first {
                crate::products::open_detail(ctx, id);
                crate::tags::print_product(ctx, id);
            }
        }
        ("product-detail", _) => {
            let first = ctx.store.borrow().products(if extra == "edit" { "kurti" } else { "saree" }).ok().and_then(|p| p.first().map(|x| x.id));
            if let Some(id) = first {
                crate::products::open_detail(ctx, id);
            }
            if extra == "edit" {
                // Edit: the Add product page filled in with the product.
                let p = ui.global::<crate::Products>();
                p.invoke_edit_product();
            }
        }
        ("stock-new", "pieces") | ("stock-new", "slots") | ("product-new", "codes") => {
            // Brand barcodes on each piece (PRD §7.3a): Jockey US 20 has a barcode per colour.
            let owner = ctx.actor();
            use retail_store::details::Detail;
            let made = {
                let mut st = ctx.store.borrow_mut();
                for (d, v) in [(Detail::Brand, "Jockey"), (Detail::Item, "Vest"), (Detail::Model("Jockey".into()), "US 20"), (Detail::Size, "M"), (Detail::Size, "L")] {
                    let _ = st.add_detail_value(&owner, d, v);
                }
                let input = retail_store::catalog::ProductInput {
                    item: "Vest".into(),
                    model: "US 20".into(),
                    brand: "Jockey".into(),
                    kind: retail_store::catalog::ProductKind::Garment,
                    hsn: "610910".into(),
                    unit: "PCS".into(),
                    variants: ["M", "L"].iter().map(|z| retail_store::catalog::VariantInput { size: (*z).into(), price: Paise::from_rupees(450), mrp: Paise::from_rupees(499), ..Default::default() }).collect(),
                    ..Default::default()
                };
                st.create_product(&owner, &input).and_then(|pid| Ok((pid, st.product_variants(pid)?)))
            };
            let Ok((pid, v)) = made else { return };
            let st = ui.global::<crate::Stock>();
            if page == "product-new" {
                let vendor = ctx.store.borrow().vendors("Metro").ok().and_then(|v| v.first().map(|x| x.id));
                if let Some(vendor_id) = vendor {
                    let line = retail_store::purchase::PurchaseLineDraft {
                        variant_id: v[0].variant_id,
                        qty: Qty::units(5),
                        rate: Paise::from_rupees(260),
                        gst_rate_bps: 500,
                        no_tags: true,
                        barcodes: ["8901000000101", "8901000000202", "8901000000202", "8901000000303", "8901000000404"].iter().map(|c| c.to_string()).collect(),
                        ..Default::default()
                    };
                    let draft = retail_store::purchase::PurchaseDraft { vendor_id, supplier_bill_no: "JK-118".into(), bill_date: retail_store::clock::today(), received_date: retail_store::clock::today(), bill_discount: Default::default(), round_off: Paise::ZERO, notes: String::new(), lines: vec![line] };
                    let id = ctx.store.borrow_mut().save_purchase_draft(&owner, None, &draft);
                    if let Ok(id) = id {
                        let _ = ctx.store.borrow_mut().post_purchase(&owner, id, &[]);
                    }
                }
                crate::products::open_detail(ctx, pid);
                let p = ui.global::<crate::Products>();
                p.invoke_edit_product();
                p.invoke_open_codes(v[0].variant_id as i32);
                return;
            }
            st.invoke_new_bill();
            st.set_vendor_index(0);
            st.set_supplier_no("JK-118".into());
            st.invoke_add_item(v[0].variant_id as i32);
            st.invoke_edit_line(0, "tag".into(), "2".into());
            st.invoke_edit_line(0, "qty".into(), "5".into());
            st.invoke_edit_line(0, "rate".into(), "260".into());
            st.invoke_add_item(v[1].variant_id as i32);
            st.invoke_edit_line(1, "tag".into(), "2".into());
            st.invoke_edit_line(1, "qty".into(), "3".into());
            st.invoke_edit_line(1, "rate".into(), "260".into());
            st.invoke_open_tags(0);
            for code in ["8901000000101", "8901000000202", "8901000000202"] {
                st.invoke_pc_scan(code.into());
            }
            if extra == "slots" {
                st.set_pc_open(false);
            }
        }
        ("product-new", _) => {
            // A new kurti of the Demo Ethnic brand: picking the brand fills in from its last
            // product, then the item, the sizes, and the colours are picked.
            let p = ui.global::<crate::Products>();
            p.invoke_start_empty();
            p.set_brand("Demo Ethnic".into());
            p.invoke_detail_picked(crate::lists::BRAND, "Demo Ethnic".into());
            p.set_item("Kurti".into());
            p.invoke_detail_picked(crate::lists::ITEM, "Kurti".into());
            p.invoke_remove_chip(crate::lists::SIZES, 0);
            p.invoke_remove_chip(crate::lists::SIZES, 0);
            p.invoke_remove_chip(crate::lists::SIZES, 0);
            for (slot, v) in [(crate::lists::SIZES, "S"), (crate::lists::SIZES, "M"), (crate::lists::SIZES, "L"), (crate::lists::SIZES, "XL"), (crate::lists::COLOURS, "MUSTARD"), (crate::lists::COLOURS, "TEAL")] {
                p.invoke_detail_picked(slot, v.into());
            }
            p.set_price("949".into());
            p.set_mrp("1199".into());
            p.invoke_build_matrix();
            match extra {
                // The item box (where the cursor starts) with "ve": the items are offered.
                "suggest" => {
                    p.set_item("".into());
                    type_soon(ctx, "ve".into());
                }
                // A misspelt item: the look-alike and the owner's Add row.
                "lookalike" => {
                    p.set_item("".into());
                    type_soon(ctx, "Kurtis".into());
                }
                // A model not on the list, typed in the box after Item.
                "model" => type_soon(ctx, "\t8820".into()),
                // The brand's own models offered in the model box (Demo Ethnic: Anarkali and
                // Straight, not another brand's).
                "brandmodels" => type_soon(ctx, "\t".into()),
                // Every size on the list picked: the chips go on as many lines as they need
                // (check with LR_ZOOM=1.25, where one line is wider than the window).
                "manysizes" => {
                    for v in ["XXL", "30", "32", "34", "36", "38", "40", "42"] {
                        p.invoke_detail_picked(crate::lists::SIZES, v.into());
                    }
                }
                // Enter's jump to the last line's price, below the window: the whole box
                // comes into view.
                "navdown" => {
                    let c2 = ctx.clone();
                    slint::Timer::single_shot(std::time::Duration::from_millis(300), move || {
                        c2.ui().global::<crate::Nav>().invoke_go("p-dprice-7".into());
                    });
                }
                // The item box's drop-down opened: every item on the list, scrolling after six.
                "itemlist" => {
                    p.set_item("Kurti".into());
                    p.invoke_detail_open(crate::lists::ITEM);
                }
                // Another brand's model, then the brand changed: marked under the model box.
                "othermodel" => {
                    p.set_model("Everyday".into());
                    p.invoke_detail_picked(crate::lists::MODEL, "Everyday".into());
                    p.set_brand("Demo Basics".into());
                    p.invoke_detail_picked(crate::lists::BRAND, "Demo Basics".into());
                    p.set_brand("Demo Ethnic".into());
                    p.invoke_detail_picked(crate::lists::BRAND, "Demo Ethnic".into());
                }
                // Picking an item fills in from its last product.
                "brandfill" => {
                    p.invoke_start_empty();
                    p.set_item("Kurti".into());
                    p.invoke_detail_picked(crate::lists::ITEM, "Kurti".into());
                    p.invoke_detail_picked(crate::lists::COLOURS, "MUSTARD".into());
                    p.invoke_build_matrix();
                }
                // Pieces already in the shop (switch-over module §2, §3): a shirt bought in
                // the old program's time, with two old tags scanned and one size without,
                // after an earlier one left three pieces waiting for a new tag.
                "shelf" => {
                    shelf_piece_waiting(ctx);
                    crate::tags::refresh_waiting(ctx);
                    p.invoke_start_empty();
                    p.set_kind(0);
                    p.set_hsn("6205".into());
                    p.set_on_shelf(true);
                    p.set_item("Full sleeve shirt".into());
                    p.set_brand("Demo Formal".into());
                    for (slot, v) in [(crate::lists::SIZES, "38"), (crate::lists::SIZES, "40"), (crate::lists::SIZES, "42"), (crate::lists::COLOURS, "White")] {
                        p.invoke_detail_picked(slot, v.into());
                    }
                    p.set_price("1299".into());
                    p.set_mrp("1299".into());
                    p.set_cost("780".into());
                    p.invoke_build_matrix();
                    let rows = [("38", "A1023S381299", "4"), ("40", "A1023S401299", "3"), ("42", "", "2")];
                    let drafts: Vec<crate::VariantDraft> = rows
                        .iter()
                        .map(|(size, tag, qty)| crate::VariantDraft { id: 0, size: (*size).into(), color: "White".into(), price: "1299".into(), mrp: "1299".into(), barcode: (*tag).into(), qty: (*qty).into(), cost: "780".into(), ..Default::default() })
                        .collect();
                    for (i, d) in drafts.iter().enumerate() {
                        p.invoke_edit_draft(i as i32, "barcode".into(), d.barcode.clone());
                        p.invoke_edit_draft(i as i32, "qty".into(), d.qty.clone());
                    }
                    p.set_drafts(crate::fmt::model(drafts));
                }
                _ => {}
            }
        }
        ("home", "updated") | ("home", "notupdated") => {
            // The first start after an update: it went in (and the data was checked), or not.
            let app = ui.global::<crate::App>();
            crate::ctx::go(ctx, "home");
            if extra == "updated" {
                app.set_update_result("done".into());
                app.set_update_result_title(format!("Updated to version {}", env!("CARGO_PKG_VERSION")).into());
                app.set_update_result_notes("Exchanges on bills not fully paid give credit only for what was paid. Returns shows the part that comes off the dues.".into());
                app.set_update_result_text("The shop's data was updated and checked: the books balance, the stock matches, and no record is missing.".into());
            } else {
                app.set_update_result("not-done".into());
                app.set_update_result_title("The update did not finish".into());
                app.set_update_result_text(
                    format!("This is still version {}, and the shop's data is as it was. The owner can try again: Settings → Updates. (What went wrong: the installer could not replace the program files)", env!("CARGO_PKG_VERSION")).into(),
                );
            }
        }
        ("home", "tags") => {
            shelf_piece_waiting(ctx);
            crate::ctx::go(ctx, "home");
        }
        ("products", "details") | ("products", "sections") | ("products", "items") | ("products", "fabric") | ("products", "newdetail") | ("products", "merge") | ("products", "add") | ("products", "models") | ("products", "subitems") => {
            // Lists (PRD §7.1, §19.5): the brands, the items, the sections, a detail such as
            // fabric, adding a detail, or merging one demo brand into another.
            let p = ui.global::<crate::Products>();
            p.invoke_open_details();
            let at = |d: retail_store::details::Detail| ctx.store.borrow().all_details().unwrap_or_default().iter().position(|x| *x == d).unwrap_or(0) as i32;
            let view = match extra {
                "items" => at(retail_store::details::Detail::Item),
                "subitems" => at(retail_store::details::Detail::SubItem(String::new())),
                "models" => at(retail_store::details::Detail::Model(String::new())),
                "fabric" => at(retail_store::details::Detail::Other("Fabric".into())),
                _ => 0,
            };
            if view > 0 {
                p.set_details_view(view);
                p.invoke_details_view_changed(view);
            }
            if extra == "models" {
                // One brand's models: Demo Basics has Everyday and Polo.
                use slint::Model;
                let brands = p.get_details_brands();
                let at = (0..brands.row_count()).find(|&i| brands.row_data(i).is_some_and(|b| b == "Demo Basics")).unwrap_or(0);
                p.set_details_brand(at as i32);
                p.invoke_details_brand_changed(at as i32);
            }
            if extra == "newdetail" {
                p.invoke_add_kind();
                p.set_rename_to("Sleeve".into());
            }
            if extra == "add" {
                p.invoke_add_detail();
                p.set_rename_to("Demo Basic".into());
                p.invoke_rename_typed("Demo Basic".into());
            }
            if extra == "merge" {
                use slint::Model;
                let rows = p.get_details_rows();
                if let Some(i) = (0..rows.row_count()).find(|&i| rows.row_data(i).is_some_and(|r| r.title == "Demo Formal")) {
                    p.invoke_rename_detail(i as i32);
                    p.set_rename_to("demo basics".into());
                    p.invoke_rename_typed("demo basics".into());
                }
            }
        }
        ("tailoring", _) => {
            let t = ui.global::<crate::Tailor>();
            let list = ["tostitch", "ready", "owed", "handedover", "all"].iter().position(|l| *l == extra);
            if let Some(list) = list {
                t.set_list(list as i32);
                t.invoke_list_changed();
            }
            match extra {
                "today" => {
                    t.set_day(1);
                    t.invoke_day_changed();
                }
                "none" => {
                    t.set_list(1);
                    t.invoke_list_changed();
                    t.set_day(2);
                    t.invoke_day_changed();
                }
                "search" => {
                    t.set_search("priya".into());
                    t.invoke_search_changed();
                }
                "money" | "movecash" => {
                    t.set_view(1);
                    t.invoke_view_changed();
                    t.set_mv_amount("500".into());
                    t.set_mv_open(extra == "movecash");
                }
                "jobs" | "job" | "newjob" | "business" => {
                    t.set_view(2);
                    t.invoke_view_changed();
                    match extra {
                        "job" => t.invoke_kind_open(slint::Model::row_data(&t.get_kinds(), 0).map_or(0, |k| k.id)),
                        "newjob" => t.invoke_kind_open(0),
                        "business" => t.invoke_open_business(),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        ("tailoring-detail", _) => {
            // "pieces": two pants in one job; "ready": waiting to be handed over; "delivered":
            // handed over with some left to pay; "done": handed over and paid in full.
            let who = match extra {
                "pieces" => "Suresh",
                "ready" | "done" => "Meena",
                "delivered" | "collect" | "editdone" => "Priya",
                "late" => "Kavya",
                _ => "Lakshmi",
            };
            let first = ctx.store.borrow().tailoring_orders(retail_store::tailoring::OrderList::All, None, who).ok().and_then(|o| o.first().map(|x| x.id));
            if let Some(id) = first {
                use crate::tailoring::{ADVANCE, COLLECT, HAND_OVER};
                let t = ui.global::<crate::Tailor>();
                t.invoke_open(id as i32);
                match extra {
                    "handover" => t.invoke_pay(HAND_OVER),
                    // Less than what is left, by UPI, with the shop's two UPI IDs to choose from.
                    "part" => {
                        t.invoke_pay(HAND_OVER);
                        t.set_pay_mode(1);
                        t.set_pay_amount("400".into());
                        t.invoke_pay_edited();
                    }
                    "done" => {
                        t.invoke_pay(HAND_OVER);
                        t.invoke_save_pay();
                    }
                    "collect" => t.invoke_pay(COLLECT),
                    // Its customer or itself being changed; "editdone" once handed over.
                    "whose" => t.invoke_change_customer(),
                    "edit" | "editdone" => t.invoke_edit_order(),
                    "edited" => {
                        t.invoke_edit_order();
                        t.invoke_edit_measure(0, 0, "35 1/2".into());
                        t.invoke_edit_job(0, "instructions".into(), "Boat neck, hooks at the back".into());
                        t.invoke_save(false);
                    }
                    "advance" => {
                        t.invoke_pay(ADVANCE);
                        t.set_pay_amount("200".into());
                        t.invoke_pay_edited();
                    }
                    "cancel" => t.set_cancel_open(true),
                    "cancelled" => {
                        t.set_cancel_reason("Found another tailor".into());
                        t.invoke_cancel_order();
                    }
                    _ => {}
                }
            }
        }
        ("reports", "newcustomers") | ("reports", "topcustomers") | ("reports", "remindersent") => {
            // A dues reminder sent today, so the reminders report has a line.
            let owner = ctx.actor();
            let suma = ctx.store.borrow().customer_by_phone("9844400112").ok().flatten();
            if let Some(suma) = suma {
                let _ = ctx.store.borrow_mut().record_reminder(&owner, suma.id, "dues", 0, "sent", "", suma.dues);
            }
            let a = ui.global::<crate::Admin>();
            a.set_report(0);
            a.set_r_sales(crate::admin::S_CUSTOMERS);
            a.set_r_cust(match extra {
                "topcustomers" => 1,
                "remindersent" => 2,
                _ => 0,
            });
            a.set_period(crate::admin::P_YEAR);
            a.invoke_report_changed();
        }
        ("home", "accountant") | ("customer-detail", "accountant") => {
            // The shop's CA signed in: a short sidebar and nothing to change.
            let owner = ctx.actor();
            let _ = ctx.store.borrow_mut().add_accountant(&owner, "CA Mehta", "2468");
            let ca = person(ctx, "CA Mehta");
            *ctx.user.borrow_mut() = ca;
            crate::home::apply_user(ctx);
            if page == "customer-detail" {
                let id = ctx.store.borrow().customer_by_phone("9845012345").ok().flatten().map(|c| c.id).unwrap_or(0);
                ui.global::<crate::People>().invoke_open_customer(id as i32);
            } else {
                crate::ctx::go(ctx, "home");
            }
        }
        ("reorder", "earlier") => {
            // An order made from the suggestions, one item posted with more than suggested,
            // and a sale since.
            let owner = ctx.actor();
            let lines = ctx.store.borrow().reorder_suggestions().unwrap_or_default();
            let vendor = ctx.store.borrow().recent_vendors().ok().and_then(|v| v.first().map(|x| x.0));
            if let (Some(vendor), false) = (vendor, lines.is_empty()) {
                let pick: Vec<(i64, Qty)> = lines.iter().take(2).enumerate().map(|(i, l)| (l.variant_id, if i == 0 { l.suggested + Qty::units(2) } else { l.suggested })).collect();
                let _ = ctx.store.borrow_mut().draft_from_reorder(&owner, vendor, &pick);
            }
            let r = ui.global::<crate::Reorder>();
            r.set_view(1);
            r.invoke_changed();
        }
        ("reports", "outcomes") => {
            // How discounts turned out, after one more discounted bill and one below the safe price.
            let owner = ctx.actor();
            let found = ctx.store.borrow().search_variants("kurti teal", 1).ok().and_then(|v| v.into_iter().next());
            if let Some(v) = found {
                for (pct, approve) in [(1_500, false), (6_000, true)] {
                    let cart = Cart {
                        lines: vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::Percent(pct), rate_override_bps: None }],
                        discount_reason: "Regular customer".into(),
                        ..Default::default()
                    };
                    let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total).unwrap_or_default();
                    let ok = approve.then(|| retail_store::sales::OwnerOverride { owner: owner.clone(), reason: "Old stock, clear it".into() });
                    let checkout = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: ok, tailoring_order_id: None, advance_applied: Paise::ZERO };
                    let _ = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &checkout);
                }
            }
            let a = ui.global::<crate::Admin>();
            a.set_report(1);
            a.set_r_outcomes(true);
            a.set_period(crate::admin::P_YEAR);
            a.invoke_report_changed();
        }
        ("reorder", "picked") => {
            let r = ui.global::<crate::Reorder>();
            let rows = r.get_rows();
            for i in 0..slint::Model::row_count(&rows) {
                if let Some(row) = slint::Model::row_data(&rows, i).filter(|x| !x.group).filter(|x| !x.order.is_empty()) {
                    r.invoke_toggle(row.index, true);
                }
            }
        }
        // Dues (UI/UX foundation §5.4): one customer, or the list searched.
        ("dues", who) if !who.is_empty() => {
            let d = ui.global::<crate::Dues>();
            let find = |name: &str| ctx.store.borrow().customers(name).unwrap_or_default().first().map_or(0, |x| x.id as i32);
            d.invoke_choose(find(match who {
                "nomobile" => "Kamala Bai",
                "nomessages" => "Meena Pai",
                "bill" | "bills" => "Ravi Kumar",
                _ => "Suma Hegde",
            }));
            match who {
                "opened" => {
                    d.set_opened(true);
                    d.set_note("Will Pay Saturday".into());
                }
                "reminded" => d.invoke_sent(),
                "messages" => ui.global::<crate::Crm>().invoke_open_messages(),
                "collect" => ui.global::<crate::People>().invoke_collect(d.get_chosen()),
                "bill" => ui.global::<crate::People>().invoke_open_bill(slint::Model::row_data(&d.get_bills(), 0).map_or(0, |b| b.id)),
                "found" | "nobody" => {
                    d.set_search(if who == "found" { "ravi" } else { "xyz" }.into());
                    d.invoke_searched();
                }
                _ => {}
            }
        }
        ("customers", "lists") | ("customers", "bought") | ("customers", "offer") => {
            let crm = ui.global::<crate::Crm>();
            crm.set_tab(2);
            crm.set_ls_kind(match extra {
                "bought" => 5,
                "offer" => 2,
                _ => 0,
            });
            crm.invoke_refresh();
            if extra == "bought" {
                let values = crm.get_ls_values();
                let i = (0..slint::Model::row_count(&values)).find(|i| slint::Model::row_data(&values, *i).is_some_and(|v| v == "Saree")).unwrap_or(0);
                crm.set_ls_value(i as i32);
                crm.invoke_ls_changed();
            }
            if extra == "offer" {
                crm.invoke_ls_offer();
            }
        }
        ("customers", "reminders") | ("customers", "messages") => {
            let crm = ui.global::<crate::Crm>();
            crm.set_tab(1);
            crate::crm::refresh_reminders(ctx);
            crm.invoke_rm_open(0);
            if extra == "messages" {
                crm.invoke_open_messages();
            }
        }
        ("bill", "card") => {
            // Lakshmi at the counter: her card beside the bill.
            let state = ctx.bill_state.borrow().clone();
            let Some(state) = state else { return };
            if let Some(v) = ctx.store.borrow().search_variants("kurti teal", 1).unwrap_or_default().first() {
                crate::bill::add_after_new_product(ctx, &state, v.variant_id);
            }
            let b = ui.global::<crate::Bill>();
            b.set_cust_phone("9845012345".into());
            b.invoke_customer_phone_changed("9845012345".into());
            b.invoke_customer_save();
        }
        ("settings", "pricelists") | ("customer-detail", "pricelist") | ("bill", "pricelist") => {
            // Price lists (PRD §12): Wholesale at 10% off with Suma on it, and Retail VIP
            // stopped; at the counter her kurti is at the Wholesale price.
            let owner = ctx.actor();
            let wholesale = ctx.store.borrow_mut().add_price_list(&owner, "Wholesale", 1_000);
            let vip = ctx.store.borrow_mut().add_price_list(&owner, "Regular customers", 500);
            if let Ok(vip) = vip {
                let _ = ctx.store.borrow_mut().edit_price_list(&owner, vip, "Regular customers", 500, false);
            }
            let Some(suma) = ctx.store.borrow().customer_by_phone("9844400112").ok().flatten() else { return };
            if let Ok(w) = wholesale {
                let _ = ctx.store.borrow_mut().set_customer_price_list(&owner, suma.id, Some(w));
            }
            match page {
                "settings" => {
                    crate::ctx::go(ctx, "offers");
                    ui.global::<crate::Admin>().set_offers_scroll(0.0);
                }
                "customer-detail" => {
                    ui.global::<crate::People>().invoke_open_customer(suma.id as i32);
                    ui.global::<crate::Crm>().invoke_edit_details();
                }
                _ => {
                    let state = ctx.bill_state.borrow().clone();
                    let Some(state) = state else { return };
                    for q in ["kurti teal", "t-shirt black m"] {
                        if let Some(v) = ctx.store.borrow().search_variants(q, 1).unwrap_or_default().first() {
                            crate::bill::add_after_new_product(ctx, &state, v.variant_id);
                        }
                    }
                    let b = ui.global::<crate::Bill>();
                    b.set_cust_phone("9844400112".into());
                    b.invoke_customer_phone_changed("9844400112".into());
                    b.invoke_customer_save();
                }
            }
        }
        ("settings", "credit") | ("customer-detail", "limit") | ("bill", "overlimit") | ("bill", "limitcard") | ("reports", "overlimit") => {
            // Credit limits (PRD §14): a usual limit of ₹2,000, and Suma's own a little under
            // what she owes, so a bill leaving her more due asks for the owner's PIN.
            let owner = ctx.actor();
            let _ = ctx.store.borrow_mut().set_usual_credit_limit(&owner, Some(rs(2_000)));
            let Some(suma) = ctx.store.borrow().customer_by_phone("9844400112").ok().flatten() else { return };
            let _ = ctx.store.borrow_mut().set_credit_limit(&owner, suma.id, Some(rs(500)));
            match page {
                "settings" => {
                    settings_section(ctx, 3, -470.0);
                }
                "customer-detail" => {
                    ui.global::<crate::People>().invoke_open_customer(suma.id as i32);
                    ui.global::<crate::Crm>().invoke_edit_details();
                }
                "bill" => {
                    let state = ctx.bill_state.borrow().clone();
                    let Some(state) = state else { return };
                    if let Some(v) = ctx.store.borrow().search_variants("kurti teal", 1).unwrap_or_default().first() {
                        crate::bill::add_after_new_product(ctx, &state, v.variant_id);
                    }
                    let b = ui.global::<crate::Bill>();
                    b.set_cust_phone("9844400112".into());
                    b.invoke_customer_phone_changed("9844400112".into());
                    b.invoke_customer_save();
                    b.set_part_paid(true);
                    b.set_paid_now("200".into());
                    b.invoke_payment_changed();
                    if extra == "overlimit" {
                        b.invoke_finish();
                    }
                }
                _ => {
                    let a = ui.global::<crate::Admin>();
                    a.set_report(7);
                    a.set_r_acct(1);
                    a.invoke_report_changed();
                }
            }
        }
        ("customer-detail", _) => {
            let id = ctx.store.borrow().customer_by_phone("9845012345").ok().flatten().map(|c| c.id);
            if let Some(id) = id {
                let crm = ui.global::<crate::Crm>();
                crm.set_cd_tab(if extra == "history" { 1 } else { 0 });
                if extra == "statement" {
                    // Old dues from the khata and part of them paid back.
                    let owner = ctx.actor();
                    let _ = ctx.store.borrow_mut().add_opening_balance(&owner, "customer", id, retail_domain::Paise::from_rupees(1_500), "2025 khata");
                    let _ = ctx.store.borrow_mut().receive_due(&owner, id, retail_domain::accounting::PaymentMode::Upi, retail_domain::Paise::from_rupees(1_000), "");
                }
                ui.global::<crate::People>().invoke_open_customer(id as i32);
                if extra == "statement" {
                    ui.global::<crate::People>().invoke_open_statement("customer".into(), id as i32);
                }
                if extra == "edit" {
                    crm.invoke_edit_details();
                }
                if extra == "merge" {
                    crm.invoke_open_more();
                    crm.set_merge_search("Meena".into());
                    crm.invoke_merge_search_changed("Meena".into());
                }
            }
        }
        ("settings", "combo") | ("settings", "comboideas") | ("settings", "combolow") | ("settings", "combo4") => {
            // Plan a combo (Promotion PRD §5.3): its ideas, and Kurti + T-shirt at a price.
            crate::ctx::go(ctx, "offers");
            use retail_store::combos::PartKind;
            match extra {
                "comboideas" => crate::combo_plan::open(ctx),
                "combolow" => crate::combo_plan::plan(ctx, &[(PartKind::Item, "Kurti"), (PartKind::Item, "T-shirt")], "1000"),
                "combo4" => crate::combo_plan::plan(ctx, &[(PartKind::Item, "Kurti"), (PartKind::Item, "T-shirt"), (PartKind::Item, "Pant"), (PartKind::Brand, "Demo Occasion")], "4000"),
                _ => crate::combo_plan::plan(ctx, &[(PartKind::Item, "Kurti"), (PartKind::Item, "T-shirt")], "1599"),
            }
        }
        ("reports", "activity") | ("reports", "byperson") => {
            // Oversight (Users and Access PRD §11): Lakshmi's day at the counter, with pieces
            // taken off bills, then the activity log or By person.
            let owner = ctx.actor();
            let added = ctx.store.borrow_mut().add_cashier(&owner, "Lakshmi", "7294");
            if let Ok(id) = added {
                let _ = ctx.store.borrow_mut().set_allowances(&owner, id, retail_store::people::Allowances::SENIOR_STAFF);
            }
            if let Some(u) = person(ctx, "Lakshmi") {
                let _ = ctx.store.borrow().note_sign_in(&u);
                *ctx.user.borrow_mut() = Some(u);
            }
            crate::home::apply_user(ctx);
            crate::ctx::go(ctx, "bill");
            let b = ui.global::<crate::Bill>();
            let found = ctx.store.borrow().search_variants("kurti", 3).unwrap_or_default();
            for v in &found {
                b.invoke_scan(v.barcode.clone().into());
            }
            b.invoke_remove(0);
            b.invoke_step_qty(0, 1);
            b.invoke_step_qty(0, -1);
            b.invoke_remove(0);
            b.invoke_remove(0);
            *ctx.user.borrow_mut() = Some(owner);
            crate::home::apply_user(ctx);
            crate::ctx::go(ctx, "reports");
            let a = ui.global::<crate::Admin>();
            a.set_period(0);
            a.set_report(9);
            a.set_r_act_view(if extra == "byperson" { 1 } else { 0 });
            a.invoke_report_changed();
        }
        ("home", "printtags") | ("home", "counter") | ("bill", "dues") => {
            // Senior staff at the counter (Users and Access PRD §6.1): dues collected from the
            // customer card, and price tags printed from Home.
            let owner = ctx.actor();
            let added = ctx.store.borrow_mut().add_cashier(&owner, "Kavya", "7294");
            if let Ok(id) = added {
                let limit = if extra == "counter" { retail_domain::Paise::from_rupees(200) } else { retail_domain::Paise::ZERO };
                let _ = ctx.store.borrow_mut().set_allowances(&owner, id, retail_store::people::Allowances { expense_limit: limit, ..retail_store::people::Allowances::SENIOR_STAFF });
            }
            if let Some(u) = person(ctx, "Lakshmi") {
                *ctx.user.borrow_mut() = Some(u);
            }
            crate::home::apply_user(ctx);
            crate::ctx::go(ctx, page);
            if extra == "counter" {
                // Every tile an employee can have.
            } else if page == "home" {
                let h = ui.global::<crate::Home>();
                h.set_pt_search("kurti".into());
                h.invoke_pt_changed();
                h.set_pt_open(true);
            } else {
                let b = ui.global::<crate::Bill>();
                b.set_cust_phone("9845012345".into());
                b.invoke_customer_phone_changed("9845012345".into());
                b.invoke_customer_save();
            }
        }
        ("home", "employee") | ("bill", "employee") => {
            // An employee's session (Users and Access PRD §5, §7): counter work only.
            let owner = ctx.actor();
            let _ = ctx.store.borrow_mut().add_cashier(&owner, "Lakshmi", "7294");
            if let Some(u) = person(ctx, "Lakshmi") {
                *ctx.user.borrow_mut() = Some(u);
            }
            crate::home::apply_user(ctx);
            crate::ctx::go(ctx, page);
        }
        ("stock", "unsaved") => {
            // A vendor bill started with no vendor chosen, then left for Products: kept, with
            // the reminder on Add stock.
            let s = ui.global::<crate::Stock>();
            s.invoke_new_bill();
            s.set_vendor_index(-1);
            let found = ctx.store.borrow().search_variants("kurti", 2).unwrap_or_default();
            for v in found {
                s.invoke_scan(v.barcode.clone().into());
            }
            crate::ctx::go(ctx, "products");
            crate::ctx::go(ctx, "stock");
        }
        ("stock-new", "newvendor") => {
            // The New vendor window on the vendor bill, its state box searchable (LR_PICK).
            ui.global::<crate::Stock>().set_vendor_open(true);
        }
        ("stock-new", "samevendor") | ("stock-new", "alikevendor") => {
            // The same vendor typed again: refused with the one to use (its GSTIN), or a name
            // a letter or two from another's, asked about once.
            let s = ui.global::<crate::Stock>();
            s.set_vendor_open(true);
            if extra == "samevendor" {
                s.set_v_name("Metro Apparels".into());
                s.set_v_gstin("29BBBBB0000B1ZP".into());
            } else {
                s.set_v_name("Kanchi Silk Weaver".into());
                s.set_v_state(retail_store::setup::STATES.iter().position(|(c, _)| *c == "33").map(|i| i as i32).unwrap_or(-1));
            }
            s.invoke_save_vendor();
        }
        ("onboarding", "gst") | ("onboarding", "nogst") => {
            // Shop setup's GST step: the state where the shop is (LR_PICK opens its list).
            let ob = ui.global::<crate::Onboard>();
            ob.set_step(1);
            ob.set_gst_registered(extra == "gst");
        }
        ("stock", "cleartags") => {
            // Clear the waiting tags without printing: the question first.
            crate::ctx::go(ctx, "stock");
            ui.global::<crate::Stock>().set_tc_open(true);
        }
        ("stock", "tagprint") => {
            // Print tags for a vendor bill of 25 sizes, more than the list shows at once (the
            // demo's waiting tags were printed when the bills came in).
            crate::ctx::go(ctx, "stock");
            let bill = ctx.store.borrow().purchase_bills(None).ok().and_then(|b| b.into_iter().find(|b| b.supplier_bill_no == "MAW-2611-014"));
            let view = bill.and_then(|b| ctx.store.borrow().purchase_bill_view(b.id).ok());
            if let Some(view) = view {
                let lines: Vec<(i64, i64)> = view.lines.iter().map(|l| (l.variant_id, ((l.qty.milli() + 999) / 1000).max(1))).collect();
                crate::tags::print_bill(ctx, &lines);
            }
        }
        ("signin", "typed") => {
            // Six digits typed on the sign-in PIN pad: six dots, no empty ones.
            crate::ctx::go(ctx, "signin");
            ui.global::<crate::SignIn>().set_pin("258025".into());
        }
        ("signin", "paused") => {
            // Five wrong PINs for the owner's name pause it (Users and Access PRD §8a); the
            // sixth try is told how long to wait.
            crate::ctx::go(ctx, "signin");
            let si = ui.global::<crate::SignIn>();
            for _ in 0..6 {
                si.invoke_submit("1111".into());
            }
        }
        ("signin", "locked") | ("bill", "lockheld") => {
            // Auto-lock (Users and Access PRD §8): Lakshmi's bill held when the app locked by
            // itself, then the owner looking at Held bills.
            let owner = ctx.actor();
            let _ = ctx.store.borrow_mut().add_cashier(&owner, "Lakshmi", "7294");
            if let Some(u) = person(ctx, "Lakshmi") {
                *ctx.user.borrow_mut() = Some(u);
            }
            crate::home::apply_user(ctx);
            crate::ctx::go(ctx, "bill");
            let found = ctx.store.borrow().search_variants("kurti", 2).unwrap_or_default();
            for v in found {
                ui.global::<crate::Bill>().invoke_scan(v.barcode.clone().into());
            }
            crate::lock::lock(ctx, Some(30));
            if page == "bill" {
                *ctx.user.borrow_mut() = Some(owner);
                crate::home::apply_user(ctx);
                crate::ctx::go(ctx, "bill");
                ui.global::<crate::Bill>().invoke_open_held();
            }
        }
        ("settings", "people") | ("settings", "firstpin") | ("settings", "allowances") | ("settings", "removeperson") => {
            // People who use the app (Users and Access PRD §8, §10): a cashier who signed in,
            // one switched off, and the dialog to choose one's own PIN.
            let owner = ctx.actor();
            {
                let mut st = ctx.store.borrow_mut();
                if let Ok(id) = st.add_cashier(&owner, "Suresh", "6183") {
                    let _ = st.set_person_active(&owner, id, false);
                }
                let _ = st.add_cashier(&owner, "Lakshmi", "7294");
            }
            if let Some(u) = person(ctx, "Lakshmi") {
                let _ = ctx.store.borrow().note_sign_in(&u);
            }
            crate::ctx::go(ctx, "settings");
            crate::admin::refresh_settings(ctx);
            settings_section(ctx, 0, 0.0);
            if extra == "firstpin" {
                crate::home::open_pin_change(ctx, 1, None);
            }
            if extra == "removeperson"
                && let Some(p) = ctx.store.borrow().people().unwrap_or_default().into_iter().find(|p| p.user.name == "Suresh")
            {
                ui.global::<crate::Admin>().invoke_ask_remove_person(p.user.id as i32);
            }
            if extra == "allowances"
                && let Some(p) = ctx.store.borrow().people().unwrap_or_default().into_iter().find(|p| p.user.name == "Lakshmi")
            {
                crate::access::open(ctx, p.user.id);
            }
        }
        ("settings", "owners") | ("settings", "nocode") | ("settings", "recovery") | ("signin", "forgot") => {
            // 4c (Users and Access PRD §15 Q3, Q7, Q8): a second owner, the shop's hours with a
            // cashier's late sign-in, the recovery code, and Forgot your PIN?.
            let owner = ctx.actor();
            {
                let mut st = ctx.store.borrow_mut();
                let _ = st.add_cashier(&owner, "Lakshmi", "7294");
                if extra != "nocode" {
                    let _ = st.add_second_owner(&owner, "Arjun", "6391");
                }
                let _ = st.set_shop_hours(&owner, Some(retail_store::owners::ShopHours { open: 570, close: 1260 }));
                if extra == "nocode" {
                    let _ = st.conn().execute("UPDATE users SET recovery_hash = '' WHERE role = 'owner'", []);
                }
            }
            if let Some(u) = person(ctx, "Arjun") {
                let _ = ctx.store.borrow().note_sign_in(&u);
            }
            if extra == "forgot" {
                crate::lock::lock(ctx, None);
                let si = ui.global::<crate::SignIn>();
                si.set_fg_open(true);
                si.set_fg_code("K7QM 4PXR 9TWE".into());
                si.invoke_fg_submit();
                si.set_fg_pin("".into());
                si.set_fg_pin2("".into());
            } else {
                crate::ctx::go(ctx, "settings");
                crate::admin::refresh_settings(ctx);
                settings_section(ctx, 0, 0.0);
                if extra == "nocode" {
                    ui.global::<crate::Admin>().set_user_role(2);
                }
                if extra == "recovery" {
                    crate::owners::make_and_show(ctx);
                }
            }
        }
        ("home", "crash") => {
            // A real failure caught, so its note is written by the same hook as in the shop.
            let dir = std::env::temp_dir().join("local-retail-demo").join("crash-scene");
            let _ = std::fs::remove_dir_all(&dir);
            crate::crash::install(&dir);
            let _ = std::panic::catch_unwind(|| panic!("a made-up failure for the demo"));
            *ctx.data_dir.borrow_mut() = Some(dir);
            crate::ctx::go(ctx, "home");
        }
        ("home", "update") | ("home", "updatestaff") | ("settings", "update") | ("home", "updating") | ("home", "updateconfirm") => {
            // A newer version found (PRD §24 Updates); the demo never looks on the internet.
            let ui = ctx.ui();
            let app = ui.global::<crate::App>();
            app.set_updates_ready(true);
            app.set_update_version("1.0.1".into());
            app.set_update_notes("Bills print faster on the bill printer. Fixed the GST total on returns with a discount.".into());
            app.set_update_status("Version 1.0.1 is ready to install. Looked at 10:32.".into());
            match extra {
                "updating" => {
                    app.set_update_state("downloading".into());
                    app.set_update_progress("42%".into());
                }
                "updateconfirm" => app.set_update_confirm(true),
                _ => {}
            }
            if extra == "updatestaff" {
                let owner = ctx.actor();
                let _ = ctx.store.borrow_mut().add_cashier(&owner, "Lakshmi", "7294");
                if let Some(u) = person(ctx, "Lakshmi") {
                    *ctx.user.borrow_mut() = Some(u);
                }
                crate::home::apply_user(ctx);
            }
            if page == "settings" {
                crate::ctx::go(ctx, "settings");
                crate::admin::refresh_settings(ctx);
                settings_section(ctx, 8, 0.0);
            } else {
                crate::ctx::go(ctx, "home");
            }
        }
        ("home", "clock") => {
            // As if the computer's clock went back after the last bill.
            let ahead = retail_store::clock::fmt_date(retail_store::clock::today() + time::Duration::days(3));
            let _ = ctx.store.borrow().conn().execute("UPDATE sales_invoices SET date = ?1 WHERE id = (SELECT MAX(id) FROM sales_invoices)", [&ahead]);
            crate::ctx::go(ctx, "home");
        }
        ("settings", "phonewifi") => {
            // A code that works only on the shop's Wi-Fi.
            settings_section(ctx, 9, 0.0);
            let ui = ctx.ui();
            let phones = ui.global::<crate::Phones>();
            phones.set_qr(crate::cloud::qr_image("LR1.DEMO"));
            phones.set_wifi_only(true);
            phones.set_mode("scan".into());
        }
        ("settings", variant @ ("relay" | "relay-edit" | "relay-error")) => {
            settings_section(ctx, 9, 0.0);
            let window = ctx.ui();
            let phones = window.global::<crate::Phones>();
            phones.set_remote(true);
            if variant != "relay" {
                phones.set_editing_relay(true);
                phones.set_relay("https://relay.example.org".into());
                phones.set_relay_draft(phones.get_relay());
                if variant == "relay-error" {
                    phones.set_relay_error("Couldn’t reach this relay. Check the address.".into());
                }
            }
        }
        ("settings", x) if x.starts_with("section") => {
            // Any Settings section from the top, `settings:section3`.
            crate::ctx::go(ctx, "settings");
            crate::admin::refresh_settings(ctx);
            settings_section(ctx, x.trim_start_matches("section").parse().unwrap_or(0), 0.0);
        }
        ("settings", "printers") => {
            // Settings → Printers with bills going to the bill printer as printer dots (PRD §18.2).
            let _ = ctx.store.borrow_mut().set_setting("printer.thermal_mode", "escpos");
            let _ = ctx.store.borrow_mut().set_setting("printer.tags_mode", "tspl");
            crate::ctx::go(ctx, "settings");
            crate::admin::refresh_settings(ctx);
            settings_section(ctx, 1, 0.0);
        }
        ("settings", "festivals") | ("settings", "templates") | ("settings", "salebudget") | ("settings", "yearplan") => {
            // The year's sales (Promotion PRD §11.3): festival dates, templates, and budgets.
            crate::ctx::go(ctx, "offers");
            let owner = ctx.actor();
            let t = retail_store::clock::today();
            let fy_next = |m: time::Month, d: u8| {
                let y = if (m as u8) < (t.month() as u8) || ((m as u8) == (t.month() as u8) && d < t.day()) { t.year() + 1 } else { t.year() };
                time::Date::from_calendar_date(y, m, d).unwrap_or(t)
            };
            {
                let mut st = ctx.store.borrow_mut();
                let _ = st.add_festival(&owner, "Christmas", fy_next(time::Month::December, 25), true);
                let _ = st.add_festival(&owner, "Sankranti", fy_next(time::Month::January, 14), false);
                let _ = st.add_festival(&owner, "Shop anniversary", fy_next(time::Month::March, 3), true);
                let shirts = retail_store::campaigns::SaleTerms {
                    name: "Christmas sale".into(),
                    starts: fy_next(time::Month::December, 19),
                    ends: fy_next(time::Month::December, 25),
                    off: retail_store::campaigns::SaleOff::Percent(1_500),
                    scope: retail_store::campaigns::SaleScope::All,
                    stack: false,
                    review: None,
                    min_pieces: 1,
                    min_spend: retail_domain::Paise::ZERO,
                    plan: retail_store::campaigns::SalePlan { budget: retail_domain::Paise::from_rupees(25_000), ..Default::default() },
                };
                let _ = st.approve_sale(&owner, &shirts);
                let _ = st.save_sale_template(&owner, &shirts);
            }
            crate::campaigns::refresh(ctx);
            let p = ui.global::<crate::Promo>();
            match extra {
                "festivals" => crate::campaigns::open_festivals(ctx),
                "templates" => p.invoke_open_goals(),
                "salebudget" => {
                    crate::campaigns::open_plan(ctx);
                    p.set_name("Week sale".into());
                    p.set_off_value("20".into());
                    p.set_scope_kind(0);
                    p.set_budget("5000".into());
                    p.set_keep_template(true);
                    crate::campaigns::check(ctx);
                }
                _ => {}
            }
        }
        ("settings", "cleardeeper") | ("settings", "broken") => {
            // Clearance planned ahead (Promotion PRD §11.2), and broken sizes as candidates (§5.7).
            age_silk_bill(ctx);
            crate::ctx::go(ctx, "offers");
            crate::campaigns::open_clearance_for(ctx, 90, None);
            let p = ui.global::<crate::Promo>();
            if extra == "broken" {
                crate::campaigns::set_source(ctx, 1);
            } else {
                p.set_step_on(retail_store::clock::display_date(retail_store::clock::today() + time::Duration::days(14)).into());
                p.set_step_most("35".into());
                p.set_stop_reorder(true);
                crate::campaigns::check(ctx);
            }
        }
        ("settings", "vendorsale") | ("settings", "funded") => {
            // A sale a vendor pays part of (Promotion PRD §6, §9): planning it, and once
            // shirts sold in it, Claim on its row.
            crate::ctx::go(ctx, "offers");
            let p = ui.global::<crate::Promo>();
            crate::campaigns::open_plan(ctx);
            p.set_name("Metro shirt week".into());
            p.set_off_value("20".into());
            p.set_scope_kind(0);
            p.set_vendor_index(1);
            p.set_vendor_share("50".into());
            p.set_vendor_cap("5000".into());
            crate::campaigns::check(ctx);
            if extra == "funded" {
                p.invoke_approve();
                for q in ["t-shirt black m", "pant grey 32"] {
                    let v = ctx.store.borrow().search_variants(q, 1).ok().and_then(|v| v.into_iter().next());
                    if let Some(v) = v {
                        let owner = ctx.actor();
                        let cart = retail_store::sales::Cart { lines: vec![retail_store::sales::CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: retail_domain::Qty::ONE.0, discount: retail_store::sales::CartDiscount::None, rate_override_bps: None }], ..Default::default() };
                        let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total).unwrap_or_default();
                        let co = retail_store::sales::Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(retail_domain::accounting::PaymentMode::Cash, total)], client_key: retail_store::sales::new_client_key(), stock_override: Some(retail_store::sales::OwnerOverride { owner: owner.clone(), reason: "Demo".into() }), tailoring_order_id: None, advance_applied: retail_domain::Paise::ZERO };
                        let _ = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &co);
                    }
                }
                crate::campaigns::refresh(ctx);
            }
        }
        ("settings", "compare") | ("settings", "goals") | ("settings", "goalbig") => {
            // Start from a goal and compare offers (Promotion PRD §6 steps 1 and 6, §16).
            crate::ctx::go(ctx, "offers");
            let p = ui.global::<crate::Promo>();
            match extra {
                "goals" => p.invoke_open_goals(),
                "goalbig" => crate::compare::pick_goal(ctx, 2),
                _ => {
                    crate::campaigns::open_plan(ctx);
                    p.set_name("Kurti week".into());
                    p.set_off_value("20".into());
                    let kurti = { use slint::Model; (0..p.get_scope_values().row_count()).find(|i| p.get_scope_values().row_data(*i).is_some_and(|v| v == "Kurti")) };
                    p.set_scope_value(kurti.unwrap_or(0) as i32);
                    crate::campaigns::check(ctx);
                    crate::compare::open(ctx);
                }
            }
        }
        ("settings", "comboset") | ("settings", "pairs") => {
            // A curated set (Promotion PRD §5.5): a kurti in two sizes with any T-shirt; and the
            // owner's items that go together (§7.2).
            crate::ctx::go(ctx, "offers");
            use retail_store::combos::PartKind;
            let owner = ctx.actor();
            if extra == "pairs" {
                let _ = ctx.store.borrow_mut().add_item_pair(&owner, "Kurti", "Pant", "Same colour family");
                let _ = ctx.store.borrow_mut().add_item_pair(&owner, "Shirt", "Pant", "");
                crate::combo_plan::open_pairs(ctx);
                let p = ui.global::<crate::Promo>();
                p.set_pr_lead(0);
                return;
            }
            let kurti = ctx.store.borrow().search_variants("kurti", 20).unwrap_or_default().into_iter().find(|v| v.product_name.contains("Kurti"));
            if let Some(k) = kurti {
                let labels: Vec<String> = ctx.store.borrow().product_variants(k.product_id).unwrap_or_default().iter().map(|v| [v.size.as_str(), v.color.as_str()].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" · ")).collect();
                let keep: Vec<&str> = labels.iter().take(2).map(String::as_str).collect();
                crate::combo_plan::plan_set(ctx, k.product_id, &keep, &[(PartKind::Item, "T-shirt")], "1499");
                let p = ui.global::<crate::Promo>();
                p.set_cb_name("Festive set".into());
                p.set_cb_set_note("Teal kurti with a black T-shirt; show them together near the door".into());
            }
        }
        ("settings", "salereview") | ("settings", "again") => {
            // A sale that is over, reviewed (Promotion PRD §17.2): the Saree festival ends.
            crate::ctx::go(ctx, "offers");
            let owner = ctx.actor();
            let t = retail_store::clock::today();
            let terms = retail_store::campaigns::SaleTerms {
                name: "Kurti week".into(),
                starts: t,
                ends: t + time::Duration::days(3),
                off: retail_store::campaigns::SaleOff::Percent(1_000),
                scope: retail_store::campaigns::SaleScope::All,
                stack: false,
                review: None,
                min_pieces: 1,
                min_spend: retail_domain::Paise::ZERO,
                plan: Default::default(),
            };
            let id = ctx.store.borrow_mut().approve_sale(&owner, &terms);
            if let Ok(id) = id {
                for q in ["kurti teal l", "kurti mustard m", "t-shirt black m"] {
                    let v = ctx.store.borrow().search_variants(q, 1).ok().and_then(|v| v.into_iter().next());
                    if let Some(v) = v {
                        let cart = retail_store::sales::Cart { lines: vec![retail_store::sales::CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: retail_domain::Qty::ONE.0, discount: retail_store::sales::CartDiscount::None, rate_override_bps: None }], ..Default::default() };
                        let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total).unwrap_or_default();
                        let co = retail_store::sales::Checkout { upi_id: None, upi_waiting: retail_domain::Paise::ZERO, payments: vec![(retail_domain::accounting::PaymentMode::Cash, total)], client_key: retail_store::sales::new_client_key(), stock_override: Some(retail_store::sales::OwnerOverride { owner: owner.clone(), reason: "Demo".into() }), tailoring_order_id: None, advance_applied: retail_domain::Paise::ZERO };
                        let _ = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &co);
                    }
                }
                let _ = ctx.store.borrow_mut().end_sale(&owner, id);
                if extra == "again" {
                    // Run again… after the owner's call (Promotion PRD §11.3).
                    let _ = ctx.store.borrow_mut().record_sale_verdict(&owner, id, retail_store::campaigns::SaleVerdict::Change, "Start it a week before the wedding season next time");
                    crate::campaigns::refresh(ctx);
                    crate::campaigns::open_again(ctx, id);
                    return;
                }
                crate::campaigns::open_review(ctx, id);
                let p = ui.global::<crate::Promo>();
                p.set_rv_verdict(1);
                p.set_rv_note("Start it a week before the wedding season next time".into());
            }
        }
        ("settings", "buyget") => {
            // Planning Buy 2 get 1 free on vests (Promotion PRD §5.2).
            crate::ctx::go(ctx, "offers");
            let p = ui.global::<crate::Promo>();
            p.invoke_plan();
            p.set_name("Vest offer".into());
            p.set_off_kind(2);
            p.set_off_value("2".into());
            p.set_free_pieces("1".into());
            p.set_scope_kind(0);
            p.invoke_scope_changed();
            p.invoke_changed();
        }
        ("reports", "sizes") => {
            // Size curves: Bought against sold for Kurtis, by size.
            let a = ui.global::<crate::Admin>();
            a.set_report(0);
            a.set_r_sales(crate::admin::S_BOUGHT);
            a.set_period(crate::admin::P_YEAR);
            a.set_r_cut(retail_store::cuts::ItemCut::Size.index(&[]));
            crate::admin::show_all(&a);
            crate::admin::show_only(ctx, &retail_store::cuts::ItemCut::Name, "p:kurti", "Kurti");
            a.invoke_report_changed();
        }
        ("reports", "mix") | ("reports", "showonly") => {
            // Any mix of details (the user, 2026-11-27): the best-selling brand in its
            // best-selling size, by colour; `showonly` with Show only open on sizes.
            use retail_store::cuts::ItemCut;
            let a = ui.global::<crate::Admin>();
            a.set_report(0);
            a.set_r_sales(crate::admin::S_ITEMS);
            a.set_period(crate::admin::P_YEAR);
            crate::admin::show_all(&a);
            a.set_r_cut(ItemCut::Item.index(&[]));
            for cut in [ItemCut::Brand, ItemCut::Size] {
                if let Some((key, name)) = crate::admin::groups_on_screen(ctx, &cut).into_iter().find(|(k, _)| !k.ends_with(':')) {
                    crate::admin::show_only(ctx, &cut, &key, &name);
                }
            }
            a.set_r_cut(ItemCut::Colour.index(&[]));
            a.invoke_report_changed();
            if extra == "showonly" {
                a.invoke_rf_show();
                a.set_rf_cut(ItemCut::Size.index(&[]) - 2);
                a.invoke_rf_cut_changed();
            }
        }
        ("money", "receipt") => {
            // Recording an expense with its receipt attached, not saved yet.
            let a = ui.global::<crate::Admin>();
            a.set_exp_amount("480".into());
            a.set_exp_note("Tea and snacks, Diwali week".into());
            a.set_exp_mode(0);
            let dir = std::env::temp_dir().join("local-retail-demo").join("receipts");
            let _ = std::fs::create_dir_all(&dir);
            let photo = dir.join("IMG-20261121-WA0034.jpg");
            let _ = std::fs::write(&photo, sample_bill_photo(6));
            crate::bill_files::receipts_add(ctx, &[photo]);
        }
        ("reports", "expenses") | ("reports", "receipt") => {
            // Books → Expenses opened to Electricity, and its receipt (PRD §15).
            let a = ui.global::<crate::Admin>();
            a.set_report(8);
            a.set_r_book(3);
            a.set_period(0);
            a.set_r_within("Electricity".into());
            a.invoke_report_changed();
            if extra == "receipt" {
                let today = retail_store::clock::today();
                let id = ctx.store.borrow().expenses(today, today, Some("Electricity")).ok().and_then(|l| l.first().map(|e| e.id));
                if let Some(id) = id {
                    a.invoke_r_open(id as i32);
                }
            }
        }
        ("stock", "tags") => {
            // Metro's draft just added to stock: its pieces wait for their tags (B4).
            let draft = ctx.store.borrow().purchase_bills(Some("draft")).ok().and_then(|b| b.into_iter().next());
            if let Some(d) = draft {
                let owner = ctx.actor();
                let _ = ctx.store.borrow_mut().post_purchase(&owner, d.id, &[]);
            }
            crate::stock::refresh_list(ctx);
        }
        ("stock", "bill") | ("stock", "billcomp") | ("stock", "confirm") | ("vendors", "bill") => {
            // The wholesale bill with its photo; on Vendors, opened from the statement. With
            // "billcomp", in a Composition shop like the user's: our cost with the GST.
            if extra == "billcomp" {
                composition(ctx);
            }
            let st = ui.global::<crate::Stock>();
            let bill = ctx.store.borrow().purchase_bills(None).ok().and_then(|b| b.into_iter().find(|b| b.supplier_bill_no == "MAW-2611-014"));
            if let Some(b) = bill {
                if page == "vendors" {
                    let metro = ctx.store.borrow().vendors("Metro").ok().and_then(|v| v.first().map(|x| x.id));
                    if let Some(id) = metro {
                        ui.global::<crate::People>().invoke_open_statement("vendor".into(), id as i32);
                    }
                }
                // A second file: the PDF they emailed.
                let owner = ctx.actor();
                let _ = ctx.store.borrow_mut().attach_bill_file(&owner, b.id, &retail_store::bill_files::NewBillFile { name: "MAW-2611-014.pdf".into(), bytes: sample_bill_pdf("Metro Apparel Wholesale - Invoice MAW-2611-014") });
                st.invoke_open_bill(b.id as i32);
                if extra == "confirm" {
                    if let Some(f) = ctx.store.borrow().bill_files(b.id).ok().and_then(|f| f.into_iter().next()) {
                        st.invoke_vb_remove(f.id as i32);
                    }
                }
            }
        }
        ("stock-new", "notfound") | ("stock-new", "newitem") | ("stock-new", "added") => {
            // New items inside the vendor bill (B2): a new bill from Metro with one item
            // already on it, then a jacket the shop has never had, typed in the search.
            let st = ui.global::<crate::Stock>();
            st.invoke_new_bill();
            st.set_vendor_index(0);
            st.set_supplier_no("MAW-2611-044".into());
            let kurti = ctx.store.borrow().search_variants("kurti teal m", 1).ok().and_then(|v| v.first().map(|x| x.variant_id));
            if let Some(vid) = kurti {
                st.invoke_add_item(vid as i32);
                st.invoke_edit_line(0, "qty".into(), "6".into());
            }
            st.set_search("denim jacket".into());
            st.invoke_search_changed("denim jacket".into());
            if extra != "notfound" {
                st.invoke_add_new_item();
                let p = ui.global::<crate::Products>();
                p.invoke_start_empty();
                let owner = ctx.actor();
                let _ = ctx.store.borrow_mut().add_detail_value(&owner, retail_store::details::Detail::Item, "Jacket");
                let _ = ctx.store.borrow_mut().add_detail_value(&owner, retail_store::details::Detail::Model("Demo Basics".into()), "Denim");
                p.set_brand("Demo Basics".into());
                p.invoke_detail_picked(crate::lists::BRAND, "Demo Basics".into());
                p.set_item("Jacket".into());
                p.invoke_detail_picked(crate::lists::ITEM, "Jacket".into());
                p.set_model("Denim".into());
                p.invoke_detail_picked(crate::lists::MODEL, "Denim".into());
                p.set_hsn("6201".into());
                for (slot, v) in [(crate::lists::SIZES, "M"), (crate::lists::SIZES, "L"), (crate::lists::SIZES, "XL"), (crate::lists::COLOURS, "BLUE")] {
                    p.invoke_detail_picked(slot, v.into());
                }
                p.set_price("2499".into());
                p.set_mrp("2999".into());
                p.set_cost("1350".into());
                p.invoke_build_matrix();
                for (i, q) in ["4", "6", "2"].iter().enumerate() {
                    p.invoke_edit_draft(i as i32, "qty".into(), (*q).into());
                }
                if extra == "added" {
                    p.invoke_save();
                }
            }
        }
        ("stock-new", "prices") | ("stock-new", "nobillno") | ("stock-new", "composition") | ("stock-new", "billdisc") | ("stock-new", "billdiscok") => {
            // Selling price and margin on each line (B3): a new price typed on one, the
            // vendor's codes, and a rate that leaves another below the safe price. With
            // "nobillno", their bill number is missing and Check and add to stock stops. With
            // "composition", our cost (with the GST) under each price on their bill. With
            // "billdisc", their 2% off the whole bill, before GST ("billdiscok": then checked).
            if extra == "composition" {
                composition(ctx);
            }
            let st = ui.global::<crate::Stock>();
            st.invoke_new_bill();
            st.set_vendor_index(0);
            if extra != "nobillno" {
                st.set_supplier_no("MAW-2611-051".into());
            }
            for (q, rate, sell, code) in [("kurti mustard m", "520", "999", "DE-STR-M"), ("kurti teal l", "520", "", "DE-STR-L"), ("t-shirt black m", "760", "", "DB-EV-M")] {
                let vid = ctx.store.borrow().search_variants(q, 1).ok().and_then(|v| v.first().map(|x| x.variant_id));
                if let Some(vid) = vid {
                    st.invoke_add_item(vid as i32);
                    let i = slint::Model::row_count(&st.get_lines()) as i32 - 1;
                    st.invoke_edit_line(i, "qty".into(), "6".into());
                    st.invoke_edit_line(i, "rate".into(), rate.into());
                    st.invoke_edit_line(i, "sell".into(), sell.into());
                    st.invoke_edit_line(i, "code".into(), code.into());
                }
            }
            if extra == "nobillno" {
                st.set_supplier_no_missing(true);
                st.invoke_review();
            }
            if extra.starts_with("billdisc") {
                st.set_bill_discount("2%".into());
                st.invoke_edit_line(-1, "billdisc".into(), "2%".into());
                if extra == "billdiscok" {
                    for i in 0..slint::Model::row_count(&st.get_lines()) as i32 {
                        st.invoke_edit_line(i, "tag".into(), "0".into());
                    }
                    st.invoke_review();
                }
            }
        }
        ("stock-new", "itemtotals") => {
            // An item's sizes together on the vendor bill, with all of them added up under the
            // last (the user, 2026-12-06); a size put on after another item still joins them.
            let st = ui.global::<crate::Stock>();
            st.invoke_new_bill();
            st.set_vendor_index(0);
            st.set_supplier_no("MAW-2612-070".into());
            for (q, size, qty, rate) in [("kurti mustard", "M", "4", "520"), ("kurti mustard", "L", "6", "520"), ("t-shirt black", "M", "6", "260"), ("kurti mustard", "XL", "2", "540"), ("t-shirt black", "L", "4", "260")] {
                if let Some(v) = sized(ctx, q, size) {
                    st.invoke_add_item(v.variant_id as i32);
                    let lines: Vec<crate::StockLine> = slint::Model::iter(&st.get_lines()).collect();
                    let i = lines.iter().position(|l| l.detail.contains(&v.sku)).unwrap_or(0) as i32;
                    st.invoke_edit_line(i, "qty".into(), qty.into());
                    st.invoke_edit_line(i, "rate".into(), rate.into());
                }
            }
        }
        ("stock-new", "long") | ("stock-new", "longbig") | ("stock-new", "longend") => {
            // A long vendor bill, as a paper one is typed in at the counter (the user,
            // 2026-12-13: each line took too much height): fourteen sizes of three items, most
            // with our tag, one with their one code, one with a code on each piece, two still
            // to choose; a new selling price, a discount, and a cost above the safe price.
            // "longbig": with Bigger text and buttons. "longend": the keyboard on the last line.
            if extra == "longbig" {
                ui.global::<crate::Theme>().set_scale(1.2);
            }
            let st = ui.global::<crate::Stock>();
            st.invoke_new_bill();
            st.set_vendor_index(0);
            st.set_supplier_no("MAW-2612-114".into());
            let rows: [(&str, &str, &str, &str, &str, &str, &str); 14] = [
                ("kurti mustard", "M", "4", "520", "", "", "0"),
                ("kurti mustard", "L", "6", "520", "", "", "0"),
                ("kurti mustard", "XL", "2", "540", "", "", "0"),
                ("kurti teal", "M", "4", "520", "", "1049", "0"),
                ("kurti teal", "L", "6", "520", "", "", "0"),
                ("kurti teal", "XL", "2", "540", "", "", "-"),
                ("t-shirt black", "S", "3", "260", "", "", "0"),
                ("t-shirt black", "M", "6", "260", "", "", "0"),
                ("t-shirt black", "L", "6", "260", "5", "", "0"),
                ("t-shirt black", "XL", "3", "280", "", "", "1"),
                ("t-shirt navy", "M", "6", "260", "", "", "0"),
                ("t-shirt navy", "L", "6", "690", "", "", "-"),
                ("pant grey", "32", "4", "980", "", "", "0"),
                ("pant grey", "34", "5", "980", "", "", "2"),
            ];
            for (n, (q, size, qty, rate, disc, sell, tag)) in rows.into_iter().enumerate() {
                if let Some(v) = sized(ctx, q, size) {
                    // "longend": the last line's quantity takes the keyboard as it is drawn, as
                    // after Which sizes.
                    if extra == "longend" && n == 13 {
                        st.set_focus_qty(13);
                    }
                    st.invoke_add_item(v.variant_id as i32);
                    let lines: Vec<crate::StockLine> = slint::Model::iter(&st.get_lines()).collect();
                    let i = lines.iter().position(|l| l.detail.contains(&v.sku)).unwrap_or(0) as i32;
                    st.invoke_edit_line(i, "qty".into(), qty.into());
                    st.invoke_edit_line(i, "rate".into(), rate.into());
                    if !disc.is_empty() {
                        st.invoke_edit_line(i, "discount".into(), disc.into());
                    }
                    if !sell.is_empty() {
                        st.invoke_edit_line(i, "sell".into(), sell.into());
                    }
                    if tag != "-" {
                        st.invoke_edit_line(i, "tag".into(), tag.into());
                    }
                    if tag == "1" {
                        st.invoke_open_tags(i);
                        st.invoke_pc_done("8901000004417".into());
                    }
                }
            }
            if extra == "longend" {
                // Drawn once, as a window on screen is at once, so the lines are there when it
                // is brought into view (a picture draws nothing until it is taken).
                let _ = ui.window().take_snapshot();
                crate::stock::show_line(ctx, 13);
            }
        }
        ("stock-new", "newprice") | ("stock-new", "newpriceok") | ("products", "olderprice") | ("products", "editolder") | ("bill", "olderprice") | ("stock-new", "olderprice") | ("stock-new", "split") => {
            // A new selling price on the vendor bill (the user, 2026-12-06): the new pieces are
            // kept apart at it, with the MRP moved; the pieces in the shop stay at their price.
            // "newpriceok": the check says so. "olderprice": the bill added to stock, then the
            // product page, New bill's search, and Which sizes on the next vendor bill.
            // "editolder": Edit product, each price of a size with its date and pieces.
            let st = ui.global::<crate::Stock>();
            if extra == "editolder" {
                // The pieces in the shop came six months ago, so their price is from then.
                let _ = ctx.store.borrow().conn().execute("UPDATE variants SET created_at = datetime('now', 'localtime', '-6 months') WHERE price_since IS NULL", []);
            }
            st.invoke_new_bill();
            st.set_vendor_index(0);
            st.set_supplier_no("MAW-2612-071".into());
            for (size, rate, sell) in [("M", "560", "1049"), ("L", "560", "1299")] {
                if let Some(v) = sized(ctx, "kurti mustard", size) {
                    st.invoke_add_item(v.variant_id as i32);
                    let i = slint::Model::row_count(&st.get_lines()) as i32 - 1;
                    st.invoke_edit_line(i, "qty".into(), "6".into());
                    st.invoke_edit_line(i, "rate".into(), rate.into());
                    st.invoke_edit_line(i, "sell".into(), sell.into());
                    if extra != "newprice" {
                        st.invoke_edit_line(i, "tag".into(), "0".into());
                    }
                }
            }
            if extra != "newprice" {
                st.invoke_review();
            }
            if page != "stock-new" || extra == "olderprice" || extra == "split" {
                st.invoke_post();
                let found = ctx.store.borrow().search_variants("kurti mustard", 20).unwrap_or_default();
                match page {
                    "products" => {
                        if let Some(v) = found.first() {
                            crate::products::open_detail(ctx, v.product_id);
                        }
                        if extra == "editolder" {
                            ui.global::<crate::Products>().invoke_edit_product();
                        }
                    }
                    "bill" => {
                        // The older pieces on the bill, the split under it, and the search.
                        crate::ctx::go(ctx, "bill");
                        let b = ui.global::<crate::Bill>();
                        for v in found.iter().filter(|v| v.size == "L" || (v.size == "M" && !v.older())) {
                            b.invoke_pick_result(v.variant_id as i32);
                        }
                    }
                    _ if extra == "split" => {
                        // The next vendor bill: the found item and a line of a size at two
                        // prices say how many pieces are at each.
                        crate::ctx::go(ctx, "stock-new");
                        st.invoke_new_bill();
                        st.set_vendor_index(0);
                        st.set_supplier_no("MAW-2612-080".into());
                        if let Some(v) = found.iter().find(|v| !v.older() && v.size == "L") {
                            st.invoke_add_item(v.variant_id as i32);
                            st.invoke_edit_line(0, "qty".into(), "4".into());
                        }
                        st.set_search("kurti mustard".into());
                        st.invoke_search_changed("kurti mustard".into());
                    }
                    _ => {
                        crate::ctx::go(ctx, "stock-new");
                        st.invoke_new_bill();
                        st.set_vendor_index(0);
                        st.set_search("kurti mustard".into());
                        st.invoke_search_changed("kurti mustard".into());
                        st.invoke_pick_item(0);
                    }
                }
            }
        }
        ("stock-new", "found") | ("stock-new", "sizes") => {
            // A search on the vendor bill lists each item once, set apart from the bill under
            // it; with "sizes", Which sizes for the first item, one ticked and one on the bill.
            let st = ui.global::<crate::Stock>();
            st.invoke_new_bill();
            st.set_vendor_index(0);
            st.set_supplier_no("MAW-2611-051".into());
            let vid = ctx.store.borrow().search_variants("kurti mustard l", 1).ok().and_then(|v| v.first().map(|x| x.variant_id));
            if let Some(vid) = vid {
                st.invoke_add_item(vid as i32);
                st.invoke_edit_line(0, "qty".into(), "6".into());
                st.invoke_edit_line(0, "rate".into(), "520".into());
            }
            let words = if extra == "sizes" { "kurti" } else { "demo" };
            st.set_search(words.into());
            st.invoke_search_changed(words.into());
            if extra == "sizes" {
                st.invoke_pick_item(0);
                st.invoke_sz_set(0, true);
            }
        }
        ("stock-new", "tags") => {
            // How each line's pieces are tagged (PRD §7.3a): our tag on one, their QR code on
            // another, and nothing chosen on the third, which Check and add to stock names.
            composition(ctx);
            let st = ui.global::<crate::Stock>();
            st.invoke_new_bill();
            st.set_vendor_index(0);
            st.set_supplier_no("MAW-2611-060".into());
            for (q, rate) in [("kurti mustard m", "520"), ("kurti teal l", "520"), ("t-shirt black m", "260")] {
                if let Some(vid) = ctx.store.borrow().search_variants(q, 1).ok().and_then(|v| v.first().map(|x| x.variant_id)) {
                    st.invoke_add_item(vid as i32);
                    let i = slint::Model::row_count(&st.get_lines()) as i32 - 1;
                    st.invoke_edit_line(i, "qty".into(), "6".into());
                    st.invoke_edit_line(i, "rate".into(), rate.into());
                }
            }
            st.invoke_edit_line(0, "tag".into(), "0".into());
            st.invoke_edit_line(1, "tag".into(), "1".into());
            st.invoke_open_tags(1);
            st.invoke_pc_done("https://qr.example.in/kurti/8901000000606?size=L".into());
            st.invoke_review();
        }
        ("stock-new", "files") | ("stock-new", "fileerror") => {
            // The draft waiting for the owner, with a photo and a PDF attached on screen.
            let st = ui.global::<crate::Stock>();
            let draft = ctx.store.borrow().purchase_bills(Some("draft")).ok().and_then(|b| b.into_iter().next());
            if let Some(d) = draft {
                st.invoke_open_bill(d.id as i32);
                let dir = std::env::temp_dir().join("local-retail-demo").join("bill-files");
                let _ = std::fs::create_dir_all(&dir);
                let photo = dir.join("IMG-20261121-WA0012.jpg");
                let pdf = dir.join("MAW-2611-031 invoice.pdf");
                let _ = std::fs::write(&photo, sample_bill_photo(2));
                let _ = std::fs::write(&pdf, sample_bill_pdf("Metro Apparel Wholesale - Invoice MAW-2611-031"));
                let mut paths = vec![photo, pdf];
                if extra == "fileerror" {
                    let heic = dir.join("IMG_0042.HEIC");
                    let _ = std::fs::write(&heic, [&[0u8, 0, 0, 0x18][..], b"ftypheic", &[0; 40]].concat());
                    paths.push(heic);
                }
                crate::bill_files::editor_add(ctx, &paths);
            }
        }
        ("vendors", "history") | ("vendors", "compare") | ("vendors", "terms") | ("vendors", "edit") => {
            vendor_history(ctx);
            let p = ui.global::<crate::People>();
            if extra == "compare" {
                p.invoke_open_compare();
            } else if extra == "terms" {
                let id = ctx.store.borrow().vendors("City").ok().and_then(|v| v.first().map(|x| x.id));
                if let Some(id) = id {
                    p.invoke_open_vendor(id as i32);
                    p.invoke_vt_open_now();
                }
            } else if let Some(id) = ctx.store.borrow().vendors("Metro").ok().and_then(|v| v.first().map(|x| x.id)) {
                p.invoke_open_vendor(id as i32);
                if extra == "edit" {
                    p.invoke_ve_open_now();
                }
            }
        }
        ("vendors", "twice") | ("vendors", "join") | ("vendors", "joinask") => {
            // Two records of one vendor made before the check (as a shop that used 1.0.18 and
            // earlier may have): the notice on Vendors, Same vendor twice?, and its question.
            let metro = ctx.store.borrow().vendors("Metro").ok().and_then(|v| v.first().map(|x| x.id));
            let Some(metro) = metro else { return };
            let dup = {
                let st = ctx.store.borrow();
                let _ = st.conn().execute(
                    "INSERT INTO vendors(name, phone, state_code, gstin, created_at) VALUES ('METRO APPAREL WHOLSALE', '9800000011', '29', '29BBBBB0000B1ZP', '2026-11-02 11:00:00')",
                    [],
                );
                st.conn().last_insert_rowid()
            };
            let owner = ctx.actor();
            let _ = ctx.store.borrow_mut().add_opening_balance(&owner, "vendor", dup, retail_domain::Paise::from_rupees(3_150), "2025 khata");
            crate::people::refresh_vendors_pub(ctx);
            let p = ui.global::<crate::People>();
            if extra != "twice" {
                p.invoke_open_vendor(metro as i32);
                p.invoke_vj_open_now();
                if extra == "joinask" {
                    p.invoke_vj_pick(dup as i32);
                }
            }
        }
        ("vendors", "delete") | ("vendors", "deletekept") => {
            // Delete vendor: one added by mistake is asked about; one with bills is kept,
            // saying why.
            let id = if extra == "delete" {
                let owner = ctx.actor();
                let input = retail_store::parties::VendorInput { name: "Sri Ganesh Textiles".into(), state_code: "29".into(), ..Default::default() };
                ctx.store.borrow_mut().save_vendor(&owner, None, &input).ok()
            } else {
                ctx.store.borrow().vendors("Metro").ok().and_then(|v| v.first().map(|x| x.id))
            };
            let Some(id) = id else { return };
            crate::people::refresh_vendors_pub(ctx);
            let p = ui.global::<crate::People>();
            p.invoke_open_vendor(id as i32);
            p.invoke_vd_ask();
        }
        ("vendors", "statement") => {
            let metro = ctx.store.borrow().vendors("Metro").ok().and_then(|v| v.first().map(|x| x.id));
            if let Some(id) = metro {
                let owner = ctx.actor();
                let _ = ctx.store.borrow_mut().add_opening_balance(&owner, "vendor", id, retail_domain::Paise::from_rupees(4_200), "2025 khata");
                let _ = ctx.store.borrow_mut().pay_vendor(&owner, id, retail_domain::accounting::PaymentMode::Bank, retail_domain::Paise::from_rupees(5_000), "Cheque 004411");
                ui.global::<crate::People>().invoke_customers_changed();
                ui.global::<crate::People>().invoke_open_statement("vendor".into(), id as i32);
            }
        }
        ("stock-return", _) => {
            let s = ui.global::<crate::Stock>();
            s.invoke_open_return();
            s.set_r_vendor(0);
            let vid = ctx.store.borrow().search_variants("kurti teal", 1).ok().and_then(|v| v.first().map(|x| x.variant_id));
            if let Some(vid) = vid {
                s.invoke_r_add(vid as i32);
            }
        }
        ("reports", x) if x.starts_with("ret") && x.len() == 4 => {
            // Reports → Sales → Returns → Show: ret1 by reason … ret6 outside the usual rules,
            // after a defect return, a size return, and a claim.
            let owner = ctx.actor();
            let found = ctx.store.borrow().search_variants("kurti teal", 1).ok().and_then(|v| v.into_iter().next());
            if let Some(v) = found {
                for (reason, cond, resp, dest) in [
                    ("Size too small", "New, with tags", "Not sure, check later", retail_store::returns::Destination::Available),
                    ("Manufacturing defect", "Damaged or defective", "Maker or vendor quality", retail_store::returns::Destination::Damaged),
                    ("Size too large", "Fine after a check", "Not sure, check later", retail_store::returns::Destination::Available),
                ] {
                    let cart = Cart {
                        lines: vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }],
                        ..Default::default()
                    };
                    let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total).unwrap_or_default();
                    let checkout = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
                    let sale = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &checkout);
                    if let Ok(sale) = sale {
                        let line = ctx.store.borrow().return_info(sale.invoice_id).ok().and_then(|i| i.lines.first().map(|l| l.line_id)).unwrap_or(0);
                        let req = retail_store::returns::ReturnRequest {
                            invoice_id: sale.invoice_id,
                            lines: vec![(line, Qty::ONE)],
                            reason: reason.into(),
                            destination: dest,
                            settlement: retail_store::returns::Settlement::Refund(if dest == retail_store::returns::Destination::Damaged { PaymentMode::Upi } else { PaymentMode::Cash }),
                            client_key: new_client_key(),
                            late_override: None,
                            condition: cond.into(),
                            responsibility: resp.into(),
                            claim: String::new(),
                        };
                        let _ = ctx.store.borrow_mut().post_return(&owner, &req);
                    }
                }
                let held = ctx.store.borrow().held_items().ok().and_then(|h| h.into_iter().next());
                if let Some(h) = held {
                    let src = ctx.store.borrow().claim_sources(h.variant_id).ok().and_then(|s| s.into_iter().next());
                    if let Some(src) = src {
                        let _ = ctx.store.borrow_mut().open_vendor_claim(&owner, h.id, Qty::ONE, src.vendor_id, src.bill_id, "Seam opens at the side");
                    }
                }
            }
            let a = ui.global::<crate::Admin>();
            a.set_report(0);
            a.set_r_sales(crate::admin::S_RETURNS);
            a.set_r_ret(x[3..].parse().unwrap_or(1));
            a.set_period(crate::admin::P_YEAR);
            a.invoke_report_changed();
        }
        ("reports", "cmp08") | ("home", "cmp08") => {
            // The demo shop as a composition shop from the start, with a few of its bills in the
            // quarter just ended: the reminder on Home, and Composition tax on Reports.
            let owner = ctx.actor();
            let _ = ctx.store.borrow_mut().set_gst_scheme(&owner, retail_domain::gst::GstScheme::Composition, "", true);
            let (this_q, _) = retail_store::gst_scheme::quarter_of(retail_store::clock::today());
            if let Some(last) = this_q.previous_day() {
                let _ = ctx.store.borrow().conn().execute(
                    "UPDATE sales_invoices SET date = ?1 WHERE id IN (SELECT id FROM sales_invoices WHERE status = 'final' AND cancelled_at IS NULL ORDER BY id LIMIT 6)",
                    [retail_store::clock::fmt_date(last)],
                );
            }
            crate::ctx::go(ctx, page);
            if page == "reports" {
                crate::composition::open(ctx);
            }
        }
        ("settings", "gstscheme") => {
            // The demo shop is Regular; Composition chosen, with the question.
            settings_section(ctx, 5, 0.0);
            let a = ui.global::<crate::Admin>();
            a.set_gs_choice(1);
            a.invoke_gs_ask();
        }
        ("settings", "returns") => {
            settings_section(ctx, 3, -560.0);
        }
        ("returns", "noreturns") => {
            // A kurti sold today under the shop's no returns: Returns offers an exchange only.
            let owner = ctx.actor();
            let found = ctx.store.borrow().search_variants("kurti teal", 1).ok().and_then(|v| v.into_iter().next());
            if let Some(v) = found {
                let cart = Cart {
                    lines: vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }],
                    ..Default::default()
                };
                let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total).unwrap_or_default();
                let checkout = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
                let sale = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &checkout);
                if let Ok(sale) = sale {
                    crate::ctx::go(ctx, "returns");
                    ui.global::<crate::Returns>().invoke_choose(sale.invoice_id as i32);
                }
            }
        }
        ("returns", "dues") | ("returns", "duesdone") => {
            // Lakshmi's kurti, ₹400 paid and the rest left due, brought back for exchange:
            // only what she paid is credit, and the unpaid part comes off her dues.
            let owner = ctx.actor();
            let found = ctx.store.borrow().search_variants("kurti teal", 1).ok().and_then(|v| v.into_iter().next());
            if let Some(v) = found {
                let cart = Cart {
                    lines: vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::None, rate_override_bps: None }],
                    customer: Some(CartCustomer { name: "Lakshmi Rao".into(), phone: "9845012345".into(), ..Default::default() }),
                    ..Default::default()
                };
                let checkout = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, Paise::from_rupees(400))], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
                let sale = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &checkout);
                match sale {
                    Ok(sale) => {
                        crate::ctx::go(ctx, "returns");
                        let r = ui.global::<crate::Returns>();
                        r.invoke_choose(sale.invoice_id as i32);
                        r.set_settle(1);
                        if extra == "duesdone" {
                            r.invoke_submit();
                        }
                    }
                    Err(e) => eprintln!("returns:dues: {e}"),
                }
            }
        }
        ("returns", "nobill") => {
            // Exchange only without a bill: a shirt sold six weeks ago, its bill lost.
            let r = ui.global::<crate::Returns>();
            let owner = ctx.actor();
            let _ = ctx.store.borrow_mut().set_no_bill_policy(&owner, retail_store::nobill::NoBillPolicy::ExchangeOnly);
            let found = ctx.store.borrow().search_variants("kurti teal", 1).ok().and_then(|v| v.into_iter().next());
            if let Some(v) = found {
                let cart = Cart {
                    lines: vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::ONE.0, discount: CartDiscount::Percent(1_000), rate_override_bps: None }],
                    discount_reason: "Regular customer".into(),
                    ..Default::default()
                };
                let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total).unwrap_or_default();
                let checkout = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
                let sale = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &checkout);
                if let Ok(sale) = sale {
                    let _ = ctx.store.borrow().conn().execute("UPDATE sales_invoices SET date = date('now', '-42 days') WHERE id = ?1", [sale.invoice_id]);
                }
                // Other bills with this item in the last month are moved back too, so none is found.
                let _ = ctx.store.borrow().conn().execute(
                    "UPDATE sales_invoices SET date = date('now', '-50 days') WHERE date > date('now', '-31 days') AND id IN (SELECT invoice_id FROM sales_lines WHERE variant_id = ?1)",
                    [v.variant_id],
                );
                r.set_find(v.barcode.clone().into());
                r.invoke_find_changed(v.barcode.clone().into());
                r.invoke_nb_start();
                r.set_nb_why("Regular customer, bought it last month and lost the bill".into());
                r.set_nb_phone("9845011223".into());
            }
        }
        ("returns", _) => {
            let r = ui.global::<crate::Returns>();
            if extra == "held" || extra == "claims" || extra == "answer" {
                // Two pieces back with a stitching problem, held for repair, and the
                // owner deciding on one of them.
                let owner = ctx.actor();
                let found = ctx.store.borrow().search_variants("kurti teal", 1).ok().and_then(|v| v.into_iter().next());
                if let Some(v) = found {
                    let cart = Cart {
                        lines: vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::units(2).0, discount: CartDiscount::None, rate_override_bps: None }],
                        ..Default::default()
                    };
                    let total = ctx.store.borrow().preview_sale(&cart).map(|p| p.totals.grand_total).unwrap_or_default();
                    let checkout = Checkout { upi_id: None, upi_waiting: Paise::ZERO, payments: vec![(PaymentMode::Cash, total)], client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO };
                    let sale = ctx.store.borrow_mut().finalize_sale(&owner, &cart, &checkout);
                    if let Ok(sale) = sale {
                        let line = ctx.store.borrow().return_info(sale.invoice_id).ok().and_then(|i| i.lines.first().map(|l| l.line_id)).unwrap_or(0);
                        let req = retail_store::returns::ReturnRequest {
                            invoice_id: sale.invoice_id,
                            lines: vec![(line, Qty::units(2))],
                            reason: "Stitching or fabric problem".into(),
                            destination: retail_store::returns::Destination::Repair,
                            settlement: retail_store::returns::Settlement::Refund(PaymentMode::Cash),
                            client_key: new_client_key(),
                            late_override: None,
                            condition: "Needs repair or alteration".into(),
                            responsibility: "Maker or vendor quality".into(),
                            claim: String::new(),
                        };
                        let _ = ctx.store.borrow_mut().post_return(&owner, &req);
                    }
                }
                if extra != "held" {
                    // One of the two is claimed from the vendor bill it came on.
                    let held = ctx.store.borrow().held_items().ok().and_then(|h| h.into_iter().next());
                    if let Some(h) = held {
                        let src = ctx.store.borrow().claim_sources(h.variant_id).ok().and_then(|s| s.into_iter().next());
                        if let Some(src) = src {
                            let _ = ctx.store.borrow_mut().open_vendor_claim(&owner, h.id, Qty::ONE, src.vendor_id, src.bill_id, "Seam opens at the side after one wear");
                        }
                    }
                    crate::ctx::go(ctx, "returns");
                    if extra == "answer" {
                        let claim = ctx.store.borrow().vendor_claims(true).ok().and_then(|c| c.into_iter().next());
                        if let Some(c) = claim {
                            crate::returns::open_claim(ctx, c.id);
                        }
                    }
                    return;
                }
                crate::ctx::go(ctx, "returns");
                let first = ctx.store.borrow().held_items().ok().and_then(|h| h.first().map(|x| x.id));
                if let Some(id) = first {
                    crate::returns::open_held(ctx, id);
                    r.set_hd_option(1);
                    r.set_hd_qty("1".into());
                    r.set_hd_worth("300".into());
                    r.set_hd_note("Small stain on the sleeve".into());
                    r.invoke_hd_changed();
                }
                return;
            }
            r.set_find("9845012345".into());
            r.invoke_find_changed("9845012345".into());
            let first = ctx.store.borrow().find_bills_for_return("9845012345").ok().and_then(|m| m.first().map(|x| x.invoice_id));
            if let Some(id) = first {
                r.invoke_choose(id as i32);
            }
            if extra == "defect" {
                r.set_reason(retail_store::returns::REASONS.iter().position(|x| *x == "Damaged when bought").unwrap_or(0) as i32);
                r.invoke_reason_changed();
            }
            if extra == "late" {
                // The bill's dates have passed: the return becomes a defect or service claim.
                if let Some(id) = first {
                    let _ = ctx.store.borrow().conn().execute("UPDATE sales_invoices SET return_by = date('now', '-20 days'), exchange_by = date('now', '-1 days') WHERE id = ?1", [id]);
                    r.invoke_choose(id as i32);
                    r.set_reason(retail_store::returns::REASONS.iter().position(|x| *x == "Stitching or fabric problem").unwrap_or(0) as i32);
                    r.invoke_reason_changed();
                    r.set_refund_mode(2);
                    r.invoke_submit();
                    r.set_lc_found("Seam opened at the side on the first wash; checked at the counter".into());
                }
            }
        }
        ("tailoring-new", _) => {
            let t = ui.global::<crate::Tailor>();
            t.set_phone("9845012345".into());
            t.invoke_phone_changed("9845012345".into());
            match extra {
                "pieces" => {
                    t.invoke_step_pieces(0, 1);
                    t.set_advance("300".into());
                    t.invoke_advance_edited();
                }
                "measures" => t.invoke_change_measures(0),
                // "Add a job…", the last choice of What to stitch.
                "addjob" => t.invoke_job_type_changed(0, slint::Model::row_count(&t.get_job_types()) as i32 - 1),
                _ => {}
            }
        }
        _ => {}
    }
}

/// A vest added as already in the shop whose old tag was already on another item, so three
/// pieces wait for a new tag (switch-over module §3).
fn shelf_piece_waiting(ctx: &Shared) {
    use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
    let owner = ctx.actor();
    let taken = ctx.store.borrow().search_variants("", 1).ok().and_then(|v| v.first().map(|x| x.barcode.clone())).unwrap_or_default();
    let input = ProductInput {
        sub_item: String::new(),
        item: "Vest".into(),
        model: String::new(),
        brand: String::new(),
        department: String::new(),
        category: String::new(),
        kind: ProductKind::Garment,
        hsn: "6109".into(),
        unit: "PCS".into(),
        reorder_level: 0,
        attributes: vec![],
        variants: vec![VariantInput { size: "L".into(), price: rs(399), mrp: rs(399), ..Default::default() }],
    };
    let line = retail_store::shelf::ShelfLine { qty: retail_domain::Qty(3000), unit_cost: rs(220), old_tag: taken };
    let _ = ctx.store.borrow_mut().add_from_shelf(&owner, &input, &[line]);
}

/// Two months of bills for the vendor history and comparison: Metro's earlier bill at other
/// rates, a second vendor for T-shirts and kurtis, and kurtis sent back to Metro.
fn vendor_history(ctx: &Shared) {
    let owner = ctx.actor();
    let t = retail_store::clock::today();
    let find = |q: &str| ctx.store.borrow().search_variants(q, 1).ok().and_then(|v| v.into_iter().next());
    let metro = ctx.store.borrow().vendors("Metro").ok().and_then(|v| v.first().map(|x| x.id));
    let Some(metro) = metro else { return };
    let city = ctx.store.borrow_mut().save_vendor(&owner, None, &VendorInput { name: "City Garments Agency".into(), state_code: "29".into(), phone: "9845098450".into(), payment_terms_days: 15, ..Default::default() });
    let Ok(city) = city else { return };
    let post = |vendor_id: i64, no: &str, day: time::Date, lines: &[(&str, i64, i64)]| {
        let lines: Vec<PurchaseLineDraft> = lines.iter().filter_map(|(q, n, r)| find(q).map(|v| PurchaseLineDraft { variant_id: v.variant_id, qty: Qty::units(*n), rate: rs(*r), discount_bps: 0, gst_rate_bps: 500, ..Default::default() })).collect();
        let d = PurchaseDraft { vendor_id, supplier_bill_no: no.into(), bill_date: day, received_date: day, bill_discount: Default::default(), round_off: Paise::ZERO, notes: String::new(), lines };
        let mut st = ctx.store.borrow_mut();
        if let Ok(id) = st.save_purchase_draft(&owner, None, &d) {
            let _ = st.post_purchase(&owner, id, &[]);
        }
    };
    let before = t - time::Duration::days(58);
    post(metro, "MAW-2609-102", before, &[("t-shirt black m", 10, 400), ("t-shirt black l", 10, 400), ("kurti mustard m", 6, 540), ("trouser khaki 32", 6, 780)]);
    post(city, "CGA/884", t - time::Duration::days(20), &[("t-shirt black m", 12, 445), ("t-shirt black l", 12, 445), ("kurti mustard m", 8, 498), ("kurti teal l", 6, 498)]);
    if let Some(k) = find("kurti mustard xl") {
        let line = retail_store::purchase::PurchaseReturnLine { variant_id: k.variant_id, qty: Qty::units(2), rate: rs(520), gst_rate_bps: 500 };
        let _ = ctx.store.borrow_mut().post_purchase_return(&owner, metro, &[line], "Stitching came undone", None);
    }
    let _ = ctx.store.borrow_mut().set_vendor_terms(&owner, metro, retail_store::vendor_history::VendorTerms { credit_days: 30, lead_days: 6, min_order: rs(15_000) });
}

/// The demo shop switched to Composition from the start, like the user's shop.
fn composition(ctx: &Shared) {
    let owner = ctx.actor();
    let _ = ctx.store.borrow_mut().set_gst_scheme(&owner, retail_domain::gst::GstScheme::Composition, "", true);
}
