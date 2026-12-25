//! Read-only owner receipts. Never resume a cart or reprice a posted sale.
use retail_domain::sale::SaleTotals;
use retail_domain::{Paise, Qty};
use retail_link::{LiveBill, LiveLine, Ticket, Today};
use retail_store::clock::{display_date, fmt_date, today};
use retail_store::phones::PairedPhone;
use retail_store::sales::review::Decision;
use retail_store::sales::{Cart, InvoiceSummary};
use retail_store::{Store, StoreResult};

use crate::people::{bill_tag, paid_words};

pub(crate) fn amounts(rows: Vec<(String, i64)>) -> Vec<(String, String)> {
    rows.into_iter()
        .map(|(label, value)| (label, Paise(value).format_inr()))
        .collect()
}

fn decision_ticket(row: &Decision) -> Ticket {
    let mut subtitle = join(&[&decision_time(row), &row.cashier, &row.customer]);
    if let Some(invoice) = &row.invoice_number {
        subtitle.push('\n');
        subtitle.push_str(invoice);
    }
    Ticket {
        key: format!("decision/{}", row.id),
        held: false,
        title: if row.approved { "Approved" } else { "Declined" }.into(),
        subtitle,
        total: row.total.format_inr_short(),
    }
}

fn decision_time(row: &Decision) -> String {
    let date = crate::fmt::date_text(row.at.get(..10).unwrap_or_default());
    format!("{} {}", date, row.at.get(11..16).unwrap_or_default())
}

pub(crate) fn read_phone(
    store: &Store,
    phone: &PairedPhone,
    key: Option<&str>,
) -> StoreResult<Today> {
    let mut page = Today {
        history: true,
        ..Default::default()
    };
    let Some(query) = key else {
        return Ok(Today {
            history: true,
            ..read(store, None)?
        });
    };
    if let Some(id) = query.strip_prefix("decision/") {
        let Ok(id) = id.parse::<i64>() else {
            return Ok(page);
        };
        let Some((row, receipt)) = store.phone_decision(phone, id)? else {
            return Ok(page);
        };
        let time = decision_time(&row);
        let items = receipt.lines.iter().map(|l| Qty(l.qty)).sum::<Qty>();
        page.reason = row.reason;
        page.bill = Some(LiveBill {
            state: match row.invoice_number {
                Some(invoice) => format!("{invoice}\n{time}"),
                None => time,
            },
            cashier: row.cashier,
            customer: customer(&row.customer),
            items: items.to_string(),
            total: row.total.format_inr_short(),
            lines: receipt
                .lines
                .into_iter()
                .map(|l| {
                    let mut item = line(
                        &l.description,
                        Qty(l.qty),
                        Paise(l.price),
                        Paise(l.discount),
                        Some(Paise(l.net)),
                    );
                    item.service = l.service;
                    item
                })
                .collect(),
            summary: amounts(receipt.amounts),
            ..Default::default()
        });
        return Ok(page);
    }
    let before = if query == "approvals" {
        None
    } else if let Some(cursor) = query.strip_prefix("approvals/") {
        let Ok(id) = cursor.parse::<i64>() else {
            return Ok(page);
        };
        Some(id)
    } else {
        return read(store, key);
    };
    let rows = store.phone_decisions(phone, before)?;
    if rows.len() > 30 {
        page.older = Some(format!("approvals/{}", rows[29].id));
    }
    page.tickets = rows.iter().take(30).map(decision_ticket).collect();
    Ok(page)
}

fn hold_time(at: &str) -> String {
    if at.starts_with(&fmt_date(today())) {
        at.get(11..16).unwrap_or_default().to_string()
    } else {
        crate::fmt::date_text(at.get(..10).unwrap_or_default())
    }
}

/// The bills on hold now.
pub(crate) fn holds(store: &Store) -> StoreResult<Vec<Ticket>> {
    let mut rows = Vec::new();
    for h in store.held_bills()? {
        let (token, cart) = store.held_cart(h.id)?;
        // Desktop hold labels count rows. Show pieces here, matching Live and the receipt.
        let items: Qty = cart.lines.iter().map(|l| Qty(l.qty)).sum();
        let units = if items == Qty::units(1) { "1 item".into() } else { format!("{items} items") };
        let name = cart.customer.as_ref().map_or("", |c| c.name.trim());
        let total = store.preview_sale(&cart).ok().map(|p| p.totals.grand_total.format_inr_short()).unwrap_or_default();
        rows.push(Ticket {
            key: format!("hold/{token}"),
            held: true,
            title: if name.is_empty() { units } else { join(&[name, &units]) },
            subtitle: join(&[&hold_time(&h.at), &h.by]),
            total,
        });
    }
    Ok(rows)
}

/// Fetch either the index or one receipt. Resolve keys against the shop's
/// current day and current holds each time, never against a list position.
/// `bill/` opens a bill of any day; the phone app before 1.1 asks for `sale/`, of today.
pub(crate) fn read(store: &Store, key: Option<&str>) -> StoreResult<Today> {
    let day = today();
    let mut result = Today::default();
    if let Some(number) = key.and_then(|k| k.strip_prefix("bill/")) {
        if let Some(sale) = store.bill_numbered(number)? {
            result.share = sale.status == "final";
            result.bill = Some(completed(store, &sale)?);
        }
        return Ok(result);
    }
    if let Some(token) = key.and_then(|k| k.strip_prefix("hold/")) {
        for h in store.held_bills()? {
            let (found, cart) = store.held_cart(h.id)?;
            if found == token {
                result.bill = Some(held(store, &cart, h.by, hold_time(&h.at))?);
                break;
            }
        }
        return Ok(result);
    }
    if key.is_none() {
        result.tickets = holds(store)?;
    }
    if key.is_none_or(|k| k.starts_with("sale/")) {
        let number = key
            .and_then(|k| k.strip_prefix("sale/"))
            .unwrap_or_default();
        for sale in store.invoices(number, Some(day), Some(day), -1)? {
            if sale.status != "final" {
                continue;
            }
            let id = format!("sale/{}", sale.number);
            if let Some(selected) = key {
                if selected == id {
                    result.bill = Some(completed(store, &sale)?);
                    break;
                }
                continue;
            }
            let tag = if sale.returned { bill_tag(&sale) } else { "" };
            let mut paid = paid_words(&sale);
            if sale.due.0 > 0 && !sale.paid_by.is_empty() {
                paid.push_str(&format!(" · {} left", sale.due.format_inr_short()));
            }
            result.tickets.push(Ticket {
                key: id,
                held: false,
                subtitle: join(&[&sale.customer_name, &paid, tag]),
                title: sale.number,
                total: sale.total.format_inr_short(),
            });
        }
    }
    Ok(result)
}

fn join(parts: &[&str]) -> String {
    parts
        .iter()
        .copied()
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn customer(name: &str) -> String {
    if name.trim().is_empty() {
        "Walk-in customer".into()
    } else {
        name.into()
    }
}

pub(crate) fn line(
    description: &str,
    qty: Qty,
    price: Paise,
    discount: Paise,
    net: Option<Paise>,
) -> LiveLine {
    let (name, detail) = description.split_once(" · ").unwrap_or((description, ""));
    LiveLine {
        name: name.into(),
        detail: detail.into(),
        qty: qty.to_string(),
        price: price.format_inr_short(),
        discount: if discount.is_zero() {
            String::new()
        } else {
            discount.format_inr()
        },
        amount: net.map(|v| v.format_inr()).unwrap_or_else(|| "—".into()),
        ..Default::default()
    }
}

pub(crate) fn add(bill: &mut LiveBill, label: &str, amount: Paise) {
    if !amount.is_zero() {
        bill.summary.push((label.into(), amount.format_inr()));
    }
}

pub(crate) fn totals(bill: &mut LiveBill, t: &SaleTotals, gst: bool) {
    bill.total = t.grand_total.format_inr_short();
    if !t.discount.is_zero() {
        add(bill, "Before discount", t.gross);
        add(bill, "Discount", -t.discount);
    }
    if gst {
        add(bill, "Before GST", t.taxable);
        add(bill, "CGST", t.cgst);
        add(bill, "SGST", t.sgst);
        add(bill, "IGST", t.igst);
    }
    add(bill, "Round off", t.round_off);
    bill.summary
        .push(("Total".into(), t.grand_total.format_inr()));
}

fn held(store: &Store, cart: &Cart, cashier: String, when: String) -> StoreResult<LiveBill> {
    // A rule may have changed since Hold. Keep all items readable even if the
    // till needs a correction before it can quote the price again.
    let preview = store.preview_sale(cart).ok();
    let mut bill = LiveBill {
        state: if preview.is_some() {
            when
        } else {
            "Check on PC".into()
        },
        cashier,
        customer: customer(cart.customer.as_ref().map_or("", |c| &c.name)),
        items: cart
            .lines
            .iter()
            .map(|l| Qty(l.qty))
            .sum::<Qty>()
            .to_string(),
        lines: cart
            .lines
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let r = preview.as_ref().and_then(|p| p.lines.get(i));
                line(
                    &l.description,
                    Qty(l.qty),
                    Paise(l.unit_price),
                    r.map_or(Paise::ZERO, |r| r.total_discount()),
                    r.map(|r| r.net),
                )
            })
            .collect(),
        ..Default::default()
    };
    if let Some(p) = preview {
        totals(&mut bill, &p.totals, store.company()?.scheme.charges_gst());
        if !cart.credits.is_empty() {
            match store.preview_credit(cart, p.totals.grand_total) {
                Ok(credit) => {
                    add(&mut bill, "Exchange credit", -credit);
                    bill.summary.push((
                        "To pay".into(),
                        (p.totals.grand_total - credit).format_inr(),
                    ));
                }
                Err(_) => bill.state = "Check credit on PC".into(),
            }
        }
    }
    Ok(bill)
}

fn completed(store: &Store, sale: &InvoiceSummary) -> StoreResult<LiveBill> {
    let doc = store.invoice(sale.id)?;
    let mut bill = LiveBill {
        state: join(&[&display_date(doc.date), bill_tag(sale)]),
        cashier: doc.cashier,
        customer: customer(&doc.customer_name),
        items: sale.items.to_string(),
        lines: doc
            .lines
            .iter()
            .map(|l| line(&l.description, l.qty, l.unit_price, l.discount, Some(l.net)))
            .collect(),
        ..Default::default()
    };
    totals(
        &mut bill,
        &SaleTotals {
            gross: doc.gross,
            discount: doc.discount,
            taxable: doc.taxable,
            cgst: doc.cgst,
            sgst: doc.sgst,
            igst: doc.igst,
            round_off: doc.round_off,
            grand_total: doc.total,
            ..Default::default()
        },
        doc.scheme.charges_gst(),
    );
    add(
        &mut bill,
        if sale.exchange {
            "Exchange credit"
        } else {
            "Paid before"
        },
        doc.advance_applied,
    );
    for (mode, amount) in doc.payments {
        add(&mut bill, mode.label(), amount);
    }
    add(&mut bill, "UPI waiting", doc.upi_waiting);
    add(&mut bill, "Paid later", doc.later.iter().map(|p| p.amount).sum::<Paise>() + doc.on_account);
    add(&mut bill, "Left to pay", doc.left);
    add(&mut bill, "Returned", sale.returned_total);
    if !sale.returned_in_full {
        for (label, date) in [("Return by", doc.return_by), ("Exchange by", doc.exchange_by)] {
            if let Some(day) = date {
                bill.summary.push((label.into(), display_date(day)));
            }
        }
    }
    Ok(bill)
}
