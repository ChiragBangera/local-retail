//! Bills list, customers and dues, vendors and tailors.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use retail_domain::Paise;
use retail_domain::accounting::PaymentMode;
use retail_store::change_customer::Doc;
use retail_store::clock::today;
use retail_store::StoreError;
use retail_store::parties::CustomerInput;
use slint::ComponentHandle;

use crate::{ListRow, People, Shared, fmt};

fn row(id: i64, title: String, sub: String, a: String, b: String, c: String, tag: &str, kind: &str) -> ListRow {
    ListRow { id: id as i32, title: title.into(), sub: sub.into(), a: a.into(), b: b.into(), c: c.into(), tag: tag.into(), kind: kind.into(), bar: 0.0, ..Default::default() }
}

/// What a bill's status says on Bills and a customer's page: cancelled, returned (all of
/// it: no longer a sale), part returned, or the new bill of an exchange.
pub(crate) fn bill_tag(b: &retail_store::sales::InvoiceSummary) -> &'static str {
    match (b.status == "cancelled", b.returned_in_full, b.returned, b.exchange) {
        (true, ..) => "Cancelled",
        (_, true, _, true) => "Exchange · returned",
        (_, true, _, false) => "Returned in full",
        (_, _, true, true) => "Exchange · part returned",
        (_, _, true, false) => "Part returned",
        (_, _, _, true) => "Exchange",
        _ => "",
    }
}

/// How a bill was paid, in a few words for its row: "Cash + UPI", "Exchange credit + Cash",
/// "UPI waiting", "On account" when only money on the customer's account cleared it, or "Not
/// paid" when it is all left.
pub(crate) fn paid_words(b: &retail_store::sales::InvoiceSummary) -> String {
    let mut ways: Vec<&str> = Vec::new();
    if b.exchange {
        ways.push("Exchange credit");
    }
    ways.extend(b.paid_by.iter().map(|m| m.label()));
    if b.upi_waiting {
        ways.push("UPI waiting");
    }
    if ways.is_empty() && b.status == "final" {
        // No payment names this bill: what is no longer left, goods brought back apart, came
        // off it from money paid on the account.
        if !b.returned_in_full && b.due < b.total - b.returned_total {
            return "On account".into();
        }
        if b.due.0 > 0 {
            return "Not paid".into();
        }
    }
    ways.join(" + ")
}

pub(crate) fn refresh_bills(ctx: &Shared) {
    let ui = ctx.ui();
    // A bill opened from Dues: that list changes with it, and Bills is filled when it opens.
    if ui.global::<crate::App>().get_page() == "dues" {
        return crate::dues::refresh(ctx);
    }
    let p = ui.global::<People>();
    // Old program's bills are offered only once the old records are in.
    let has_old = ctx.store.borrow().has_old_records().unwrap_or(false);
    p.set_has_old(has_old);
    if p.get_bill_range() == 4 && !has_old {
        p.set_bill_range(0);
    }
    if p.get_bill_range() == 4 {
        return crate::old_records::refresh_bills(ctx);
    }
    let t = today();
    // An employee sees today's bills, and any bill found by its number or barcode to reprint
    // (Users and Access PRD §5.1).
    let employee = ctx.user().is_some_and(|u| !u.is_owner() && !u.is_accountant());
    let from = match p.get_bill_range() {
        _ if employee => if p.get_bill_search().trim().is_empty() { Some(t) } else { None },
        0 => Some(t),
        1 => Some(t - time::Duration::days(6)),
        2 => time::Date::from_calendar_date(t.year(), t.month(), 1).ok(),
        _ => None,
    };
    // Only their own bills unless the owner lets them see everyone's (§6.1).
    let cashier = ctx.user().filter(|u| employee && !ctx.store.borrow().allowed(u, retail_store::people::Allow::AllBillsToday)).map(|u| u.id);
    let list = ctx.store.borrow().invoices_by(&p.get_bill_search(), from, None, 500, cashier).unwrap_or_default();
    // What these bills came to, less what came back from them; a bill returned in full is not
    // counted (the user, 2026-11-27: only the bills that are sales count).
    let live: Vec<_> = list.iter().filter(|b| b.status == "final").collect();
    let billed: Paise = live.iter().map(|b| b.total).sum();
    let back: Paise = live.iter().map(|b| b.returned_total).sum();
    let kept = live.iter().filter(|b| !b.returned_in_full).count() as i64;
    let full = live.len() as i64 - kept;
    let cancelled = (list.len() - live.len()) as i64;
    let mut head = if back.0 > 0 {
        format!("{} · {} after returns · {} billed, {} came back", fmt::plural(kept, "bill", "bills"), (billed - back).format_inr(), billed.format_inr(), back.format_inr())
    } else {
        format!("{} · {}", fmt::plural(kept, "bill", "bills"), billed.format_inr())
    };
    if full > 0 {
        head.push_str(&format!(" · {} returned in full", fmt::plural(full, "bill", "bills")));
    }
    if cancelled > 0 {
        head.push_str(&format!(" · {cancelled} cancelled"));
    }
    p.set_bills_total(head.into());
    p.set_bills(fmt::model(
        list.into_iter()
            .map(|b| {
                let note = paid_words(&b);
                let r = row(
                    b.id,
                    b.number.clone(),
                    format!("{} · {}", b.customer_name, fmt::date_text(&b.date)),
                    b.items.to_string(),
                    if b.due.0 > 0 && b.status == "final" { b.due.format_inr() } else { "–".into() },
                    b.total.format_inr(),
                    bill_tag(&b),
                    if b.status == "cancelled" { "danger" } else if b.returned_in_full { "warning" } else { "info" },
                );
                ListRow { note: note.into(), ..r }
            })
            .collect(),
    ));
}

/// Plain words for handing money back, e.g. "Give back ₹1,000 in cash."
fn give_back(mode: PaymentMode, amount: Paise) -> String {
    let how = match mode {
        PaymentMode::Cash => "in cash",
        PaymentMode::Upi => "by UPI",
        PaymentMode::Card => "on the card",
        PaymentMode::Bank => "by bank transfer",
    };
    format!("Give back {} {how}.", amount.format_inr())
}

/// `2026-11-19 15:42:10` -> `19 Nov 2026 at 15:42`.
fn when_text(stamp: &str) -> String {
    let (date, time) = stamp.split_once(' ').unwrap_or((stamp, ""));
    let hm = time.get(..5).unwrap_or(time);
    if hm.is_empty() { fmt::date_text(date) } else { format!("{} at {hm}", fmt::date_text(date)) }
}

/// The bill as it was on the billing screen: its lines, totals, and how it was paid.
fn show_bill_lines(ctx: &Shared, p: &People, doc: &retail_store::sales::InvoiceDoc) {
    let lines: Vec<crate::BillLineView> = doc
        .lines
        .iter()
        .map(|l| {
            let (name, detail) = l.description.split_once(" · ").map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((l.description.clone(), String::new()));
            let detail = if l.hsn.starts_with("9988") && detail.is_empty() { "Stitching service".to_string() } else { detail };
            crate::BillLineView {
                name: name.into(),
                detail: detail.into(),
                qty: l.qty.to_string().into(),
                price: fmt::money_short(l.unit_price),
                discount: if l.discount.is_zero() { "–".into() } else { format!("−{}", l.discount.format_inr()).into() },
                amount: fmt::money(l.net),
            }
        })
        .collect();
    p.set_bd_lines(fmt::model(lines));
    let sum = |label: &str, value: String, strong: bool| crate::SumRow { label: label.into(), value: value.into(), strong };
    let mut sums = vec![sum("Price before discount", doc.gross.format_inr(), false)];
    if !doc.discount.is_zero() {
        sums.push(sum("Discount", format!("−{}", doc.discount.format_inr()), false));
    }
    if doc.scheme.charges_gst() {
        sums.push(sum("Value before GST", doc.taxable.format_inr(), false));
        if doc.igst.is_zero() {
            sums.push(sum("CGST", doc.cgst.format_inr(), false));
            sums.push(sum("SGST", doc.sgst.format_inr(), false));
        } else {
            sums.push(sum("IGST", doc.igst.format_inr(), false));
        }
    }
    if !doc.round_off.is_zero() {
        sums.push(sum("Round off", doc.round_off.format_inr(), false));
    }
    sums.push(sum("Total", doc.total.format_inr(), true));
    p.set_bd_sums(fmt::model(sums));
    let mut pays: Vec<String> = Vec::new();
    if !doc.advance_applied.is_zero() {
        pays.extend(crate::print::credit_lines(&ctx.store.borrow(), doc.id, doc.advance_applied));
    }
    for part in &doc.parts {
        let line = crate::print::paid_line(part, doc.date);
        pays.push(if part.utr.is_empty() { line } else { format!("{line} · UPI ref {}", crate::print::utr_text(&part.utr)) });
    }
    // The UPI that can be taken back when it never reached the shop (UPI QR PRD §5.4).
    let upi: Vec<_> = doc.parts.iter().filter(|x| x.mode == PaymentMode::Upi && doc.status == "final").collect();
    p.set_bd_upi_parts(fmt::strings(upi.iter().map(|x| crate::print::paid_line(x, doc.date))));
    p.set_bd_upi_ids(slint::ModelRc::new(slint::VecModel::from(upi.iter().map(|x| x.id as i32).collect::<Vec<_>>())));
    p.set_bd_na_open(false);
    if doc.upi_waiting.0 > 0 {
        pays.push(format!("To pay by UPI {}", doc.upi_waiting.format_inr()));
    }
    for part in &doc.later {
        pays.push(crate::print::paid_line(part, doc.date));
    }
    if doc.on_account.0 > 0 {
        pays.push(format!("Paid on account {}", doc.on_account.format_inr()));
    }
    // A bill that had money left to pay: what is paid of it and what is still left, large.
    let owed = doc.due.0 > 0 && doc.status == "final";
    let paid = doc.total - doc.left - doc.upi_waiting - doc.off_by_returns;
    p.set_bd_paid(if owed { fmt::money_short(paid) } else { "".into() });
    p.set_bd_left(if doc.left.0 > 0 { fmt::money_short(doc.left) } else { "".into() });
    p.set_bd_settled(if owed && doc.left.is_zero() && doc.upi_waiting.is_zero() { if doc.off_by_returns.0 > 0 { "Nothing left" } else { "Paid in full" } } else { "" }.into());
    p.set_bd_can_collect(doc.left.0 > 0);
    if let Some(r) = doc.return_by {
        pays.push(format!("Return by {}", retail_store::clock::display_date(r)));
    }
    if let Some(e) = doc.exchange_by {
        pays.push(format!("Exchange by {}", retail_store::clock::display_date(e)));
    }
    // What came back from it, and where the money went (the user, 2026-11-27).
    for r in ctx.store.borrow().returns_of_bill(doc.id).unwrap_or_default().into_iter().filter(|r| !r.undone) {
        let dues = if r.off_dues.0 > 0 && r.off_dues < r.amount { format!("{} off dues, ", r.off_dues.format_inr()) } else { String::new() };
        let went = if r.used_on.is_empty() { r.outcome.to_lowercase() } else { format!("credit used on {}", r.used_on) };
        let went = format!("{dues}{went}");
        pays.push(format!("Came back {}: {} {} ({}, {went})", fmt::date_text(&r.date), r.items, r.amount.format_inr(), r.number));
    }
    p.set_bd_pays(fmt::strings(pays));
}

/// The bill as it prints on the receipt printer, drawn for the screen.
fn show_bill_picture(ctx: &Shared) {
    use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
    let ui = ctx.ui();
    let p = ui.global::<People>();
    let id = p.get_bd_id() as i64;
    let width = ctx.store.borrow().setting("printer.thermal_width").ok().flatten().unwrap_or_else(|| "80".into());
    let Ok(data) = crate::print::invoice_data(&ctx.store.borrow(), id, &width, false) else { return };
    let Ok(r) = crate::print::renderer().lock() else { return };
    let Ok(pages) = r.pictures(retail_docs::PrintDoc::Receipt(&data), 8.0) else { return };
    let Some((w, h, rgba)) = pages.into_iter().next() else { return };
    let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
    for (px, c) in buf.make_mut_slice().iter_mut().zip(rgba.chunks_exact(4)) {
        *px = Rgba8Pixel { r: c[0], g: c[1], b: c[2], a: c[3] };
    }
    p.set_bd_picture(Image::from_rgba8_premultiplied(buf));
    p.set_bd_picture_width(w as f32 / 2.0);
    p.set_bd_picture_height(h as f32 / 2.0);
}

fn open_bill(ctx: &Shared, id: i64) {
    // Bills showing the old program's; everywhere else a bill is this app's.
    if ctx.ui().global::<People>().get_bill_range() == 4 && ctx.ui().global::<crate::App>().get_page() != "dues" {
        return crate::old_records::open_bill(ctx, id);
    }
    let store = ctx.store.borrow();
    let Ok(doc) = store.invoice(id) else { return };
    let preview = store.cancel_preview(id);
    drop(store);
    let ui = ctx.ui();
    let p = ui.global::<People>();
    p.set_bd_id(id as i32);
    p.set_bd_number(doc.number.clone().into());
    let info = [doc.customer_name.clone(), retail_store::clock::display_date(doc.date), doc.total.format_inr(), format!("Made by {}", doc.cashier)];
    p.set_bd_info(info.join(" · ").into());
    show_bill_lines(ctx, &p, &doc);
    let edit = ctx.store.borrow().edit_check(id);
    p.set_bd_can_edit(doc.status == "final" && edit.as_ref().is_ok_and(|e| e.blocked.is_none()));
    let returnable = doc.status == "final" && ctx.store.borrow().return_info(id).is_ok_and(|i| i.lines.iter().any(|l| !l.is_service && l.remaining().is_positive()));
    p.set_bd_can_return(returnable);
    let edit_blocked = edit.ok().and_then(|e| e.blocked).unwrap_or_default();
    let whose = Doc::Bill(id);
    p.set_bd_can_rename(ctx.store.borrow().customer_change_check(whose).is_ok_and(|k| k.blocked.is_none()));
    let edits = ctx.store.borrow().bill_edits(id).unwrap_or_default();
    let fixes = ctx.store.borrow().customer_changes(whose).unwrap_or_default();
    let mut history: Vec<(String, String)> = fixes.iter().map(|f| (f.at.clone(), crate::change_customer::history_line(f))).collect();
    history.extend(edits.into_iter().map(|(_, at, by, total, why)| {
        let when = format!("{} {}", fmt::date_text(at.get(..10).unwrap_or("")), at.get(11..16).unwrap_or(""));
        let by = if by.is_empty() { String::new() } else { format!(" by {by}") };
        let line = format!("Changed on {when}{by}: it was {} before. {why}", total.format_inr());
        (at, line)
    }));
    // Newest first.
    history.sort_by(|a, b| b.0.cmp(&a.0));
    p.set_bd_history(fmt::strings(history.into_iter().map(|(_, line)| line)));
    p.set_bd_view(0);
    p.set_bd_cancelled(
        doc.cancelled_at
            .as_deref()
            .map(|at| format!("Cancelled on {}. Reason: {}", when_text(at), doc.cancel_reason))
            .unwrap_or_default()
            .into(),
    );
    let (can, blocked, effects) = match preview {
        Ok(pv) => {
            let mut lines = Vec::new();
            if pv.items_back.is_positive() {
                lines.push(if pv.items_back.is_whole() {
                    let n = pv.items_back.milli() / 1000;
                    format!("{} back on the shelf.", if n == 1 { "1 item goes".to_string() } else { format!("{n} items go") })
                } else {
                    format!("Quantity {} goes back on the shelf.", pv.items_back)
                });
            }
            lines.extend(pv.refunds.iter().filter(|(_, a)| a.0 > 0).map(|(m, a)| give_back(*m, *a)));
            if pv.dues_cancelled.0 > 0 {
                lines.push(format!("{} no longer owes {} for this bill.", doc.customer_name, pv.dues_cancelled.format_inr()));
            }
            lines.push("The bill number stays in your records, marked Cancelled. Cancel and make it again puts its items on a new bill to correct.".into());
            (pv.blocked.is_none(), pv.blocked.unwrap_or_default(), lines)
        }
        Err(e) => (false, e.to_string(), Vec::new()),
    };
    let today = retail_store::clock::fmt_date(retail_store::clock::today());
    p.set_bd_remake(doc.status == "cancelled" && doc.cancelled_at.as_deref().is_some_and(|at| at.starts_with(&today)));
    p.set_bd_can_cancel(can);
    // One reason under the buttons: when cancelling is stopped too, its reason (the same
    // cause, ending in what to do instead) says it for both.
    p.set_bd_edit_blocked(if can { edit_blocked } else { String::new() }.into());
    p.set_bd_blocked(blocked.into());
    p.set_bd_effects(fmt::strings(effects));
    p.set_bd_reason("".into());
    p.set_dialog_error("".into());
    p.set_bd_confirm(false);
    p.set_bd_items_back(true);
    p.set_bd_older(doc.date != retail_store::clock::today());
    p.set_bd_open(true);
}

/// The owner takes back UPI marked received that never came: the bill waits for it again
/// and prints with its QR (UPI QR PRD §5.4).
fn upi_not_arrived(ctx: &Shared, owner: retail_store::setup::User, reason: String, payment_id: i64) {
    let ui = ctx.ui();
    let p = ui.global::<People>();
    let id = p.get_bd_id() as i64;
    let user = ctx.actor();
    let result = ctx.store.borrow_mut().upi_not_arrived(&user, &retail_store::sales::OwnerOverride { owner, reason }, payment_id);
    match result {
        Ok(wait) => {
            let left = ctx.store.borrow().upi_wait(wait).map(|w| w.left.format_inr()).unwrap_or_default();
            open_bill(ctx, id);
            refresh_bills(ctx);
            crate::upi::refresh_waiting(ctx);
            crate::home::refresh_badges(ctx);
            crate::print::print_invoice(ctx, id, "thermal");
            ctx.toast(format!("Bill {} waits for {left} by UPI again. It is printing with the QR.", p.get_bd_number()), "info");
        }
        Err(StoreError::Invalid(m)) => p.set_dialog_error(m.into()),
        Err(e) => {
            p.set_bd_na_open(false);
            ctx.error(&e);
        }
    }
}

/// What the Collect window is taking money for.
#[derive(Clone, Copy)]
enum CollectFor {
    /// What a customer owes in all.
    Account(i64),
    /// What is left on one bill.
    Bill(i64),
}

/// Opens the Collect window with everything owed filled in, to change when they pay less.
fn show_collect(ctx: &Shared, title: String, note: String, owed: Paise, upis: Vec<String>) {
    let ui = ctx.ui();
    let p = ui.global::<People>();
    p.set_collect_title(title.into());
    p.set_collect_note(note.into());
    p.set_collect_amount(owed.to_plain().into());
    p.set_collect_mode(0);
    p.set_collect_upis(fmt::strings(upis));
    p.set_collect_upi(0);
    p.set_dialog_error("".into());
    p.set_collect_open(true);
}

/// Puts a cancelled bill's items on New bill to be corrected and finished (PRD §13).
fn remake_bill(ctx: &Shared, id: i64) {
    let cart = match ctx.store.borrow().cart_from_cancelled_bill(id) {
        Ok(c) => c,
        Err(e) => return ctx.error(&e),
    };
    let number = ctx.store.borrow().invoice(id).map(|d| d.number).unwrap_or_default();
    ctx.ui().global::<People>().set_bd_open(false);
    let held = ctx.bill_state.borrow().clone().map(|st| crate::bill::load_cart(ctx, &st, cart)).unwrap_or(false);
    crate::ctx::go(ctx, "bill");
    ctx.toast(
        if held { format!("Bill {number}'s items are on a new bill; the bill you were on is held. Correct it and finish.") } else { format!("Bill {number}'s items are on a new bill. Correct it and finish.") },
        "success",
    );
}

fn cancel_bill(ctx: &Shared, owner: retail_store::setup::User, reason: String, remake: bool) {
    let ui = ctx.ui();
    let p = ui.global::<People>();
    let id = p.get_bd_id() as i64;
    let user = ctx.actor();
    let items_back = ctx.ui().global::<People>().get_bd_items_back();
    let result = ctx.store.borrow_mut().cancel_bill_with(&user, id, &retail_store::sales::OwnerOverride { owner, reason }, items_back);
    match result {
        Ok(r) => {
            p.set_bd_open(false);
            p.set_bd_confirm(false);
            let back: Paise = r.refunds.iter().map(|(_, a)| *a).sum();
            let msg = if back.0 > 0 {
                let parts: Vec<String> = r.refunds.iter().filter(|(_, a)| a.0 > 0).map(|(m, a)| format!("{} {}", m.label(), a.format_inr())).collect();
                format!("Bill {} cancelled. Give back {} ({}).", r.number, back.format_inr(), parts.join(", "))
            } else {
                format!("Bill {} cancelled.", r.number)
            };
            ctx.toast(msg, "success");
            refresh_bills(ctx);
            if remake {
                remake_bill(ctx, id);
            }
        }
        Err(e) => p.set_dialog_error(e.to_string().into()),
    }
}

fn refresh_customers(ctx: &Shared) {
    let ui = ctx.ui();
    if ui.global::<crate::App>().get_page() == "dues" {
        return crate::dues::refresh(ctx);
    }
    let p = ui.global::<People>();
    let list = ctx.store.borrow().customers(&p.get_cust_search()).unwrap_or_default();
    let dues = ctx.store.borrow().account_balance(retail_domain::accounting::acct::RECEIVABLES).unwrap_or_default();
    p.set_dues_total(format!("Customers owe you {} in total", dues.format_inr()).into());
    p.set_customers(fmt::model(
        list.into_iter()
            .map(|c| {
                let (tag, kind) = if c.dues.0 > 0 { ("Owes money", "warning") } else { ("Nothing due", "success") };
                let adv = if c.advance.0 > 0 { c.advance.format_inr() } else { "–".into() };
                let due = if c.dues.0 > 0 { c.dues.format_inr() } else { "–".into() };
                row(c.id, c.name, c.phone, String::new(), adv, due, tag, kind)
            })
            .collect(),
    ));
}

/// The notice on Vendors naming records that are surely one vendor twice: "R R TEXTILES and
/// R R TEXTILE have the same GSTIN. METRO is in the list twice. Open one and press …".
fn vendor_twice(groups: &[(Vec<retail_store::parties::Vendor>, retail_store::same_vendor::Why)]) -> String {
    if groups.is_empty() {
        return String::new();
    }
    let said: Vec<String> = groups
        .iter()
        .map(|(g, why)| {
            let names: Vec<&str> = g.iter().map(|v| v.name.as_str()).collect();
            if names.iter().all(|n| *n == names[0]) {
                let times = if names.len() == 2 { "twice".to_string() } else { format!("{} times", names.len()) };
                format!("{} is in the list {times}", names[0])
            } else {
                let list = match names.as_slice() {
                    [a, b] => format!("{a} and {b}"),
                    [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
                    [] => String::new(),
                };
                let what = if *why == retail_store::same_vendor::Why::Gstin { "the same GSTIN" } else { "the same name" };
                format!("{list} have {what}")
            }
        })
        .collect();
    format!("{}. Open one of them and press Same vendor twice? to join them into one.", said.join(". "))
}

/// The vendor list again, after a vendor is edited.
pub fn refresh_vendors_pub(ctx: &Shared) {
    refresh_vendors(ctx);
}

fn refresh_vendors(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<People>();
    let store = ctx.store.borrow();
    let vendors = store.vendors("").unwrap_or_default();
    let vt: Paise = vendors.iter().map(|v| v.payable.max(Paise::ZERO)).sum();
    p.set_vendor_total(format!("You owe vendors {}", vt.format_inr()).into());
    p.set_vendor_twice(vendor_twice(&store.same_vendor_groups().unwrap_or_default()).into());
    p.set_vendors(fmt::model(
        vendors
            .into_iter()
            .map(|v| {
                let sub = [retail_store::setup::state_name(&v.state_code).to_string(), if v.gstin.is_empty() { String::new() } else { format!("GSTIN {}", v.gstin) }, v.phone.clone()]
                    .into_iter()
                    .filter(|x| !x.is_empty())
                    .collect::<Vec<_>>()
                    .join(" · ");
                row(v.id, v.name, sub, String::new(), String::new(), v.payable.format_inr(), "", "")
            })
            .collect(),
    ));
}

pub(crate) fn open_customer(ctx: &Shared, id: i64) {
    let store = ctx.store.borrow();
    let Ok(cust) = store.customer(id) else { return };
    let ui = ctx.ui();
    let p = ui.global::<People>();
    p.set_cd_id(id as i32);
    p.set_cd_name(cust.name.clone().into());
    let mut info = vec![cust.phone.clone()];
    if !cust.gstin.is_empty() {
        info.push(format!("GSTIN {}", cust.gstin));
    }
    if !cust.address.is_empty() {
        info.push(cust.address.clone());
    }
    p.set_cd_info(info.into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ").into());
    p.set_cd_bills(fmt::model(
        store
            .customer_invoices(id)
            .unwrap_or_default()
            .into_iter()
            .filter(|b| b.status == "final")
            .map(|b| {
                let tag = bill_tag(&b);
                let r = row(b.id, b.number.clone(), fmt::date_text(&b.date), String::new(), if b.due.0 > 0 { b.due.format_inr() } else { "–".into() }, b.total.format_inr(), tag, if b.returned_in_full { "warning" } else { "info" });
                ListRow { note: paid_words(&b).into(), ..r }
            })
            .collect(),
    ));
    let orders = store.customer_tailoring_orders(id).unwrap_or_default();
    p.set_cd_orders(fmt::model(
        orders
            .into_iter()
            .map(|o| {
                let kind = if o.status == "delivered" { "success" } else if o.is_open() { "info" } else { "neutral" };
                let day = if o.status == "delivered" { format!("Handed over {}", fmt::date_text(&o.delivered_on)) } else { format!("Ready by {}", fmt::date_text(&o.due_on)) };
                row(o.id, format!("{} · {}", o.number, o.jobs), day, String::new(), String::new(), crate::tailoring::left_words(&o).0.into(), retail_store::tailoring::order_status_label(&o.status), kind)
            })
            .collect(),
    ));
    p.set_cd_measures(fmt::model(
        store
            .customer_measurements(id)
            .unwrap_or_default()
            .into_iter()
            .map(|(job, taken, fields)| row(0, job, fields.iter().map(|(n, v)| format!("{n} {v}")).collect::<Vec<_>>().join(" · "), format!("Taken {}", fmt::date_text(&taken)), String::new(), String::new(), "", ""))
            .collect(),
    ));
    drop(store);
    crate::crm::fill_customer(ctx, id);
    crate::ctx::go(ctx, "customer-detail");
}

/// Everything from the first entry: statements show the whole history of what is owed.
fn statement_from() -> time::Date {
    time::Date::from_calendar_date(2000, time::Month::January, 1).unwrap_or(time::Date::MIN)
}

fn mode_words(text: &str) -> String {
    text.split(", ")
        .map(|part| {
            let (m, rest) = part.split_once(" · ").map(|(a, b)| (a, Some(b))).unwrap_or((part, None));
            let word = match m {
                "cash" => "Cash",
                "upi" => "UPI",
                "card" => "Card",
                "bank" => "Bank",
                other => other,
            };
            match rest {
                Some(r) => format!("{word} · {r}"),
                None => word.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// (what happened, details) for one statement line.
pub fn statement_words(vendor: bool, e: &retail_store::reports::PartyEntry) -> (String, String) {
    let what = match (vendor, e.kind.as_str()) {
        (_, "opening") => "Old dues from before the app".to_string(),
        (false, "bill") => format!("Bill {}", e.number),
        (true, "bill") if e.number.is_empty() => "Vendor bill".to_string(),
        (true, "bill") => format!("Vendor bill {}", e.number),
        (false, "payment") => "Payment received".to_string(),
        (true, "payment") if e.number.is_empty() => "Paid".to_string(),
        (true, "payment") => format!("Paid with bill {}", e.number),
        (true, "sale_support") => format!("Sale support {}", e.number),
        (false, _) => format!("Return {}", e.number),
        (true, _) => format!("Sent back {}", e.number),
    };
    let detail = match (vendor, e.kind.as_str()) {
        (false, "bill") if e.paid.is_zero() => "Nothing paid at the counter".to_string(),
        (false, "bill") => format!("Paid at the counter: {}", mode_words(&e.detail)),
        (_, "payment") => mode_words(&e.detail),
        (false, "return") => "Taken off what is owed".to_string(),
        (true, "return") if e.detail.is_empty() => "Taken off what we owe".to_string(),
        (true, "return") => format!("Taken off what we owe · {}", e.detail),
        (true, "sale_support") => format!("Their part of the {}, taken off what we owe", e.detail),
        _ => e.detail.clone(),
    };
    (what, detail)
}

fn owed_text(vendor: bool, name: &str, amount: Paise) -> String {
    match (vendor, amount.0) {
        (_, 0) => format!("Nothing owed between the shop and {name}"),
        (false, a) if a > 0 => format!("{name} owes {}", amount.format_inr()),
        (false, _) => format!("The shop owes {name} {}", (-amount).format_inr()),
        (true, a) if a > 0 => format!("The shop owes {name} {}", amount.format_inr()),
        (true, _) => format!("{name} owes the shop {}", (-amount).format_inr()),
    }
}

fn party_name(ctx: &Shared, vendor: bool, id: i64) -> (String, String) {
    let store = ctx.store.borrow();
    if vendor {
        store.vendor(id).map(|v| (v.name, [v.phone, if v.gstin.is_empty() { String::new() } else { format!("GSTIN {}", v.gstin) }].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · "))).unwrap_or_default()
    } else {
        store
            .customer(id)
            .map(|c| (c.name, [c.phone, if c.gstin.is_empty() { String::new() } else { format!("GSTIN {}", c.gstin) }, c.address].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ")))
            .unwrap_or_default()
    }
}

pub fn open_statement(ctx: &Shared, party: &str, id: i64) {
    let vendor = party == "vendor";
    let (name, _) = party_name(ctx, vendor, id);
    let st = ctx.store.borrow().party_statement(vendor, id, statement_from(), today()).unwrap_or_default();
    let ui = ctx.ui();
    let p = ui.global::<People>();
    p.set_st_party(party.into());
    p.set_st_id(id as i32);
    p.set_st_title(format!("Statement · {name}").into());
    let billed: Paise = st.entries.iter().map(|e| e.charged).sum();
    let paid: Paise = st.entries.iter().map(|e| e.paid).sum();
    p.set_st_summary(format!("{}. Billed {} and paid {} in all. Newest first.", owed_text(vendor, &name, st.closing), billed.format_inr(), paid.format_inr()).into());
    p.set_st_rows(fmt::model(
        st.entries
            .iter()
            .rev()
            .map(|e| {
                let (what, detail) = statement_words(vendor, e);
                // A vendor's bill opens to look at again, with the photo of their bill.
                let bill = vendor && e.kind == "bill" && e.doc_id > 0;
                let files = if bill { ctx.store.borrow().bill_files(e.doc_id).map(|f| f.len()).unwrap_or(0) } else { 0 };
                let kept = match files {
                    0 => String::new(),
                    1 => "photo of the bill kept".to_string(),
                    n => format!("{n} photos or PDFs kept"),
                };
                let sub = [fmt::date_text(&e.date), detail, kept].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                let dash = |v: Paise| if v.is_zero() { String::new() } else { v.format_inr() };
                row(if bill { e.doc_id } else { -1 }, what, sub, dash(e.charged), dash(e.paid), e.balance.format_inr(), "", "")
            })
            .collect(),
    ));
    p.set_st_open(true);
}

/// The statement as an A4 document, oldest first.
pub fn statement_data(ctx: &Shared, party: &str, id: i64) -> retail_docs::StatementData {
    use retail_store::clock::display_date;
    let vendor = party == "vendor";
    let (name, info) = party_name(ctx, vendor, id);
    let t = today();
    let store = ctx.store.borrow();
    let st = store.party_statement(vendor, id, statement_from(), t).unwrap_or_default();
    let company = store.company().ok();
    let first = st.entries.first().map(|e| fmt::date_text(&e.date)).unwrap_or_else(|| display_date(t));
    retail_docs::StatementData {
        shop_name: company.as_ref().map(|c| c.name.clone()).unwrap_or_default(),
        shop_gstin: company.as_ref().map(|c| c.gstin.clone()).unwrap_or_default(),
        title: "Statement of account".into(),
        period: format!("{first} to {}", display_date(t)),
        generated: format!("Made by Local Retail on {} at {}", display_date(t), retail_store::clock::now_string().get(11..16).unwrap_or("")),
        party_name: name.clone(),
        party_info: info,
        charged_label: "Billed".into(),
        paid_label: "Paid".into(),
        opening_label: "Owed at the start".into(),
        opening: st.opening.format_inr(),
        rows: st
            .entries
            .iter()
            .map(|e| {
                let (what, detail) = statement_words(vendor, e);
                let dash = |v: Paise| if v.is_zero() { String::new() } else { v.format_inr() };
                retail_docs::StatementRow { date: fmt::date_text(&e.date), what, detail, charged: dash(e.charged), paid: dash(e.paid), balance: e.balance.format_inr() }
            })
            .collect(),
        closing_text: owed_text(vendor, &name, st.closing),
        note: if vendor {
            "Vendor bills are listed by their bill date. Goods sent back for a refund are not listed because they do not change what is owed.".into()
        } else {
            "Returns refunded in money and stitching advances are not listed because they do not change what is owed.".into()
        },
        // A customer's statement carries one QR for everything owed now (UPI QR PRD §7).
        upi: if vendor { None } else { crate::print::upi_qr(&ctx.store.borrow(), None, st.closing, &format!("Statement {}", display_date(t)), &format!("ST{}", retail_store::clock::fmt_date(t).replace('-', "")), true) },
    }
}

thread_local! {
    static OLD_DUES_TARGET: std::cell::RefCell<(String, i64)> = const { std::cell::RefCell::new((String::new(), 0)) };
}

pub fn wire(ctx: &Shared) {
    wire_party_import(ctx);
    let c = ctx.clone();
    ctx.ui().global::<People>().on_open_old_dues(move |party, id| {
        let name = if party == "customer" {
            c.store.borrow().customer(id as i64).map(|x| x.name).unwrap_or_default()
        } else {
            c.store.borrow().vendor(id as i64).map(|x| x.name).unwrap_or_default()
        };
        OLD_DUES_TARGET.with(|t| *t.borrow_mut() = (party.to_string(), id as i64));
        let ui = c.ui();
        let p = ui.global::<People>();
        p.set_od_title(if party == "customer" { format!("Old dues: {name} owes the shop") } else { format!("Old dues: the shop owes {name}") }.into());
        p.set_od_amount("".into());
        p.set_od_note("".into());
        p.set_dialog_error("".into());
        p.set_od_open(true);
    });
    let c = ctx.clone();
    ctx.ui().global::<People>().on_save_old_dues(move || {
        let ui = c.ui();
        let p = ui.global::<People>();
        let amount = match Paise::parse(&p.get_od_amount()) {
            Ok(a) => a,
            Err(e) => return p.set_dialog_error(e.to_string().into()),
        };
        let (party, id) = OLD_DUES_TARGET.with(|t| t.borrow().clone());
        let user = c.actor();
        let r = c.store.borrow_mut().add_opening_balance(&user, &party, id, amount, &p.get_od_note());
        match r {
            Ok(()) => {
                p.set_od_open(false);
                if party == "customer" {
                    open_customer(&c, id);
                } else {
                    refresh_vendors(&c);
                }
                c.toast(format!("Old dues of {} added", amount.format_inr()), "success");
            }
            Err(e) => p.set_dialog_error(e.to_string().into()),
        }
    });

    let c = ctx.clone();
    ctx.ui().global::<People>().on_open_statement(move |party, id| open_statement(&c, &party, id as i64));
    let c = ctx.clone();
    ctx.ui().global::<People>().on_print_statement(move || {
        let ui = c.ui();
        let p = ui.global::<People>();
        let (party, id) = (p.get_st_party().to_string(), p.get_st_id() as i64);
        crate::print::save_statement(&c, &statement_data(&c, &party, id));
    });
    let c = ctx.clone();
    ctx.ui().global::<People>().on_open_customer(move |id| open_customer(&c, id as i64));
    let c = ctx.clone();
    ctx.ui().global::<People>().on_cd_open_order(move |id| c.ui().global::<crate::Tailor>().invoke_open(id));
    ctx.on_page("bills", refresh_bills);
    ctx.on_page("customers", refresh_customers);
    ctx.on_page("vendors", refresh_vendors);
    let ui = ctx.ui();
    let p = ui.global::<People>();

    let c = ctx.clone();
    p.on_bills_changed(move || refresh_bills(&c));
    let c = ctx.clone();
    p.on_reprint(move |id, kind| {
        if kind == "pdf" {
            crate::print::save_invoice_pdf(&c, id as i64);
        } else {
            crate::print::print_invoice(&c, id as i64, &kind);
        }
    });

    let c = ctx.clone();
    p.on_open_bill(move |id| open_bill(&c, id as i64));
    let c = ctx.clone();
    p.on_upi_not_arrived(move || {
        let ui = c.ui();
        let p = ui.global::<People>();
        let reason = p.get_bd_na_reason().trim().to_string();
        if reason.is_empty() {
            p.set_dialog_error("Write why: what did the shop's phone or the customer's app show?".into());
            return;
        }
        let Some(pid) = slint::Model::row_data(&p.get_bd_upi_ids(), p.get_bd_na_index().max(0) as usize) else { return };
        p.set_dialog_error("".into());
        let run = move |c: &Shared, owner: retail_store::setup::User| upi_not_arrived(c, owner, reason, pid as i64);
        if c.is_owner() {
            let owner = c.actor();
            run(&c, owner);
        } else {
            let number = p.get_bd_number().to_string();
            c.ask_owner_pin(&format!("Owner approval: UPI on bill {number} did not come"), "", move |c2, owner, _| run(c2, owner));
        }
    });
    let c = ctx.clone();
    p.on_bd_view_changed(move || {
        if c.ui().global::<People>().get_bd_view() == 1 {
            show_bill_picture(&c);
        }
    });
    let c = ctx.clone();
    let start_cancel = |c: &Shared, remake: bool| {
        let ui = c.ui();
        let p = ui.global::<People>();
        let reason = p.get_bd_reason().trim().to_string();
        if reason.is_empty() {
            p.set_dialog_error("Write why the bill is being cancelled".into());
            return;
        }
        p.set_dialog_error("".into());
        if c.is_owner() {
            let owner = c.actor();
            cancel_bill(c, owner, reason, remake);
        } else {
            let number = p.get_bd_number().to_string();
            c.ask_owner_pin(&format!("Owner approval to cancel bill {number}"), "", move |c2, owner, _| cancel_bill(c2, owner, reason, remake));
        }
    };
    p.on_cancel_bill(move || start_cancel(&c, false));
    let c = ctx.clone();
    p.on_cancel_and_remake(move || start_cancel(&c, true));
    let c = ctx.clone();
    p.on_edit_bill(move || {
        let id = c.ui().global::<People>().get_bd_id() as i64;
        let open = move |c: &Shared, owner: retail_store::setup::User| {
            let Some(st) = c.bill_state.borrow().clone() else { return };
            match crate::bill::start_edit(c, &st, id, owner) {
                Ok(held) => {
                    c.ui().global::<People>().set_bd_open(false);
                    crate::ctx::go(c, "bill");
                    c.toast(if held { "The bill you were on is held. Change this one and Save changes." } else { "Change the bill and Save changes. It keeps its number." }, "info");
                }
                Err(e) => c.toast(e, "danger"),
            }
        };
        if c.is_owner() {
            open(&c, c.actor());
        } else {
            c.ask_owner_pin("Owner approval to edit this bill", "", move |c2, owner, _| open(c2, owner));
        }
    });

    // From a customer's page to New bill with them on it.
    let c = ctx.clone();
    p.on_cd_new_bill(move || {
        let id = c.ui().global::<People>().get_cd_id() as i64;
        let Some(st) = c.bill_state.borrow().clone() else { return };
        match crate::bill::start_for_customer(&c, &st, id) {
            Ok(()) => crate::ctx::go(&c, "bill"),
            Err(e) => c.toast(e, "danger"),
        }
    });

    // From the bill to Returns with it chosen, instead of finding it again there.
    let c = ctx.clone();
    p.on_return_bill(move || {
        let ui = c.ui();
        let p = ui.global::<People>();
        let id = p.get_bd_id();
        p.set_bd_open(false);
        crate::ctx::go(&c, "returns");
        ui.global::<crate::Returns>().invoke_choose(id);
    });

    let c = ctx.clone();
    p.on_remake_bill(move || {
        let id = c.ui().global::<People>().get_bd_id() as i64;
        remake_bill(&c, id);
    });

    let c = ctx.clone();
    p.on_customers_changed(move || refresh_customers(&c));

    // One window collects on a customer's account and on one bill.
    let target = Rc::new(Cell::new(CollectFor::Account(0)));
    let upi_ids: Rc<RefCell<Vec<i64>>> = Rc::default();
    let (c, t, ids) = (ctx.clone(), target.clone(), upi_ids.clone());
    p.on_collect(move |id| {
        let Ok(cust) = c.store.borrow().customer(id as i64) else { return };
        if cust.dues.0 <= 0 {
            return c.toast(format!("{} does not owe anything", cust.name), "success");
        }
        t.set(CollectFor::Account(cust.id));
        ids.borrow_mut().clear();
        show_collect(&c, format!("Collect from {}", cust.name), format!("Owes {}. It pays off the oldest bills first.", fmt::money_short(cust.dues)), cust.dues, vec![]);
    });

    let (c, t, ids) = (ctx.clone(), target.clone(), upi_ids.clone());
    p.on_bd_collect(move || {
        let id = c.ui().global::<People>().get_bd_id() as i64;
        let Ok(doc) = c.store.borrow().invoice(id) else { return };
        if doc.left.0 <= 0 {
            return c.toast(format!("Nothing is left to pay on bill {}", doc.number), "success");
        }
        t.set(CollectFor::Bill(id));
        let upis = c.user().and_then(|u| c.store.borrow().upi_choices(&u).ok()).unwrap_or_default();
        *ids.borrow_mut() = upis.iter().map(|u| u.id).collect();
        show_collect(&c, format!("Collect on bill {}", doc.number), format!("{} · {} left to pay", doc.customer_name, fmt::money_short(doc.left)), doc.left, upis.iter().map(|u| u.label()).collect());
    });

    let (c, t) = (ctx.clone(), target.clone());
    p.on_save_collect(move || {
        let ui = c.ui();
        let p = ui.global::<People>();
        let amount = match Paise::parse(&p.get_collect_amount()) {
            Ok(a) => a,
            Err(e) => return p.set_dialog_error(e.to_string().into()),
        };
        let mode = PaymentMode::ALL[p.get_collect_mode().clamp(0, 3) as usize];
        let user = c.actor();
        let upi = upi_ids.borrow().get(p.get_collect_upi().max(0) as usize).copied().filter(|_| mode == PaymentMode::Upi);
        let saved = match t.get() {
            CollectFor::Account(id) => c.store.borrow_mut().receive_due(&user, id, mode, amount, ""),
            CollectFor::Bill(id) => c.store.borrow_mut().receive_bill_due(&user, id, mode, amount, upi),
        };
        if let Err(e) = saved {
            return p.set_dialog_error(e.to_string().into());
        }
        p.set_collect_open(false);
        let page = ui.global::<crate::App>().get_page();
        match t.get() {
            CollectFor::Account(id) => {
                refresh_customers(&c);
                if page == "dues" {
                    crate::dues::to_list(&c);
                }
                if page == "customer-detail" {
                    open_customer(&c, id);
                }
                if page == "bill" {
                    crate::bill::refresh_card_now(&c);
                }
            }
            // The bill stays open, saying what is left now, ready to print again.
            CollectFor::Bill(id) => {
                open_bill(&c, id);
                refresh_bills(&c);
            }
        }
        crate::home::refresh_badges(&c);
        c.toast(format!("Received {}", amount.format_inr()), "success");
    });

    let c = ctx.clone();
    p.on_save_customer(move || {
        let ui = c.ui();
        let p = ui.global::<People>();
        let input = CustomerInput {
            name: p.get_c_name().to_string(),
            phone: p.get_c_phone().to_string(),
            gstin: p.get_c_gstin().to_string(),
            address: p.get_c_address().to_string(),
            ..Default::default()
        };
        let user = c.actor();
        let r = c.store.borrow_mut().save_customer(&user, None, &input);
        match r {
            Ok(_) => {
                p.set_customer_open(false);
                for set in [People::set_c_name, People::set_c_phone, People::set_c_gstin, People::set_c_address, People::set_dialog_error] {
                    set(&p, "".into());
                }
                refresh_customers(&c);
            }
            Err(e) => p.set_dialog_error(e.to_string().into()),
        }
    });

    // Paying a vendor.
    let pay_target = Rc::new(Cell::new(0i64));
    let (c, t) = (ctx.clone(), pay_target.clone());
    p.on_pay_vendor(move |id| {
        let Ok(v) = c.store.borrow().vendor(id as i64) else { return };
        let ui = c.ui();
        let p = ui.global::<People>();
        t.set(id as i64);
        p.set_pay_title(format!("Pay {} (you owe {})", v.name, v.payable.format_inr()).into());
        p.set_pay_amount(v.payable.max(Paise::ZERO).to_plain().into());
        p.set_dialog_error("".into());
        p.set_pay_open(true);
    });
    let (c, t) = (ctx.clone(), pay_target);
    p.on_save_pay(move || {
        let ui = c.ui();
        let p = ui.global::<People>();
        let amount = match Paise::parse(&p.get_pay_amount()) {
            Ok(a) => a,
            Err(e) => return p.set_dialog_error(e.to_string().into()),
        };
        let mode = [PaymentMode::Cash, PaymentMode::Upi, PaymentMode::Bank][p.get_pay_mode().clamp(0, 2) as usize];
        let user = c.actor();
        match c.store.borrow_mut().pay_vendor(&user, t.get(), mode, amount, "") {
            Ok(_) => {
                p.set_pay_open(false);
                refresh_vendors(&c);
                c.toast(format!("Paid {}", amount.format_inr()), "success");
            }
            Err(e) => p.set_dialog_error(e.to_string().into()),
        }
    });
}

/// The customers or vendors file being imported (PRD §20.1): checked, shown, then imported
/// on the owner's word.
#[derive(Default)]
pub struct PartyFile {
    kind: Option<retail_store::import_parties::PartyKind>,
    text: String,
}

thread_local! {
    static PARTY_FILE: std::cell::RefCell<PartyFile> = std::cell::RefCell::new(PartyFile::default());
}

fn party_kind(k: i32) -> retail_store::import_parties::PartyKind {
    if k == 1 { retail_store::import_parties::PartyKind::Vendors } else { retail_store::import_parties::PartyKind::Customers }
}

fn party_words(kind: retail_store::import_parties::PartyKind) -> (&'static str, &'static str) {
    match kind {
        retail_store::import_parties::PartyKind::Customers => ("customer", "customers"),
        retail_store::import_parties::PartyKind::Vendors => ("vendor", "vendors"),
    }
}

/// What a file holds, in words for the dialog.
fn party_text(rep: &retail_store::import_parties::PartyImport, kind: retail_store::import_parties::PartyKind, done: bool) -> String {
    let (one, many) = party_words(kind);
    let mut t = String::new();
    if !rep.new_rows.is_empty() {
        let n = rep.new_rows.len() as i64;
        let head = if done { format!("Added {}", fmt::plural(n, one, many)) } else { format!("{n} new {}", if n == 1 { one } else { many }) };
        t.push_str(&format!("{head}:\n{}", rep.new_rows.join("\n")));
        if rep.with_dues > 0 {
            let who = if kind == retail_store::import_parties::PartyKind::Customers { "owed to the shop" } else { "the shop owes" };
            t.push_str(&format!(
                "\n\nOld dues {who}: {} on {}. {} the books as old dues from before the app, dated today.",
                rep.dues.format_inr(),
                fmt::plural(rep.with_dues as i64, one, many),
                if done { "They are in" } else { "They go into" }
            ));
        }
    } else if rep.errors.is_empty() {
        t.push_str(&format!("No new {many} in this file."));
    }
    if !rep.skipped.is_empty() {
        t.push_str(&format!("\n\nAlready in the shop, left as they are:\n{}", rep.skipped.join("\n")));
    }
    t.trim().to_string()
}

/// Checks a file's text and shows what importing it would do.
pub fn check_party_text(ctx: &Shared, k: i32, text: String) {
    let kind = party_kind(k);
    let (_, many) = party_words(kind);
    let ui = ctx.ui();
    let p = ui.global::<People>();
    let rep = match ctx.store.borrow().check_party_import(kind, &text) {
        Ok(r) => r,
        Err(e) => return ctx.error(&e),
    };
    p.set_pi_kind(k);
    p.set_pi_done(false);
    if !rep.errors.is_empty() {
        p.set_pi_ready(false);
        p.set_pi_title(format!("Nothing can be imported yet – fix {}", fmt::plural(rep.errors.len() as i64, "row", "rows")).into());
        p.set_pi_text(format!("{}\n\nCorrect the file and choose it again. Nothing has been saved.", rep.errors.join("\n")).into());
    } else {
        p.set_pi_ready(!rep.new_rows.is_empty());
        p.set_pi_title(if rep.new_rows.is_empty() { format!("No new {many}") } else { format!("Import these {many}?") }.into());
        p.set_pi_text(party_text(&rep, kind, false).into());
        p.set_pi_action(format!("Import {}", fmt::plural(rep.new_rows.len() as i64, party_words(kind).0, many)).into());
    }
    PARTY_FILE.with(|f| *f.borrow_mut() = PartyFile { kind: Some(kind), text });
    p.set_pi_open(true);
}

fn wire_party_import(ctx: &Shared) {
    let ui = ctx.ui();
    let p = ui.global::<People>();
    let c = ctx.clone();
    p.on_import_parties(move |k| {
        let (_, many) = party_words(party_kind(k));
        let Some(path) = rfd::FileDialog::new().set_title(format!("Choose the {many} spreadsheet (CSV)")).add_filter("Spreadsheet (CSV)", &["csv", "txt"]).pick_file() else { return };
        match std::fs::read(&path) {
            // Spreadsheets saved on Windows may not be UTF-8; keep what can be read.
            Ok(bytes) => check_party_text(&c, k, String::from_utf8_lossy(&bytes).into_owned()),
            Err(e) => c.toast(format!("Could not read the file: {e}"), "danger"),
        }
    });
    let c = ctx.clone();
    p.on_confirm_party_import(move || {
        let Some((kind, text)) = PARTY_FILE.with(|f| {
            let f = f.borrow();
            f.kind.map(|k| (k, f.text.clone()))
        }) else {
            return;
        };
        let ui = c.ui();
        let p = ui.global::<People>();
        let user = c.actor();
        let result = c.store.borrow_mut().import_parties_csv(&user, kind, &text);
        match result {
            Ok(rep) if rep.imported => {
                let (_, many) = party_words(kind);
                p.set_pi_ready(false);
                p.set_pi_done(true);
                p.set_pi_title(format!("{} imported", many[..1].to_uppercase() + &many[1..]).into());
                p.set_pi_text(party_text(&rep, kind, true).into());
                refresh_customers(&c);
                refresh_vendors(&c);
            }
            Ok(rep) => {
                p.set_pi_ready(false);
                p.set_pi_title("Nothing was imported".into());
                p.set_pi_text(if rep.errors.is_empty() { party_text(&rep, kind, false) } else { rep.errors.join("\n") }.into());
            }
            Err(e) => {
                p.set_pi_ready(false);
                p.set_pi_title("Nothing was imported".into());
                p.set_pi_text(e.to_string().into());
            }
        }
    });
    let c = ctx.clone();
    p.on_party_template(move |k| {
        let kind = party_kind(k);
        let (name, body) = match kind {
            retail_store::import_parties::PartyKind::Customers => ("customer-import-template.csv", retail_store::import_parties::CUSTOMER_TEMPLATE),
            retail_store::import_parties::PartyKind::Vendors => ("vendor-import-template.csv", retail_store::import_parties::VENDOR_TEMPLATE),
        };
        let dir = crate::paths::reports_dir();
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(name);
        match std::fs::write(&path, body) {
            Ok(()) => {
                let _ = crate::paths::open_external(&path.display().to_string());
                c.toast(format!("Template saved: {}. Fill it in, save as CSV, then import.", path.display()), "success");
            }
            Err(e) => c.toast(format!("Could not save the template: {e}"), "danger"),
        }
    });
}
