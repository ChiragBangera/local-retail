//! Printing and PDF sharing through the operating system (PRD §18.2: OS print facilities are
//! the reliable baseline; no custom printer drivers).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use retail_docs::tspl::{Feed, Heat};
use retail_docs::{AnnualSummary, InvoiceData, InvoiceLine, MoneyBox, PaidRow, Renderer, SlipData, SlipJob, TaxRow, amount_in_words};
use retail_domain::Paise;
use retail_domain::accounting::PaymentMode;
use retail_domain::gst::{SupplyKind, pct};
use retail_store::Store;
use retail_store::clock::display_date;
use retail_store::setup::state_name;
use retail_store::tailoring_money::PaidFor;

use crate::{Shared, paths};

static RENDERER: OnceLock<Mutex<Renderer>> = OnceLock::new();

/// Looks through the computer's fonts in the background, and draws a receipt and a stitching
/// slip that go nowhere, so the first print of the day does not wait for either: fonts are only
/// read from the disk when something is drawn with them.
pub fn warm_up() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(|| {
        crate::timing::mark("fonts for printing: looking");
        let r = RENDERER.get_or_init(|| Mutex::new(Renderer::new()));
        crate::timing::mark("fonts for printing ready");
        for doc in first_docs() {
            // The renderer is let go between them, for a print or picture asked for meanwhile.
            let laid = r.lock().unwrap_or_else(|p| p.into_inner()).prepare(doc.as_doc());
            if let Ok(laid) = laid {
                let _ = laid.escpos(72.0);
            }
        }
        crate::timing::mark("a receipt and a slip drawn");
    });
}

/// What [`warm_up`] draws: every kind of text a receipt and a slip have.
fn first_docs() -> [Doc; 2] {
    let word = || "Local Retail".to_string();
    let money = || MoneyBox { total: "₹1".into(), paid: vec![PaidRow { label: word(), amount: "₹1".into(), when: vec![word()] }], left: "₹1".into(), ..Default::default() };
    let receipt = InvoiceData {
        shop_name: word(),
        title: word(),
        number: "1".into(),
        customer_name: word(),
        lines: vec![InvoiceLine { no: "1".into(), description: word(), qty: "1".into(), price: "₹1".into(), amount: "₹1".into(), ..Default::default() }],
        totals: vec![(word(), "₹1".into())],
        total: "₹1".into(),
        payments: vec!["Paid ₹1".into()],
        footer: word(),
        width: "80".into(),
        ..Default::default()
    };
    let job = SlipJob { job_type: word(), description: word(), measurements: vec![(word(), "1".into())], charge: "₹1".into(), ..Default::default() };
    let slip = SlipData { shop_name: word(), number: "1".into(), customer_name: word(), due: word(), jobs: vec![job], money: Some(money()), width: "80".into(), ..Default::default() };
    [Doc::Receipt(receipt), Doc::Slip(slip)]
}

pub(crate) fn renderer() -> &'static Mutex<Renderer> {
    RENDERER.get_or_init(|| Mutex::new(Renderer::new()))
}

/// The UPI QR for `amount` on a document, or `None` when nothing is to pay or the shop has
/// no UPI ID set up (UPI QR PRD §7). `shared` adds the tappable link for PDFs sent to phones.
pub fn upi_qr(store: &Store, upi_id: Option<i64>, amount: Paise, note: &str, reference: &str, shared: bool) -> Option<retail_docs::UpiQr> {
    let req = store.upi_request_for(upi_id, amount, note, reference).ok().flatten()?;
    retail_docs::UpiQr::new(&req, shared).ok()
}

/// The QR a bill paid by UPI was paid with, marked paid: all its UPI parts, on the UPI ID
/// the last one went to, with the bill's own note and reference, so it is the same QR a bill
/// printed with a QR carried (UPI QR PRD §5.4). A bill the owner edited counts the UPI it was
/// paid with before the change. `None` when no UPI was taken.
fn paid_upi_qr(store: &Store, inv: &retail_store::sales::InvoiceDoc, stitching: bool) -> Option<retail_docs::UpiQr> {
    // The latest first: what was paid later, this version's own payments, then what earlier versions carried.
    let own = inv.later.iter().rev().chain(inv.parts.iter().rev()).map(|p| (p.mode, p.upi_id, p.amount));
    let upi: Vec<_> = own.chain(inv.carried.iter().copied()).filter(|p| p.0 == PaymentMode::Upi).collect();
    let amount = upi.iter().map(|p| p.2).sum();
    let mut upi_id = upi.first()?.1;
    if stitching && upi_id.is_none() {
        upi_id = store.tailoring_upi().ok().flatten();
    }
    let req = store.upi_request_for(upi_id, amount, &format!("Bill {}", inv.number), &inv.number).ok().flatten()?;
    retail_docs::UpiQr::paid(&req).ok()
}

pub(crate) fn invoice_data(store: &Store, invoice_id: i64, width: &str, shared: bool) -> Result<InvoiceData, String> {
    let inv = store.invoice(invoice_id).map_err(|e| e.to_string())?;
    let still = store.bill_still_to_pay(invoice_id).map_err(|e| e.to_string())?;
    let c = &inv.company;
    // A stitching bill belongs to the tailoring business (Tailoring module §9): its own name,
    // no GSTIN, the order it is for, and its money in one box, in whole rupees like its slip.
    let stitching = store.stitching_doc(invoice_id).map_err(|e| e.to_string())?;
    let rupees = |p: Paise| if stitching.is_some() { crate::fmt::money_short(p).to_string() } else { p.format_inr() };
    let inter = inv.supply == SupplyKind::InterState;
    let mut tax: std::collections::BTreeMap<i64, (Paise, Paise, Paise, Paise)> = Default::default();
    let lines = inv
        .lines
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let e = tax.entry(l.rate_bps).or_default();
            e.0 += l.taxable;
            e.1 += l.cgst;
            e.2 += l.sgst;
            e.3 += l.igst;
            InvoiceLine {
                no: (i + 1).to_string(),
                description: l.description.clone(),
                hsn: l.hsn.clone(),
                qty: l.qty.to_string(),
                price: rupees(l.unit_price),
                discount: if l.discount.is_zero() { String::new() } else { l.discount.format_inr() },
                rate: format!("{}%", pct(l.rate_bps)),
                amount: rupees(l.net),
            }
        })
        .collect();
    let mut totals = vec![("Price before discount".to_string(), inv.gross.format_inr())];
    if !inv.discount.is_zero() {
        totals.push(("Discount".into(), format!("−{}", inv.discount.format_inr())));
    }
    // A bill keeps the scheme it was made under: a tax invoice with GST, or a bill of supply.
    let charges = inv.scheme.charges_gst();
    if charges {
        totals.push(("Value before GST".into(), inv.taxable.format_inr()));
    }
    if charges {
        // With one GST rate on the bill, the totals name it ("CGST 2.5%"), so a receipt needs
        // no separate rate line; with several, the receipt lists each rate (PRD §18.1).
        let (half, whole) = match tax.keys().collect::<Vec<_>>()[..] {
            [&r] => (format!(" {}%", pct(r / 2)), format!(" {}%", pct(r))),
            _ => (String::new(), String::new()),
        };
        if inter {
            totals.push((format!("IGST{whole}"), inv.igst.format_inr()));
        } else {
            totals.push((format!("CGST{half}"), inv.cgst.format_inr()));
            totals.push((format!("SGST{half}"), inv.sgst.format_inr()));
        }
    }
    if !inv.round_off.is_zero() {
        totals.push(("Round off".into(), inv.round_off.format_inr()));
    }
    // How it was paid, as it happened: each way with its amount, the bank account UPI went
    // to, the day when it came in later than the bill, and the UPI reference when typed. A
    // copy printed later says the same (the user, 2026-12-04).
    let mut payments: Vec<String> = Vec::new();
    for p in &inv.parts {
        payments.push(paid_line(p, inv.date));
        if !p.utr.is_empty() {
            payments.push(format!("UPI ref {}", utr_text(&p.utr)));
        }
    }
    if !inv.advance_applied.is_zero() && stitching.is_none() {
        for (i, l) in credit_lines(store, invoice_id, inv.advance_applied).into_iter().enumerate() {
            payments.insert(i, l);
        }
    }
    if inv.upi_waiting.0 > 0 && inv.cancelled_at.is_none() {
        payments.push(format!("To pay by UPI {}", inv.upi_waiting.format_inr()));
    }
    let place = if inv.customer_state.is_empty() { c.state_code.clone() } else { inv.customer_state.clone() };
    let cancelled = match &inv.cancelled_at {
        Some(at) => {
            let (day, time) = at.split_once(' ').unwrap_or((at.as_str(), ""));
            let day = retail_store::clock::parse_date(day).map(display_date).unwrap_or_else(|_| day.to_string());
            format!("Cancelled on {day} {}", time.get(..5).map(|t| format!("at {t}")).unwrap_or_default()).trim_end().to_string()
        }
        None => String::new(),
    };
    let business = stitching.as_ref().map(|s| &s.business);
    let pick = |own: Option<&String>, shop: &String| own.filter(|x| !x.is_empty()).cloned().unwrap_or_else(|| shop.clone());
    // A bill with money left, then or now, says it in the box; one paid at once lists how.
    let money = match &stitching {
        Some(s) => Some(money_box(inv.total, &s.paid, s.due_left)),
        None if inv.due.0 > 0 && cancelled.is_empty() => Some(bill_box(store, &inv)),
        None => None,
    };
    Ok(InvoiceData {
        shop_name: pick(business.map(|b| &b.name), &c.name),
        shop_address: pick(business.map(|b| &b.address), &c.address),
        shop_phone: pick(business.map(|b| &b.phone), &c.phone),
        shop_gstin: if stitching.is_some() { String::new() } else { c.gstin.clone() },
        title: if stitching.is_some() {
            "Bill".into()
        } else if charges {
            "Tax invoice".into()
        } else {
            "Bill of supply".into()
        },
        // The owner chose not to print the composition words at the top (2026-11-26); the
        // templates still print a declaration if one is given.
        declaration: String::new(),
        number: inv.number.clone(),
        date: display_date(inv.date),
        customer_name: inv.customer_name.clone(),
        customer_phone: inv.customer_phone.clone(),
        customer_gstin: inv.customer_gstin.clone(),
        place_of_supply: format!("{} ({place})", state_name(&place)),
        lines,
        tax_rows: if charges {
            tax.into_iter()
                .map(|(r, (t, cg, sg, ig))| TaxRow { rate: format!("{}%", pct(r)), taxable: t.format_inr(), cgst: cg.format_inr(), sgst: sg.format_inr(), igst: ig.format_inr() })
                .collect()
        } else {
            vec![]
        },
        inter_state: inter,
        totals,
        total: inv.total.format_inr(),
        amount_words: amount_in_words(inv.total.0),
        payments: if money.is_some() { Vec::new() } else { payments },
        money,
        footer: match business {
            Some(b) => format!("Thank you for choosing {}.", pick(Some(&b.name), &c.name)),
            None if c.invoice_footer.is_empty() => "Thank you for shopping with us.".into(),
            None => c.invoice_footer.clone(),
        },
        policy: match (inv.return_by, inv.exchange_by, inv.lines.iter().all(|l| l.hsn.starts_with("9988")) || inv.cancelled_at.is_some()) {
            (Some(r), Some(e), false) => format!("Return by {} · Exchange by {}", display_date(r), display_date(e)),
            // Sold with no returns: only the exchange date (Returns PRD §2).
            (None, Some(e), false) => format!("Exchange by {}", display_date(e)),
            _ => String::new(),
        },
        // A cancelled bill cannot be returned, so it carries no dates or barcode.
        // The short all-digit code (scans on 58 mm paper); the full number for an odd one.
        bill_bars: if cancelled.is_empty() { retail_docs::code128_bars(&retail_domain::numbering::bill_scan_code(&inv.number).unwrap_or_else(|| inv.number.clone())).unwrap_or_default() } else { String::new() },
        width: width.into(),
        // One QR per document: for the UPI it waits for, else what is left to pay; on a bill fully paid with
        // UPI in it, the same QR it was paid with, marked paid, so every copy prints the
        // bill as it was paid (the user, 2026-12-04); none on a cancelled bill.
        // A stitching bill's QR is on the tailoring business's own UPI ID.
        upi: if !cancelled.is_empty() {
            None
        } else if still.for_qr().0 > 0 {
            let upi_id = if stitching.is_some() { still.upi_id.or_else(|| store.tailoring_upi().ok().flatten()) } else { still.upi_id };
            upi_qr(store, upi_id, still.for_qr(), &format!("Bill {}", inv.number), &inv.number, shared)
        } else {
            paid_upi_qr(store, &inv, stitching.is_some())
        },
        cancelled,
        stitching: stitching.map(|s| retail_docs::StitchingPrint {
            order: s.order_number.clone(),
            booked: crate::fmt::date_text(&s.booked_on),
        }),
    })
}

/// "Paid by UPI to SBI current account ₹750.00", with "on 05 Dec 2026" when it came in after
/// the bill's day.
pub(crate) fn paid_line(p: &retail_store::sales::PaidPart, bill_day: time::Date) -> String {
    let to = if p.to.is_empty() { String::new() } else { format!(" to {}", p.to) };
    let later = match retail_store::clock::parse_date(&p.date) {
        Ok(d) if d != bill_day => format!(" on {}", display_date(d)),
        _ => String::new(),
    };
    format!("Paid by {}{to}{later} {}", p.mode.label(), p.amount.format_inr())
}

/// A 12-digit UPI reference in groups of four, as bank apps show it: "4321 0987 6543".
pub(crate) fn utr_text(utr: &str) -> String {
    let chars: Vec<char> = utr.chars().collect();
    chars.chunks(4).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}

/// What a bill not paid at once comes to, everything paid on it with its day, and what is
/// left. The lines add up to the total.
pub(crate) fn bill_box(store: &Store, inv: &retail_store::sales::InvoiceDoc) -> MoneyBox {
    let money = |p: Paise| -> String { crate::fmt::money_short(p).into() };
    let row = |label: &str, amount: Paise, when: Vec<String>| PaidRow { label: label.into(), amount: money(amount), when };
    let paid = |label: &str, p: &retail_store::sales::PaidPart| {
        let to = if p.to.is_empty() { String::new() } else { format!(" to {}", p.to) };
        let mut when = vec![format!("{} · {}{to}", crate::fmt::date_text(&p.date), p.mode.label())];
        if !p.utr.is_empty() {
            when.push(format!("UPI ref {}", utr_text(&p.utr)));
        }
        row(label, p.amount, when)
    };
    let mut rows = Vec::new();
    let credits = store.credits_on_bill(inv.id).unwrap_or_default();
    for c in &credits {
        rows.push(row("Exchange credit", c.used, vec![c.items.clone()]));
    }
    // An edited bill keeps what was paid on it before, each way with its days.
    for (mode, _, amount) in inv.carried.iter().rev() {
        let days: Vec<String> = store.days_paid_before(inv.id, *mode).unwrap_or_default().iter().map(|d| crate::fmt::date_text(d)).collect();
        rows.push(row("Paid", *amount, vec![if days.is_empty() { mode.label().to_string() } else { format!("{} · {}", days.join(", "), mode.label()) }]));
    }
    let before = inv.advance_applied - credits.iter().map(|c| c.used).sum::<Paise>() - inv.carried.iter().map(|c| c.2).sum::<Paise>();
    if before.0 > 0 {
        rows.push(row("Paid earlier", before, vec![]));
    }
    rows.extend(inv.parts.iter().map(|p| paid("Paid", p)));
    rows.extend(inv.later.iter().map(|p| paid("Paid later", p)));
    if inv.on_account.0 > 0 {
        rows.push(row("Paid on account", inv.on_account, vec![]));
    }
    if inv.off_by_returns.0 > 0 {
        rows.push(row("Goods returned", inv.off_by_returns, vec![]));
    }
    // UPI the bill still waits for is no payment yet: its own line beside what is left for
    // later, or itself what is left.
    if inv.left.0 > 0 && inv.upi_waiting.0 > 0 {
        rows.push(row("To pay now by UPI", inv.upi_waiting, vec![]));
    }
    let left = if inv.left.0 > 0 { inv.left } else { inv.upi_waiting };
    let settled = if inv.off_by_returns.0 > 0 { "NOTHING LEFT" } else { "PAID IN FULL" }.to_string();
    MoneyBox { total: money(inv.total), paid: rows, left: if left.0 > 0 { money(left) } else { String::new() }, settled }
}

/// What a stitching order comes to, what was paid on it (each time with its day and way), and
/// what is left, for the box on its slip and its bill. No payment yet reads "Advance paid ₹0".
fn money_box(total: Paise, paid: &[retail_store::tailoring_money::OrderPayment], left: Paise) -> MoneyBox {
    let mut rows: Vec<(PaidFor, Vec<&retail_store::tailoring_money::OrderPayment>)> = Vec::new();
    for p in paid {
        match rows.iter_mut().find(|(what, _)| *what == p.what) {
            Some((_, of)) => of.push(p),
            None => rows.push((p.what, vec![p])),
        }
    }
    let none = rows.is_empty().then(|| PaidRow { label: PaidFor::Advance.label().into(), amount: crate::fmt::money_short(Paise::ZERO).into(), when: vec![] });
    MoneyBox {
        total: crate::fmt::money_short(total).into(),
        paid: rows
            .into_iter()
            .map(|(what, of)| PaidRow {
                label: what.label().into(),
                amount: crate::fmt::money_short(of.iter().map(|p| p.amount).sum()).into(),
                when: of
                    .iter()
                    .map(|p| {
                        let when = format!("{} · {}", crate::fmt::date_text(&p.date), p.mode.label());
                        if of.len() == 1 { when } else { format!("{when} {}", crate::fmt::money_short(p.amount)) }
                    })
                    .collect(),
            })
            .chain(none)
            .collect(),
        left: if left.0 > 0 { crate::fmt::money_short(left).into() } else { String::new() },
        ..Default::default()
    }
}

pub(crate) fn slip_data(ctx: &Shared, order_id: i64) -> Result<SlipData, String> {
    let store = ctx.store.borrow();
    let o = store.tailoring_order(order_id).map_err(|e| e.to_string())?;
    let c = store.company().map_err(|e| e.to_string())?;
    let width = store.setting("printer.thermal_width").ok().flatten().unwrap_or_else(|| "80".into());
    let s = &o.summary;
    // The order slip carries the tailoring business's name (Tailoring module §9).
    let own = store.tailoring_business().map(|b| b.name).unwrap_or_default();
    Ok(SlipData {
        shop_name: if own.is_empty() { c.name } else { own },
        number: s.number.clone(),
        booked: crate::fmt::date_text(&s.booked_on),
        customer_name: s.customer_name.clone(),
        customer_phone: s.customer_phone.clone(),
        trial: crate::fmt::day_text(&s.trial_on),
        due: crate::fmt::day_text(&s.due_on),
        jobs: o
            .jobs
            .iter()
            .map(|j| SlipJob {
                job_type: retail_store::tailoring::pieces_label(j.pieces, &j.job_type),
                description: j.description.clone(),
                fabric: if j.fabric_source == "shop" { "Cloth from our shop".into() } else { "Customer's own cloth".into() },
                measurements: j.measurements.clone(),
                instructions: j.instructions.clone(),
                charge: if s.own_use { String::new() } else { crate::fmt::money_short(j.line_charge()).into() },
            })
            .collect(),
        money: if s.own_use || s.total.is_zero() {
            None
        } else {
            Some(money_box(s.total, &store.order_payments(order_id).map_err(|e| e.to_string())?, s.left))
        },
        width,
        upi: if s.left.0 > 0 && s.is_open() { upi_qr(&store, store.tailoring_upi().ok().flatten(), s.left, &format!("Stitching {}", s.number), &s.number, false) } else { None },
    })
}

/// What paid a shop bill before its money: each exchange credit used, with what came back and
/// from which bill, and (for a bill the owner edited) what was paid on it before.
pub(crate) fn credit_lines(store: &Store, invoice_id: i64, advance: retail_domain::Paise) -> Vec<String> {
    let credits = store.credits_on_bill(invoice_id).unwrap_or_default();
    let mut out: Vec<String> = credits
        .iter()
        .map(|c| {
            let from = if c.from_bill.is_empty() { String::new() } else { format!(" from {}", c.from_bill) };
            format!("Exchange credit {} ({}{from}) {}", c.number, c.items, c.used.format_inr())
        })
        .collect();
    let rest = advance - credits.iter().map(|c| c.used).sum::<retail_domain::Paise>();
    if rest.0 > 0 {
        // An edited bill says how each part was paid.
        let mut carried: Vec<(PaymentMode, retail_domain::Paise)> = Vec::new();
        for (mode, _, amount) in store.invoice(invoice_id).map(|d| d.carried).unwrap_or_default() {
            match carried.iter_mut().find(|(m, _)| *m == mode) {
                Some((_, a)) => *a += amount,
                None => carried.push((mode, amount)),
            }
        }
        if carried.is_empty() {
            out.push(format!("Advance paid earlier {}", rest.format_inr()));
        }
        out.extend(carried.iter().map(|(mode, amount)| format!("Paid earlier by {} {}", mode.label(), amount.format_inr())));
    }
    out
}

pub(crate) fn temp_pdf(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("local-retail-print");
    let _ = std::fs::create_dir_all(&dir);
    dir.join(format!("{}.pdf", name.replace(['/', '\\', ' '], "-")))
}

/// The printers the computer has, as the last look found them (2026-11-28). Asking takes a
/// while: on Windows it runs PowerShell, which takes seconds, and far longer when a printer is
/// switched off or Windows' printing service is stuck. Settings froze while it waited, so the
/// asking is done in the background and the window never waits for it.
static PRINTERS: Mutex<Option<Vec<String>>> = Mutex::new(None);
static LOOKING: AtomicBool = AtomicBool::new(false);

/// The printers the last finished look found; `None` before any look has finished.
pub fn printers_found() -> Option<Vec<String>> {
    PRINTERS.lock().ok().and_then(|p| p.clone())
}

/// Looks for printers in the background and hands what was found to `done`, on that
/// background thread (`None`: the computer did not answer). False, and `done` is dropped,
/// when a look is already under way.
pub fn look_for_printers(done: impl FnOnce(Option<Vec<String>>) + Send + 'static) -> bool {
    if LOOKING.swap(true, Ordering::SeqCst) {
        return false;
    }
    std::thread::spawn(move || {
        let found = list_printers();
        if let (Some(f), Ok(mut p)) = (&found, PRINTERS.lock()) {
            *p = Some(f.clone());
        }
        LOOKING.store(false, Ordering::SeqCst);
        done(found);
    });
    true
}

/// Printers the OS knows about, or `None` when it does not answer within half a minute.
/// Slow: call it only away from the window's thread ([`look_for_printers`]).
fn list_printers() -> Option<Vec<String>> {
    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-NonInteractive", "-Command", "Get-Printer | Select-Object -ExpandProperty Name"]);
        c
    } else {
        let mut c = Command::new("lpstat");
        c.arg("-e");
        c
    };
    let out = output_within(paths::quiet(&mut cmd), Duration::from_secs(30))?;
    Some(String::from_utf8_lossy(&out).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
}

/// What a program printed, or `None` if it could not start or has not finished within `limit`
/// (it is stopped then, so a stuck one does not stay behind).
fn output_within(cmd: &mut Command, limit: Duration) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        buf
    });
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return reader.join().ok(),
            Ok(None) if started.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// Sends a PDF to a printer through the operating system (`lp` on macOS and Linux; on Windows
/// the PDF program's PrintTo, which not every PDF program has: the last resort there). Empty
/// `printer` means the system default.
fn send_to_printer(file: &Path, printer: &str) -> Result<(), Trouble> {
    if paths::dry_run() {
        eprintln!("(dry run) would print {} on {}", file.display(), if printer.is_empty() { "default printer" } else { printer });
        return Ok(());
    }
    let status = if cfg!(target_os = "windows") {
        let f = file.display().to_string().replace('\'', "''");
        let script = if printer.is_empty() {
            format!("Start-Process -FilePath '{f}' -Verb Print")
        } else {
            format!("Start-Process -FilePath '{f}' -Verb PrintTo -ArgumentList '\"{}\"'", printer.replace('\'', "''"))
        };
        paths::quiet(Command::new("powershell").args(["-NoProfile", "-Command", &script])).status()
    } else {
        let mut c = Command::new("lp");
        if !printer.is_empty() {
            c.args(["-d", printer]);
        }
        c.arg(file);
        c.status()
    };
    lp_went(status)
}

/// How a printing command that only hands the document over went.
fn lp_went(status: std::io::Result<std::process::ExitStatus>) -> Result<(), Trouble> {
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(Trouble::before(format!("the printer command stopped with {s}"))),
        Err(e) => Err(Trouble::before(format!("could not reach the printer: {e}"))),
    }
}

/// A file name from a document's name ("INV/2026-27/0001-receipt" has no folders in it).
fn file_name(name: &str) -> String {
    name.replace(['/', '\\', ' ', ':'], "-")
}

/// A PowerShell script's text in single quotes.
fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

/// Runs the picture printing script (Windows) and says how it went.
fn run_powershell(script: &str, name: &str) -> Result<(), Trouble> {
    let file = std::env::temp_dir().join("local-retail-print").join(format!("{}.ps1", file_name(name)));
    std::fs::write(&file, script).map_err(|e| Trouble::before(e.to_string()))?;
    let status = paths::quiet(Command::new("powershell").args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(&file)).status();
    match status {
        Ok(s) => script_went(s.code()),
        Err(e) => Err(Trouble::before(format!("could not reach the printer: {e}"))),
    }
}

/// What the picture printing script's exit code means: 3 is its own word that no page was
/// started, and 1 is PowerShell not running it at all. Anything else may have left something
/// on paper.
fn script_went(code: Option<i32>) -> Result<(), Trouble> {
    match code {
        Some(0) => Ok(()),
        Some(1 | 3) => Err(Trouble::before("the printer said no".into())),
        _ => Err(Trouble::part_way("the printer stopped".into())),
    }
}

/// Prints pictures of the pages through Windows' own printing (PRD §18.2; 2026-11-21): no PDF
/// program is needed, and each page is drawn at its real size (`dpi` the pictures were made
/// at), shrunk only if the paper is smaller.
/// With `own_size` (bills and tags), each page is set to the picture's size, one sticker or
/// one bill, instead of the driver's own paper, and drawn dot for dot.
fn send_pictures_windows(pngs: &[Vec<u8>], printer: &str, dpi: f64, name: &str, own_size: bool) -> Result<(), Trouble> {
    let dir = std::env::temp_dir().join("local-retail-print");
    let mut files = Vec::new();
    for (i, png) in pngs.iter().enumerate() {
        let f = dir.join(format!("{}-{}.png", file_name(name), i + 1));
        std::fs::write(&f, png).map_err(|e| Trouble::before(e.to_string()))?;
        files.push(ps_quote(&f.display().to_string()));
    }
    let script = pictures_script(&files, printer, dpi, name, own_size);
    run_powershell(&script, name)
}

/// The PowerShell that prints the page pictures `files` (already quoted) through Windows'
/// own printing. It ends with 3 when it failed before the first page was started, and with 4
/// after ([`script_went`]).
fn pictures_script(files: &[String], printer: &str, dpi: f64, name: &str, own_size: bool) -> String {
    format!(
        r#"$ErrorActionPreference = 'Stop'
$state = @{{ files = @({files}); i = 0; q = 0; dpi = {dpi}; own = ${own}; started = $false }}
try {{
Add-Type -AssemblyName System.Drawing
$doc = New-Object System.Drawing.Printing.PrintDocument
$name = {printer}
if ($name -ne '') {{ $doc.PrinterSettings.PrinterName = $name }}
if (-not $doc.PrinterSettings.IsValid) {{ exit 3 }}
$doc.DocumentName = {title}
$doc.PrintController = New-Object System.Drawing.Printing.StandardPrintController
$doc.DefaultPageSettings.Margins = New-Object System.Drawing.Printing.Margins(0, 0, 0, 0)
$doc.OriginAtMargins = $false
# Each page the size of its picture (in hundredths of an inch): one sticker, one bill.
$doc.add_QueryPageSettings({{
    param($sender, $e)
    if ($state.own -and $state.q -lt $state.files.Count) {{
        $img = [System.Drawing.Image]::FromFile($state.files[$state.q])
        $w = [int][Math]::Round($img.Width / $state.dpi * 100)
        $h = [int][Math]::Round($img.Height / $state.dpi * 100)
        $img.Dispose()
        $e.PageSettings.PaperSize = New-Object System.Drawing.Printing.PaperSize('Local Retail', $w, $h)
        $e.PageSettings.Landscape = $false
        $e.PageSettings.Margins = New-Object System.Drawing.Printing.Margins(0, 0, 0, 0)
    }}
    $state.q = $state.q + 1
}}.GetNewClosure())
$doc.add_PrintPage({{
    param($sender, $e)
    $state.started = $true
    $img = [System.Drawing.Image]::FromFile($state.files[$state.i])
    $w = $img.Width / $state.dpi * 100
    $h = $img.Height / $state.dpi * 100
    $area = $e.PageSettings.PrintableArea
    $scale = [Math]::Min(1.0, [Math]::Min($area.Width / $w, $area.Height / $h))
    if ($state.own) {{
        # Dot for dot: no smoothing, and drawn from the paper's corner, not the margin's.
        $scale = 1.0
        $e.Graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
        $e.Graphics.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::Half
        $e.Graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::None
        $e.Graphics.TranslateTransform(-$e.PageSettings.HardMarginX, -$e.PageSettings.HardMarginY)
    }}
    $e.Graphics.DrawImage($img, 0, 0, [float]($w * $scale), [float]($h * $scale))
    $img.Dispose()
    $state.i = $state.i + 1
    $e.HasMorePages = $state.i -lt $state.files.Count
}}.GetNewClosure())
$doc.Print()
}} catch {{
    if ($state.started) {{ exit 4 }}
    exit 3
}}
exit 0
"#,
        files = files.join(", "),
        dpi = dpi,
        own = if own_size { "true" } else { "false" },
        printer = ps_quote(printer),
        title = ps_quote(&format!("Local Retail {name}")),
    )
}

/// Sends printer dots (ESC/POS) to a thermal printer as they are (PRD §18.2): on Windows
/// through the printer's queue as RAW data, so its driver does not redraw them; elsewhere with
/// `lp -o raw`. Empty `printer` means the default.
fn send_raw(bytes: &[u8], printer: &str, name: &str) -> Result<(), Trouble> {
    let file = std::env::temp_dir().join("local-retail-print").join(format!("{}.bin", file_name(name)));
    let _ = std::fs::create_dir_all(file.parent().unwrap_or(Path::new(".")));
    // The file is what `lp` sends; on Windows it is only a copy to look into.
    let saved = std::fs::write(&file, bytes).map_err(|e| e.to_string());
    if paths::dry_run() {
        saved.map_err(Trouble::before)?;
        eprintln!("(dry run) would send {} bytes of printer dots to {}", bytes.len(), if printer.is_empty() { "default printer" } else { printer });
        return Ok(());
    }
    #[cfg(windows)]
    return crate::winprint::send_raw(bytes, printer);
    #[cfg(not(windows))]
    {
        saved.map_err(Trouble::before)?;
        let mut c = Command::new("lp");
        if !printer.is_empty() {
            c.args(["-d", printer]);
        }
        lp_went(c.args(["-o", "raw"]).arg(&file).status())
    }
}

/// How bills go to the bill printer (Settings → Printers): as pages through its driver, or as
/// printer dots (ESC/POS) straight to it.
pub fn thermal_as_dots(ctx: &Shared) -> bool {
    ctx.store.borrow().setting("printer.thermal_mode").ok().flatten().as_deref() == Some("escpos")
}

/// How price tags go to the sticker printer (Settings → Printers): as pages through its driver
/// (`None`), or as TSPL label printer commands straight to it, as the shop's old program sent
/// them, stepping from sticker to sticker or lined up on every one, as dark as chosen.
pub fn tags_as_tspl(ctx: &Shared) -> Option<(Feed, Heat)> {
    let store = ctx.store.borrow();
    let is = |key: &str, value: &str| store.setting(key).ok().flatten().as_deref() == Some(value);
    let feed = if is("printer.tags_gaps", "1") { Feed::Gaps { learn: false } } else { Feed::Steps };
    is("printer.tags_mode", "tspl").then(|| (feed, DARKNESS[tags_darkness(&store)].1))
}

/// The choices of Darkness in Settings → Printers, in order: as saved, and what each sends.
pub const DARKNESS: [(&str, Heat); 3] = [("normal", Heat::NORMAL), ("dark", Heat::DARK), ("darkest", Heat::DARKEST)];

/// Which of [`DARKNESS`] tags print with. Dark when never chosen: the tags the printer made at
/// the old program's darkness came out faint (the user, 2026-12-25).
pub fn tags_darkness(store: &Store) -> usize {
    let chosen = store.setting("printer.tags_darkness").ok().flatten();
    DARKNESS.iter().position(|(name, _)| chosen.as_deref() == Some(*name)).unwrap_or(1)
}

/// A document for the printing thread, with its own copy of what it shows.
pub enum Doc {
    InvoiceA4(InvoiceData),
    Receipt(InvoiceData),
    Slip(SlipData),
    Tags(retail_docs::TagSheet),
    Note(retail_docs::NoteData),
}

impl Doc {
    fn as_doc(&self) -> retail_docs::PrintDoc<'_> {
        match self {
            Doc::InvoiceA4(d) => retail_docs::PrintDoc::InvoiceA4(d),
            Doc::Receipt(d) => retail_docs::PrintDoc::Receipt(d),
            Doc::Slip(d) => retail_docs::PrintDoc::Slip(d),
            Doc::Tags(d) => retail_docs::PrintDoc::Tags(d),
            Doc::Note(d) => retail_docs::PrintDoc::Note(d),
        }
    }

    /// What it is, for the record of print times.
    fn kind(&self) -> &'static str {
        match self {
            Doc::InvoiceA4(_) => "A4 bill",
            Doc::Receipt(_) => "receipt",
            Doc::Slip(_) => "stitching slip",
            Doc::Tags(_) => "tags",
            Doc::Note(_) => "note",
        }
    }
}

/// A document and where it goes: the printer (empty: the system's default), the name of its
/// files, the bill printer's roll width and whether it takes printer dots, and how tags go as
/// TSPL (`None`: through the driver).
pub struct Job {
    pub doc: Doc,
    pub printer: String,
    pub name: String,
    pub thermal: Option<(String, bool)>,
    pub tspl: Option<(Feed, Heat)>,
}

/// Why a document did not print, and whether some of it may be on paper: only what was never
/// started may be sent again another way.
#[derive(Debug)]
pub struct Trouble {
    pub why: String,
    pub started: bool,
}

impl Trouble {
    pub fn before(why: String) -> Trouble {
        Trouble { why, started: false }
    }

    pub fn part_way(why: String) -> Trouble {
        Trouble { why, started: true }
    }
}

/// A document that did not print: its PDF (empty when none could be made), and why.
pub struct Unsent {
    pub file: PathBuf,
    pub trouble: Trouble,
}

impl Unsent {
    /// Why, for a message that says what did not print.
    pub fn why(&self) -> String {
        if self.trouble.started { format!("{}, and part of it may be on the paper", self.trouble.why) } else { self.trouble.why.clone() }
    }
}

/// How printing went: the document's PDF, or why not.
pub type Sent = Result<PathBuf, Unsent>;

type Work = Box<dyn FnOnce() + Send>;
static QUEUE: OnceLock<std::sync::mpsc::Sender<Work>> = OnceLock::new();
static PRINTING: AtomicUsize = AtomicUsize::new(0);

/// Prints `job` on the printing thread, one document after another in the order asked, then
/// runs `done` on the window's thread with how it went. Printing can take seconds on Windows
/// (PowerShell starts for pictures, the printer is reached), and the window froze while it
/// waited; since 2026-11-28 the window goes on working. In dry runs (the self-test, snapshots) it happens
/// here and now, so their checks see the result straight away.
pub fn print_later(ctx: &Shared, job: Job, done: impl FnOnce(&Shared, Sent) + Send + 'static) {
    if paths::dry_run() {
        let sent = send_job(&job);
        return done(ctx, sent);
    }
    let queue = QUEUE.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<Work>();
        std::thread::spawn(move || {
            for work in rx {
                work();
            }
        });
        tx
    });
    PRINTING.fetch_add(1, Ordering::SeqCst);
    let work: Work = Box::new(move || {
        // A fault while drawing or sending one document does not stop the ones after it.
        let sent = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| send_job(&job))).unwrap_or_else(|_| Err(Unsent { file: PathBuf::new(), trouble: Trouble::part_way("the printing stopped unexpectedly".into()) }));
        PRINTING.fetch_sub(1, Ordering::SeqCst);
        crate::ctx::later(move |c| done(c, sent));
    });
    if let Err(std::sync::mpsc::SendError(work)) = queue.send(work) {
        work();
    }
}

/// Waits up to `limit` for documents still printing, as the app closes, so a bill printed
/// just before is not cut off.
pub fn finish(limit: Duration) {
    let started = Instant::now();
    while PRINTING.load(Ordering::SeqCst) > 0 && started.elapsed() < limit {
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Lays a document out once and sends it to its printer the best way the system and printer
/// allow: printer dots for a bill printer set to them, TSPL for tags when asked; on Windows,
/// pictures of the pages through Windows' own printing, then the PDF program, but only when
/// nothing of the pictures was started, so nothing prints twice; elsewhere the PDF. The paper
/// comes first: the PDF kept in the print folder (opened to print by hand if nothing worked)
/// is made after sending, unless it is what is sent. The renderer is free again for the window
/// as soon as the document is laid out. Says how it went, or why not.
fn send_job(job: &Job) -> Sent {
    enum Out {
        Raw(Vec<u8>, &'static str),
        Pictures(Vec<Vec<u8>>, f64, bool),
        Pdf,
    }
    let doc = job.doc.as_doc();
    let (printer, name) = (job.printer.as_str(), job.name.as_str());
    let began = Instant::now();
    let nothing_made = |e: String| Unsent { file: PathBuf::new(), trouble: Trouble::before(e) };
    let laid = renderer().lock().unwrap_or_else(|p| p.into_inner()).prepare(doc).map_err(|e| nothing_made(e.to_string()))?;
    let file = temp_pdf(name);
    let save_pdf = || -> Result<usize, String> {
        let pdf = laid.pdf().map_err(|e| e.to_string())?;
        std::fs::write(&file, &pdf).map_err(|e| format!("could not save it: {e}"))?;
        Ok(pdf.len())
    };
    let raw = match (&job.thermal, job.tspl) {
        // Printer dots for a thermal printer set to them (72 mm line, 48 on 58 mm paper).
        (Some((width, true)), _) => Some((laid.escpos(if width == "58" { 48.0 } else { 72.0 }), "printer dots")),
        // Tags as label printer commands (TSPL), as the old program sent them.
        (_, Some((feed, heat))) => laid.tspl(feed, heat).map(|bytes| (bytes, "label commands")),
        _ => None,
    };
    let out = if let Some((bytes, how)) = raw {
        Out::Raw(bytes, how)
    } else if cfg!(target_os = "windows") && !paths::dry_run() {
        // Bills and tags at the printers' own 203 dpi, pure black and white, each page the
        // size of its picture (one sticker, one bill), so the driver neither scales, blurs,
        // nor feeds its own page of empty stickers (2026-11-24); other pages at 300 dpi on
        // the paper the printer has.
        let small = job.thermal.is_some() || matches!(doc, retail_docs::PrintDoc::Tags(_));
        let dpi = if small { 203.2 } else { 300.0 };
        if small { laid.pngs_mono(dpi) } else { laid.pngs(dpi) }.map_or(Out::Pdf, |pages| Out::Pictures(pages, dpi, small))
    } else {
        Out::Pdf
    };
    // The PDF itself is what goes: made first, and its size is the job's.
    let pdf_first = if matches!(out, Out::Pdf) { Some(save_pdf().map_err(nothing_made)?) } else { None };
    let (layout, sending) = (began.elapsed(), Instant::now());
    let (sent, how, bytes, pdf_made) = match out {
        Out::Raw(bytes, how) => (send_raw(&bytes, printer, name), how, bytes.len(), false),
        Out::Pdf => (send_to_printer(&file, printer), "PDF", pdf_first.unwrap_or(0), true),
        Out::Pictures(pages, dpi, small) => {
            let size = pages.iter().map(Vec::len).sum();
            match send_pictures_windows(&pages, printer, dpi, name, small) {
                Err(t) if !t.started => match save_pdf() {
                    Ok(size) => (send_to_printer(&file, printer), "PDF after pictures", size, true),
                    Err(_) => (Err(t), "pictures", size, false),
                },
                sent => (sent, "pictures", size, false),
            }
        }
    };
    if sent.is_ok() {
        crate::timing::printed(&crate::timing::Print { kind: job.doc.kind(), how, layout, sending: sending.elapsed(), pages: laid.pages(), bytes });
    }
    // A print that is out stays a print when its copy cannot be kept; an old copy under the
    // same name is not left to be taken for it.
    if !pdf_made && save_pdf().is_err() {
        let _ = std::fs::remove_file(&file);
    }
    match sent {
        Ok(()) => Ok(file),
        Err(trouble) => Err(Unsent { file, trouble }),
    }
}

/// Saves the document and sends it to the printer set for `printer_key`, or opens its PDF to
/// print by hand when printing does not start. False only when there was nothing to print.
fn deliver(ctx: &Shared, doc: Result<Doc, String>, name: &str, printer_key: &str, what: &str) -> bool {
    let doc = match doc {
        Ok(d) => d,
        Err(e) => {
            ctx.toast(format!("Could not prepare the {what}: {e}"), "danger");
            return false;
        }
    };
    let printer = ctx.store.borrow().setting(printer_key).ok().flatten().unwrap_or_default();
    let thermal = if printer_key == "printer.thermal" {
        let width = ctx.store.borrow().setting("printer.thermal_width").ok().flatten().unwrap_or_else(|| "80".into());
        Some((width, thermal_as_dots(ctx)))
    } else {
        None
    };
    let tspl = if printer_key == "printer.tags" { tags_as_tspl(ctx) } else { None };
    let what = what.to_string();
    ctx.toast(format!("Printing the {what}…"), "info");
    let job = Job { doc, printer: printer.clone(), name: name.to_string(), thermal, tspl };
    print_later(ctx, job, move |c, sent| match sent {
        Ok(_) => c.toast(format!("Sent the {what} to {}", if printer.is_empty() { "the default printer" } else { printer.as_str() }), "success"),
        Err(u) if u.trouble.started => c.toast(format!("The {what} may not have printed fully ({}). Look at the paper before printing it again.", u.trouble.why), "danger"),
        Err(u) if u.file.as_os_str().is_empty() => c.toast(format!("Could not prepare the {what}: {}", u.trouble.why), "danger"),
        Err(u) if !u.file.is_file() => c.toast(format!("Printing did not start ({}).", u.trouble.why), "danger"),
        Err(u) => {
            let _ = paths::open_external(&u.file.display().to_string());
            c.toast(format!("Printing did not start ({}). The {what} is open so you can print it from there.", u.trouble.why), "danger");
        }
    });
    true
}

pub fn print_invoice(ctx: &Shared, invoice_id: i64, kind: &str) {
    let width = ctx.store.borrow().setting("printer.thermal_width").ok().flatten().unwrap_or_else(|| "80".into());
    let data = invoice_data(&ctx.store.borrow(), invoice_id, &width, false);
    let number = ctx.store.borrow().invoice(invoice_id).map(|i| i.number).unwrap_or_default();
    if kind == "a4" {
        deliver(ctx, data.map(Doc::InvoiceA4), &format!("{number}-a4"), "printer.a4", "bill");
    } else {
        deliver(ctx, data.map(Doc::Receipt), &format!("{number}-receipt"), "printer.thermal", "receipt");
    }
}

/// Saves an A4 PDF in Documents/Local Retail Bills and shows it, ready to attach to
/// WhatsApp Web or email (the user always starts the sharing; PRD §18.3).
pub fn save_invoice_pdf(ctx: &Shared, invoice_id: i64) {
    let data = invoice_data(&ctx.store.borrow(), invoice_id, "80", true);
    let pdf = data.and_then(|d| renderer().lock().map_err(|_| "renderer busy".to_string())?.invoice_a4(&d).map_err(|e| e.to_string()));
    match pdf {
        Ok(bytes) => {
            let number = ctx.store.borrow().invoice(invoice_id).map(|i| i.number).unwrap_or_default();
            let dir = paths::bills_dir();
            let _ = std::fs::create_dir_all(&dir);
            let file = dir.join(format!("{}.pdf", number.replace('/', "-")));
            match std::fs::write(&file, bytes) {
                Ok(()) => {
                    let _ = paths::open_external(&file.display().to_string());
                    ctx.toast(format!("Saved {}. Attach it in WhatsApp or email.", file.display()), "success");
                }
                Err(e) => ctx.toast(format!("Could not save the PDF: {e}"), "danger"),
            }
        }
        Err(e) => ctx.toast(format!("Could not prepare the PDF: {e}"), "danger"),
    }
}

pub fn print_slip(ctx: &Shared, order_id: i64) {
    let data = slip_data(ctx, order_id);
    let number = ctx.store.borrow().tailoring_order(order_id).map(|o| o.summary.number).unwrap_or_default();
    deliver(ctx, data.map(Doc::Slip), &format!("{number}-slip"), "printer.thermal", "stitching slip");
}

/// A sample receipt for the printer setup test page (PRD §18.2); `done` hears how it went.
pub fn test_page(ctx: &Shared, printer: &str, width: &str, dots: bool, done: impl FnOnce(&Shared, Result<(), String>) + Send + 'static) {
    let c = match ctx.store.borrow().company() {
        Ok(c) => c,
        Err(e) => return done(ctx, Err(e.to_string())),
    };
    // A ₹1 QR on the counter's UPI ID, to check a phone can scan it from this paper.
    let upi = ctx.store.borrow().default_upi_id().ok().flatten().and_then(|u| ctx.store.borrow().upi_test_request(u.id).ok()).and_then(|r| retail_docs::UpiQr::new(&r, false).ok());
    let d = InvoiceData {
        shop_name: c.name,
        title: "Printer test".into(),
        number: "TEST".into(),
        date: display_date(retail_store::clock::today()),
        customer_name: "Walk-in customer".into(),
        lines: vec![InvoiceLine { no: "1".into(), description: "Test item – check the full width prints".into(), qty: "1".into(), price: "₹100.00".into(), amount: "₹100.00".into(), ..Default::default() }],
        total: "₹100.00".into(),
        footer: format!(
            "Paper width {width} mm. If the text is cut off, choose the other width.{}",
            if upi.is_some() { " Scan the UPI QR with a phone: it should show the shop's name and ₹1.00. Do not pay." } else { "" }
        ),
        width: width.into(),
        upi,
        ..Default::default()
    };
    let job = Job { doc: Doc::Receipt(d), printer: printer.to_string(), name: "printer-test".into(), thermal: Some((width.to_string(), dots)), tspl: None };
    print_later(ctx, job, move |c, sent| done(c, sent.map(|_| ()).map_err(|u| u.why())));
}

/// One item's price tag, before its code is drawn.
pub fn item_tag(v: &retail_store::catalog::VariantInfo, shop: &str) -> retail_docs::Tag {
    let mut detail = Vec::new();
    if !v.size.is_empty() {
        detail.push(v.size.clone());
    }
    if !v.color.is_empty() {
        detail.push(v.color.clone());
    }
    // The brand has its own line on the tag, so a name made from it ("Jockey Vest 8820")
    // drops it there ("Vest 8820").
    let name = match v.product_name.get(..v.brand.len()) {
        Some(start) if !v.brand.is_empty() && start.eq_ignore_ascii_case(&v.brand) && v.product_name[v.brand.len()..].starts_with(' ') => v.product_name[v.brand.len()..].trim().to_string(),
        _ => v.product_name.clone(),
    };
    retail_docs::Tag {
        shop_name: shop.to_string(),
        brand: v.brand.clone(),
        name,
        detail: detail.join(" · "),
        price: crate::fmt::money_short(v.price).to_string(),
        mrp: if v.mrp.is_zero() || v.mrp == v.price { String::new() } else { format!("MRP {}", crate::fmt::money_short(v.mrp)) },
        code: v.barcode.clone(),
        ..Default::default()
    }
}

/// Prints price tags for one item, as many as are in stock (at least one), in the shop's tag
/// design (PRD §7.3): a QR code unless the owner chose a barcode.
pub fn print_tags(ctx: &Shared, variant_id: i64) {
    crate::tags::print_variant(ctx, variant_id);
}

/// Sends a sheet of tags to the price tag printer. True when the tags went to the printer, or
/// were opened to print by hand because printing did not start.
pub fn print_tag_sheet(ctx: &Shared, sheet: &retail_docs::TagSheet, name: &str, what: &str) -> bool {
    deliver(ctx, Ok(Doc::Tags(sheet.clone())), name, "printer.tags", what)
}

/// Figures for the annual business summary: the financial year so far (PRD §19.2).
pub fn annual_summary_data(ctx: &Shared) -> AnnualSummary {
    let store = ctx.store.borrow();
    let t = retail_store::clock::today();
    let start_month = store.company().map(|c| c.fy_start_month).unwrap_or(4);
    let (fy, from) = retail_domain::numbering::financial_year(t, time::Month::try_from(start_month).unwrap_or(time::Month::April));
    annual_summary_for(&store, &fy, from, t)
}

/// The annual business summary for the financial year `fy` from `from` to `t`: the year so
/// far, or a whole past year for the year-end pack. Stock and the balance sheet are at the
/// end of `t`.
pub fn annual_summary_for(store: &retail_store::Store, fy: &str, from: time::Date, t: time::Date) -> AnnualSummary {
    use retail_docs::{SummaryRow, SummarySection};
    use retail_domain::Qty;
    let company = store.company().ok();
    let row = |label: &str, value: Paise| SummaryRow { label: label.into(), value: value.format_inr(), strong: false };
    let total = |label: &str, value: Paise| SummaryRow { label: label.into(), value: value.format_inr(), strong: true };
    let mut sections = Vec::new();

    let days = store.sales_by_day(from, t).unwrap_or_default();
    let bills: i64 = days.iter().map(|d| d.bills).sum();
    let disc = store.discount_totals(from, t).unwrap_or_default();
    // The listed price and discount are as billed; what came back on returns and exchanges
    // is then taken off, so the totals below count an exchanged item once (the user,
    // 2026-11-27).
    let back = store.returns_between(Some(from), Some(t)).unwrap_or_default();
    let mut rows = vec![row("At listed price, as billed", disc.gross), row("Discount given", disc.discount)];
    if back.0 > 0 {
        rows.push(row("Came back on returns and exchanges", Paise(-back.0)));
    }
    rows.push(row("Sales before GST, after returns", days.iter().map(|d| d.taxable).sum()));
    rows.push(row("GST on these sales", days.iter().map(|d| d.tax).sum()));
    rows.push(total("Sales with GST, after returns", days.iter().map(|d| d.total).sum()));
    sections.push(SummarySection { title: "Sales".into(), note: format!("{} bills; cancelled bills and bills returned in full left out", bills), rows });

    let gst = store.gst_summary(from, t).unwrap_or_default();
    let output: Paise = gst.iter().map(|r| r.cgst + r.sgst + r.igst).sum();
    let (_, input) = store.purchase_gst(from, t).unwrap_or_default();
    sections.push(SummarySection {
        title: "GST".into(),
        note: "After credit notes and debit notes. Your accountant files the returns.".into(),
        rows: vec![row("Collected on sales, less customer returns", output), row("Paid on vendor bills (input credit)", input), total("Roughly to pay before adjustments", (output - input).max(Paise::ZERO))],
    });

    let pl = store.profit_and_loss(from, t).unwrap_or_default();
    let mut rows: Vec<SummaryRow> = pl.income.iter().map(|l| row(&l.name, l.amount)).collect();
    rows.push(total("Total income", pl.total_income));
    rows.extend(pl.expenses.iter().map(|l| row(&l.name, l.amount)));
    rows.push(total("Total expenses", pl.total_expenses));
    rows.push(total(if pl.profit.0 < 0 { "Net loss" } else { "Net profit" }, pl.profit));
    let profit_section = SummarySection { title: "Profit and loss".into(), note: "Amounts before GST".into(), rows };

    // Stock at the end of the last day, rebuilt from the stock movements (PRD §19.2).
    let stock = store.stock_valuation(t).unwrap_or_default();
    let pieces: Qty = stock.rows.iter().map(|r| r.qty).sum();
    sections.push(SummarySection {
        title: "Stock".into(),
        note: format!("{} items, {} pieces or metres on hand at the end of {}", stock.products(), pieces, display_date(t)),
        rows: vec![total("Stock value at cost", stock.total)],
    });
    // Left column: sales, GST, stock. Right column: profit and loss, balance sheet.
    sections.push(profit_section);

    let bs = store.balance_sheet(t).unwrap_or_default();
    let mut rows: Vec<SummaryRow> = bs.assets.iter().map(|l| row(&l.name, l.amount)).collect();
    rows.push(total("Total the shop owns", bs.total_assets));
    rows.extend(bs.liabilities.iter().map(|l| row(&l.name, l.amount)));
    rows.push(total("Total the shop owes", bs.total_liabilities));
    rows.extend(bs.equity.iter().map(|l| row(&l.name, l.amount)));
    if !bs.profit_to_date.is_zero() {
        rows.push(row("Profit to date (not yet closed)", bs.profit_to_date));
    }
    rows.push(total("Owner's share", bs.total_equity));
    sections.push(SummarySection { title: "Balance sheet".into(), note: format!("As of {}", display_date(t)), rows });

    let balanced = store.books_balance().unwrap_or(false);
    // Today the stock table must also equal the books; on a past day the valuation does.
    let stock_ok = stock.matches_books() && (t != retail_store::clock::today() || store.stock_reconciles().map(|(s, inv)| s == inv).unwrap_or(false));
    let check = match (balanced && bs.balances(), stock_ok) {
        (true, true) => "All entries balance, both sides of the balance sheet match, and stock value matches the accounts.".to_string(),
        _ => "Warning: the books do not balance or stock does not match the accounts. Do not file from this summary; contact support.".to_string(),
    };
    AnnualSummary {
        shop_name: company.as_ref().map(|c| c.name.clone()).unwrap_or_default(),
        shop_gstin: company.as_ref().map(|c| c.gstin.clone()).unwrap_or_default(),
        title: format!("Business summary {fy}"),
        period: format!("{} to {}", display_date(from), display_date(t)),
        generated: format!("Made by Local Retail on {} at {}", display_date(retail_store::clock::today()), retail_store::clock::now_string().get(11..16).unwrap_or("")),
        check,
        right: sections.split_off(3),
        left: sections,
    }
}

/// Saves the annual business summary as an A4 PDF and opens it.
pub fn save_annual_summary(ctx: &Shared, data: &AnnualSummary) {
    let pdf = renderer().lock().map_err(|_| "renderer busy".to_string()).and_then(|r| r.annual_summary(data).map_err(|e| e.to_string()));
    match pdf {
        Ok(bytes) => {
            let dir = paths::reports_dir();
            let _ = std::fs::create_dir_all(&dir);
            let file = dir.join(format!("{}.pdf", data.title.to_lowercase().replace(' ', "-")));
            match std::fs::write(&file, bytes) {
                Ok(()) => {
                    let _ = paths::open_external(&file.display().to_string());
                    ctx.toast(format!("Saved {}. Print it or send it to your accountant.", file.display()), "success");
                }
                Err(e) => ctx.toast(format!("Could not save the PDF: {e}"), "danger"),
            }
        }
        Err(e) => ctx.toast(format!("Could not prepare the PDF: {e}"), "danger"),
    }
}

/// Saves a report as an A4 PDF in Local Retail Reports and opens it to print or send.
pub fn save_report_pdf(ctx: &Shared, doc: &retail_docs::ReportDoc, file_name: &str) {
    let pdf = renderer().lock().map_err(|_| "renderer busy".to_string()).and_then(|r| r.report(doc).map_err(|e| e.to_string()));
    match pdf {
        Ok(bytes) => {
            let dir = paths::reports_dir();
            let _ = std::fs::create_dir_all(&dir);
            let file = dir.join(file_name);
            match std::fs::write(&file, bytes) {
                Ok(()) => {
                    let _ = paths::open_external(&file.display().to_string());
                    ctx.toast(format!("Saved {}. Print it or send it to your accountant.", file.display()), "success");
                }
                Err(e) => ctx.toast(format!("Could not save the PDF: {e}"), "danger"),
            }
        }
        Err(e) => ctx.toast(format!("Could not prepare the PDF: {e}"), "danger"),
    }
}

/// Saves a customer's or vendor's statement as an A4 PDF and opens it.
pub fn save_statement(ctx: &Shared, data: &retail_docs::StatementData) {
    let pdf = renderer().lock().map_err(|_| "renderer busy".to_string()).and_then(|r| r.statement(data).map_err(|e| e.to_string()));
    match pdf {
        Ok(bytes) => {
            let dir = paths::reports_dir();
            let _ = std::fs::create_dir_all(&dir);
            let slug: String = data.party_name.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
            let file = dir.join(format!("statement-{}-{}.pdf", slug.trim_matches('-'), retail_store::clock::fmt_date(retail_store::clock::today())));
            match std::fs::write(&file, bytes) {
                Ok(()) => {
                    let _ = paths::open_external(&file.display().to_string());
                    ctx.toast(format!("Saved {}. Print it or send it.", file.display()), "success");
                }
                Err(e) => ctx.toast(format!("Could not save the PDF: {e}"), "danger"),
            }
        }
        Err(e) => ctx.toast(format!("Could not prepare the PDF: {e}"), "danger"),
    }
}

#[cfg(all(test, unix))]
mod command_tests {
    use std::process::Command;
    use std::time::{Duration, Instant};

    /// Asking the system is given a time limit: a program that does not finish is stopped,
    /// so a stuck printing service never keeps a look for printers going (2026-11-28).
    #[test]
    fn a_program_that_does_not_finish_in_time_is_stopped() {
        let started = Instant::now();
        assert_eq!(super::output_within(Command::new("sleep").arg("5"), Duration::from_millis(300)), None);
        assert!(started.elapsed() < Duration::from_secs(3), "stopped, not waited for ({:?})", started.elapsed());
        assert_eq!(super::output_within(Command::new("echo").arg("POS-80"), Duration::from_secs(5)).as_deref(), Some(&b"POS-80\n"[..]));
        assert_eq!(super::output_within(&mut Command::new("no-such-program-here"), Duration::from_secs(1)), None);
    }
}

#[cfg(test)]
mod picture_tests {
    /// The Windows printing script: every brace closed, the page set to the picture's size for
    /// bills and tags, and drawn without smoothing; A4 left on the printer's paper.
    #[test]
    fn the_windows_printing_script_sets_the_page_to_the_picture() {
        let files = vec![super::ps_quote("C:\\Temp\\tags-1.png")];
        let tags = super::pictures_script(&files, "Bar Code Printer T-9650 Plus", 203.2, "tags", true);
        let a4 = super::pictures_script(&files, "", 300.0, "INV-a4", false);
        for script in [&tags, &a4] {
            let (open, close) = (script.matches('{').count(), script.matches('}').count());
            assert_eq!(open, close, "{script}");
            assert!(script.contains("$doc.Print()"));
        }
        assert!(tags.contains("own = $true") && tags.contains("PaperSize('Local Retail', $w, $h)") && tags.contains("NearestNeighbor") && tags.contains("dpi = 203.2"));
        assert!(a4.contains("own = $false"));
        // It knows whether a page was started before it failed, and says which.
        assert!(tags.find("$state.started = $true") > tags.find("add_PrintPage") && tags.contains("if ($state.started) { exit 4 }"));
        assert!(tags.contains("'Bar Code Printer T-9650 Plus'"));
    }

    /// The PDF program is only tried when no page was started, so nothing prints twice; an
    /// ending nobody expected counts as started.
    #[test]
    fn only_a_print_never_started_is_sent_another_way() {
        assert!(super::script_went(Some(0)).is_ok());
        for (code, started) in [(Some(3), false), (Some(1), false), (Some(4), true), (Some(-1073741510), true), (None, true)] {
            assert_eq!(super::script_went(code).unwrap_err().started, started, "{code:?}");
        }
    }

    /// What is drawn at the start so the first print is quick can be laid out.
    #[test]
    fn the_first_drawings_lay_out() {
        let r = super::renderer().lock().unwrap();
        for (doc, pages) in super::first_docs().iter().zip([1, 2]) {
            assert_eq!(r.prepare(doc.as_doc()).unwrap().pages(), pages, "{}", doc.kind());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use retail_domain::Qty;
    use retail_store::catalog::{ProductInput, ProductKind, VariantInput};
    use retail_store::details::Detail;
    use retail_store::returns::{Destination, ReturnRequest, Settlement};
    use retail_store::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, new_client_key};
    use retail_store::setup::CompanySetup;

    fn rs(r: i64) -> Paise {
        Paise::from_rupees(r)
    }

    fn checkout(cash: Paise, upi_waiting: Paise) -> Checkout {
        let payments = if cash.0 > 0 { vec![(PaymentMode::Cash, cash)] } else { vec![] };
        Checkout { payments, client_key: new_client_key(), stock_override: None, tailoring_order_id: None, advance_applied: Paise::ZERO, upi_id: None, upi_waiting }
    }

    /// The box on a bill's copy, its lines and what is left adding up to the total.
    fn printed(s: &Store, id: i64) -> (Vec<String>, String) {
        let d = invoice_data(s, id, "80", false).unwrap();
        assert!(d.payments.is_empty(), "the box says how it was paid: {:?}", d.payments);
        let m = d.money.expect("a money box");
        let read = |x: &str| if x.is_empty() { Paise::ZERO } else { Paise::parse(x).unwrap() };
        assert_eq!(m.paid.iter().map(|p| read(&p.amount)).sum::<Paise>() + read(&m.left), read(&m.total), "{:?}", m.paid);
        (m.paid.iter().map(|p| format!("{} {}", p.label, p.amount)).collect(), m.left)
    }

    /// Whatever happens to a bill not paid at once, its box adds up: edited, collected on,
    /// paid on the account, goods returned, or part of it waiting for UPI.
    #[test]
    fn the_box_on_a_part_paid_bill_adds_up() {
        let mut s = Store::open_in_memory().unwrap();
        let setup = CompanySetup { name: "Demo Silks".into(), gst_registered: true, gstin: "29AAAAA0000A1ZY".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() };
        let owner = s.create_company(&setup).unwrap();
        let bank = s.add_bank_account(&owner, &retail_store::bank::BankAccountInput { name: "SBI current account".into(), ..Default::default() }).unwrap();
        s.add_upi_id(&owner, &retail_store::bank::UpiIdInput { upi_id: "demo@sbi".into(), payee_name: "Demo Silks".into(), bank_account_id: bank, business: true, direct: true, merchant_code: String::new(), cashier_allowed: true }).unwrap();
        for (kind, value) in [(Detail::Item, "Shirt"), (Detail::Size, "M")] {
            if s.listed_value(kind.clone(), value).unwrap().is_none() {
                s.add_detail_value(&owner, kind, value).unwrap();
            }
        }
        let pid = s
            .create_product(&owner, &ProductInput { item: "Shirt".into(), kind: ProductKind::Garment, hsn: "620520".into(), unit: "PCS".into(), variants: vec![VariantInput { size: "M".into(), price: rs(1_000), mrp: rs(1_000), ..Default::default() }], ..Default::default() })
            .unwrap();
        let v = s.product_variants(pid).unwrap().remove(0);
        s.post_opening_stock(&owner, v.variant_id, Qty::units(20), rs(600)).unwrap();
        let cart = |bill_discount: i64| Cart {
            lines: vec![CartLine { variant_id: Some(v.variant_id), description: v.display_name(), hsn: v.hsn.clone(), is_service: false, unit_price: v.price.0, qty: Qty::units(2).0, discount: CartDiscount::None, rate_override_bps: None }],
            customer: Some(CartCustomer { name: "Asha Rao".into(), phone: "9845077665".into(), ..Default::default() }),
            bill_discount,
            discount_reason: "Regular customer".into(),
            ..Default::default()
        };

        let sale = s.finalize_sale(&owner, &cart(0), &checkout(rs(500), Paise::ZERO)).unwrap();
        assert_eq!(printed(&s, sale.invoice_id), (vec!["Paid ₹500".into()], "₹1,500".into()));
        let id = s.edit_bill(&owner, sale.invoice_id, &cart(10_000), &checkout(rs(200), Paise::ZERO), "").unwrap().sale.invoice_id;
        assert_eq!(printed(&s, id), (vec!["Paid ₹500".into(), "Paid ₹200".into()], "₹1,200".into()));
        s.receive_bill_due(&owner, id, PaymentMode::Card, rs(100), None).unwrap();
        let cid = s.customer_by_phone("9845077665").unwrap().unwrap().id;
        s.receive_due(&owner, cid, PaymentMode::Cash, rs(50), "").unwrap();
        let line = s.return_info(id).unwrap().lines[0].line_id;
        let back = ReturnRequest {
            invoice_id: id, lines: vec![(line, Qty::ONE)], reason: "Size does not fit".into(), destination: Destination::Available, settlement: Settlement::ReduceDues,
            client_key: new_client_key(), late_override: None, condition: String::new(), responsibility: String::new(), claim: String::new(),
        };
        s.post_return(&owner, &back).unwrap();
        let (rows, left) = printed(&s, id);
        assert_eq!((rows, left), (vec!["Paid ₹500".into(), "Paid ₹200".into(), "Paid later ₹100".into(), "Paid on account ₹50".into(), "Goods returned ₹950".into()], "₹100".into()));
        s.receive_bill_due(&owner, id, PaymentMode::Cash, rs(100), None).unwrap();
        assert_eq!(printed(&s, id).1, "");

        // UPI still waited for is never shown as paid.
        let qr = s.finalize_sale(&owner, &cart(0), &checkout(rs(400), rs(600))).unwrap();
        assert_eq!(printed(&s, qr.invoice_id), (vec!["Paid ₹400".into(), "To pay now by UPI ₹600".into()], "₹1,000".into()));
        s.receive_bill_due(&owner, qr.invoice_id, PaymentMode::Cash, rs(1_000), None).unwrap();
        assert_eq!(printed(&s, qr.invoice_id).1, "₹600", "not paid in full while UPI is waited for");

        // Never paid and all of it brought back: nothing is left, but it was not paid in full.
        let gone = s.finalize_sale(&owner, &cart(0), &checkout(Paise::ZERO, Paise::ZERO)).unwrap();
        let line = s.return_info(gone.invoice_id).unwrap().lines[0].line_id;
        s.post_return(&owner, &ReturnRequest { invoice_id: gone.invoice_id, lines: vec![(line, Qty::units(2))], settlement: Settlement::Refund(PaymentMode::Cash), client_key: new_client_key(), ..back }).unwrap();
        assert_eq!(printed(&s, gone.invoice_id), (vec!["Goods returned ₹2,000".into()], "".into()));
        assert_eq!(invoice_data(&s, gone.invoice_id, "80", false).unwrap().money.unwrap().settled, "NOTHING LEFT");
        assert_eq!(invoice_data(&s, qr.invoice_id, "80", false).unwrap().money.unwrap().settled, "PAID IN FULL");

        // Paid at once: as it always printed.
        let once = s.finalize_sale(&owner, &cart(0), &checkout(rs(2_000), Paise::ZERO)).unwrap();
        let d = invoice_data(&s, once.invoice_id, "80", false).unwrap();
        assert!(d.money.is_none() && d.payments == ["Paid by Cash ₹2,000.00"], "{:?}", d.payments);
        assert!(s.books_balance().unwrap());
    }
}
