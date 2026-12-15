//! Read-only owner receipts. Never resume a cart or reprice a posted sale.
use retail_domain::sale::SaleTotals;
use retail_domain::{Paise, Qty};
use retail_link::{LiveBill, LiveLine, Ticket, Today};
use retail_store::clock::{display_date, fmt_date, today};
use retail_store::sales::{Cart, InvoiceSummary};
use retail_store::{Store, StoreResult};

use crate::people::{bill_tag, paid_words};

/// Fetch either the index or one receipt. Resolve keys against the shop's
/// current day and current holds each time, never against a list position.
pub(crate) fn read(store: &Store, key: Option<&str>) -> StoreResult<Today> {
    let day = today();
    let mut result = Today::default();
    if key.is_none_or(|k| k.starts_with("hold/")) {
        for h in store.held_bills()? {
            let (token, cart) = store.held_cart(h.id)?;
            let id = format!("hold/{token}");
            let when = if h.at.starts_with(&fmt_date(day)) {
                h.at.get(11..16).unwrap_or_default().to_string()
            } else {
                crate::fmt::date_text(h.at.get(..10).unwrap_or_default())
            };
            if let Some(selected) = key {
                if selected == id {
                    result.bill = Some(held(store, &cart, h.by, when)?);
                    return Ok(result);
                }
                continue;
            }
            // Desktop hold labels count rows. Show pieces here, matching Live and the receipt.
            let items: Qty = cart.lines.iter().map(|l| Qty(l.qty)).sum();
            let units = if items == Qty::units(1) { "1 item".into() } else { format!("{items} items") };
            let name = cart.customer.as_ref().map_or("", |c| c.name.trim());
            let title = if name.is_empty() { units } else { join(&[name, &units]) };
            let total = store
                .preview_sale(&cart)
                .ok()
                .map(|p| p.totals.grand_total.format_inr_short())
                .unwrap_or_default();
            result.tickets.push(Ticket {
                key: id,
                held: true,
                title,
                subtitle: join(&[&when, &h.by]),
                total,
            });
        }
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
                paid.push_str(" + Due");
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
    add(&mut bill, "Due at sale", doc.due);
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
