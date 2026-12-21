//! What the owner's phone looks up on request (PRD §24 Phase 5): bills of any days, a bill's
//! PDF to send, and products. Read from the shop's data each time, off the window's thread.

use retail_domain::Paise;
use retail_link::books::{BillRow, Bills, Choices, Days, Facet, Found, Pick, Product, ProductRow, Products, Question, SharedBill, SizeRow};
use retail_store::browse;
use retail_store::catalog::{ProductKind, ProductSummary, VariantInfo};
use retail_store::clock::{fmt_date, parse_date, today};
use retail_store::sales::InvoiceSummary;
use retail_store::{Store, StoreResult};
use time::Duration;

use crate::people::{bill_tag, paid_words};

const PAGE: i64 = 40;

pub(crate) fn answer(store: &Store, question: Question) -> StoreResult<Found> {
    Ok(match question {
        Question::Bills { days, search, older } => Found::Bills(bills(store, &days, search.trim(), older.as_deref())?),
        Question::Share { key } => share(store, &key)?.map_or(Found::Nothing, Found::Share),
        Question::Choices { by, pick } => {
            let facet = match by {
                Facet::Brand => browse::Facet::Brand,
                Facet::Item => browse::Facet::Item,
                Facet::SubItem => browse::Facet::SubItem,
            };
            let names = store.box_names();
            Found::Choices(Choices { names: [names.brand, names.item, names.sub_item], choices: store.shelf_choices(facet, &asked(pick))? })
        }
        Question::Products { pick, skip } => {
            let page = store.shelf(&asked(pick), skip.into(), PAGE)?;
            Found::Products(Products { products: page.products.iter().map(product_row).collect(), count: page.count })
        }
        Question::Product { key } => product(store, &key)?.map_or(Found::Nothing, Found::Product),
    })
}

fn asked(p: Pick) -> browse::Pick {
    browse::Pick { brand: p.brand, item: p.item, sub_item: p.sub_item, search: p.search }
}

fn bills(store: &Store, days: &Days, search: &str, older: Option<&str>) -> StoreResult<Bills> {
    let now = today();
    let (from, to) = match days {
        // Looking for one bill or customer means wherever it is.
        _ if !search.is_empty() => (None, None),
        Days::Today => (Some(now), Some(now)),
        Days::Week => (Some(now - Duration::days(6)), Some(now)),
        Days::Range { from, to } => {
            let (a, b) = (parse_date(from)?, parse_date(to)?);
            (Some(a.min(b)), Some(a.max(b)))
        }
        Days::All => (None, None),
    };
    // An older page's place that cannot be read shows no bills, never the first page again.
    let before = older.map(|o| o.parse().unwrap_or(0));
    let page = store.bills_page(search, from, to, before, PAGE)?;
    let sum = store.bills_sum(search, from, to)?;
    let held = if *days == Days::Today && search.is_empty() && before.is_none() {
        super::today::holds(store)?
    } else {
        Vec::new()
    };
    let yesterday = fmt_date(now - Duration::days(1));
    let now = fmt_date(now);
    let row = |b: InvoiceSummary| BillRow {
        key: format!("bill/{}", b.number),
        day: match &b.date {
            d if *d == now => "Today".into(),
            d if *d == yesterday => "Yesterday".into(),
            d => crate::fmt::day_text(d),
        },
        time: b.time.clone(),
        customer: b.customer_name.clone(),
        items: b.items.to_string(),
        paid: paid_words(&b),
        tag: bill_tag(&b).into(),
        due: b.due.0 > 0 && b.status == "final",
        cancelled: b.status != "final",
        total: b.total.format_inr_short(),
        number: b.number,
    };
    Ok(Bills {
        held,
        bills: page.bills.into_iter().map(row).collect(),
        count: sum.count,
        total: sum.total.format_inr_short(),
        older: page.older.map(|id| id.to_string()),
    })
}

/// The bill's PDF and its customer's mobile. The only place a mobile number is given to the
/// phone: the owner tapped send on this bill.
fn share(store: &Store, key: &str) -> StoreResult<Option<SharedBill>> {
    let Some(bill) = store.bill_numbered(key.strip_prefix("bill/").unwrap_or_default())?.filter(|b| b.status == "final") else {
        return Ok(None);
    };
    let failed = retail_store::StoreError::Invalid;
    let data = crate::print::invoice_data(store, bill.id, "80", true).map_err(failed)?;
    let mobile = retail_store::parties::normalize_phone(&data.customer_phone);
    let pdf = crate::print::renderer()
        .lock()
        .map_err(|_| failed("The printer's text is busy".into()))?
        .invoice_a4(&data)
        .map_err(|e| failed(e.to_string()))?;
    Ok(Some(SharedBill {
        file: format!("{}.pdf", bill.number.replace('/', "-")),
        words: format!("Bill {} from {}: {}", bill.number, data.shop_name, bill.total.format_inr_short()),
        phone: if mobile.len() == 10 { format!("91{mobile}") } else { String::new() },
        pdf,
    }))
}

fn price(low: Paise, high: Paise) -> String {
    if low == high { low.format_inr_short() } else { format!("{} – {}", low.format_inr_short(), high.format_inr_short()) }
}

fn stock(qty: retail_domain::Qty, kind: ProductKind) -> String {
    match kind {
        ProductKind::Fabric => format!("{qty} m"),
        _ if qty == retail_domain::Qty::units(1) => "1 piece".into(),
        _ => format!("{qty} pieces"),
    }
}

fn product_row(p: &ProductSummary) -> ProductRow {
    let name = p.name.strip_prefix(p.brand.as_str()).filter(|_| !p.brand.is_empty()).map(str::trim).filter(|n| !n.is_empty()).unwrap_or(&p.name);
    ProductRow {
        key: p.id.to_string(),
        brand: p.brand.clone(),
        name: name.into(),
        stock: stock(p.on_hand, p.kind),
        price: price(p.min_price, p.max_price),
        none_left: p.on_hand.0 <= 0,
    }
}

fn product(store: &Store, key: &str) -> StoreResult<Option<Product>> {
    let Some(p) = store.product_summary(key.parse().unwrap_or(0))? else { return Ok(None) };
    // A size's row at an older price is shown while it has pieces.
    let shown = |v: &VariantInfo| v.active && (!v.older() || v.on_hand.0 > 0);
    Ok(Some(Product {
        row: product_row(&p),
        sizes: store
            .product_variants(p.id)?
            .into_iter()
            .filter(shown)
            .map(|v| SizeRow {
                older: v.older(),
                stock: stock(v.on_hand, v.kind),
                price: v.price.format_inr_short(),
                none_left: v.on_hand.0 <= 0,
                size: v.size,
                colour: v.color,
            })
            .collect(),
        details: store.product_attributes(p.id)?.into_iter().filter(|(_, v)| !v.trim().is_empty()).collect(),
    }))
}
