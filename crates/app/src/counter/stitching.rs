//! Tailoring on the owner's phone (UI/UX foundation §18.24): the orders and one order, whom to
//! measure and for what, and saving it. Tailoring is a business of its own: nothing here is
//! added to a shop figure.

use retail_link::books::{Garment, Garments, OrderJob, OrderList, OrderRow, OrderSheet, People, Person, SharedBill, Stitching};
use retail_link::stitching::{Change, Saved};
use retail_store::clock::{parse_date, today};
use retail_store::phones::PairedPhone;
use retail_store::sales::CartCustomer;
use retail_store::tailoring::{self, JobField, OrderSummary, pieces_label, same_name};
use retail_store::tailoring_phone::Garment as Shown;
use retail_store::{Store, StoreResult};

use super::books::id_of;
use crate::Shared;
use crate::fmt;

const PAGE: usize = 40;

/// A list from its first row down to at least `down_to`, so a phone that reads it again stays
/// where it was. A search looks at every order.
pub(crate) fn orders(store: &Store, list: OrderList, search: &str, down_to: usize) -> StoreResult<Stitching> {
    let list = match list {
        _ if !search.is_empty() => tailoring::OrderList::All,
        OrderList::ToStitch => tailoring::OrderList::ToStitch,
        OrderList::Ready => tailoring::OrderList::Ready,
        OrderList::MoneyLeft => tailoring::OrderList::Owed,
        OrderList::All => tailoring::OrderList::All,
    };
    let waiting = store.tailoring_counts()?;
    let all = store.tailoring_orders(list, None, search)?;
    let shown = down_to.div_ceil(PAGE).max(1) * PAGE;
    Ok(Stitching {
        to_stitch: waiting.to_stitch,
        ready: waiting.ready,
        money_left: waiting.owed,
        count: all.len() as i64,
        rows: all.iter().take(shown).map(row).collect(),
    })
}

fn row(o: &OrderSummary) -> OrderRow {
    let day = |iso: &str| parse_date(iso).map(fmt::short_day).unwrap_or_default();
    let (when, tone) = match o.status.as_str() {
        "cancelled" => ("Cancelled".to_string(), ""),
        "delivered" => (day(&o.delivered_on), ""),
        "ready" => ("Ready".to_string(), "good"),
        _ => match parse_date(&o.due_on) {
            Ok(d) if d < today() => (format!("Late · {}", fmt::short_day(d)), "late"),
            Ok(d) if d == today() => ("Today".to_string(), "soon"),
            Ok(d) if d == today() + time::Duration::DAY => ("Tomorrow".to_string(), "soon"),
            _ => (day(&o.due_on), ""),
        },
    };
    OrderRow {
        key: o.id.to_string(),
        number: o.number.clone(),
        customer: o.customer_name.clone(),
        garments: o.jobs.clone(),
        state: tailoring::order_status_label(&o.status).into(),
        day: when,
        tone: tone.into(),
        left: crate::tailoring::left_words(o).0.into(),
    }
}

pub(crate) fn order(store: &Store, key: &str) -> StoreResult<Option<OrderSheet>> {
    let o = match store.tailoring_order(id_of(key)) {
        Err(retail_store::StoreError::NotFound(_)) => return Ok(None),
        o => o?,
    };
    let kinds = store.job_types()?;
    let s = &o.summary;
    let jobs = o
        .jobs
        .iter()
        .map(|j| {
            // The boxes Edit order has: what the owner measures, then what only this order has.
            let mut points = kinds.iter().find(|k| same_name(&k.name, &j.job_type)).map(|k| k.fields.clone()).unwrap_or_default();
            for (name, _) in &j.measurements {
                match points.iter_mut().find(|p| same_name(p, name)) {
                    Some(p) => *p = name.clone(),
                    None => points.push(name.clone()),
                }
            }
            OrderJob {
                key: j.id.to_string(),
                title: pieces_label(j.pieces, &j.job_type),
                garment: j.job_type.clone(),
                detail: [j.description.trim(), j.instructions.trim()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · "),
                measured: j.measurements.clone(),
                can_measure: s.status != "cancelled" && !points.is_empty(),
                points,
            }
        })
        .collect();
    let dates = [("Booked", &s.booked_on), ("Trial", &s.trial_on), ("Promised", &s.due_on), ("Handed over", &s.delivered_on)];
    let mut money = Vec::new();
    if !s.own_use && !s.total.is_zero() {
        money.push(("Total".to_string(), fmt::money_short(s.total).into()));
        for p in store.order_payments(o.summary.id)? {
            let day = parse_date(&p.date).map(fmt::short_day).unwrap_or_default();
            money.push((format!("{} · {} · {day}", p.what.label(), p.mode.label()), fmt::money_short(p.amount).into()));
        }
        if s.left.0 > 0 {
            money.push(("Left to pay".into(), fmt::money_short(s.left).into()));
        }
    }
    Ok(Some(OrderSheet {
        row: row(s),
        jobs,
        dates: dates.into_iter().filter(|(_, d)| !d.is_empty()).map(|(n, d)| (n.into(), fmt::date_text(d))).collect(),
        money,
        notes: o.notes.trim().into(),
        bill: if s.status == "delivered" && o.invoice_id.is_some() { format!("order/{}", s.id) } else { String::new() },
    }))
}

/// The stitching bill of an order, to send; `None` without one.
pub(crate) fn share(store: &Store, order: &str) -> StoreResult<Option<SharedBill>> {
    let Ok(o) = store.tailoring_order(id_of(order)) else { return Ok(None) };
    let Some(bill) = o.invoice_id.filter(|_| o.summary.status == "delivered") else { return Ok(None) };
    super::books::shared(store, bill).map(Some)
}

pub(crate) fn people(store: &Store, search: &str) -> StoreResult<People> {
    let people = store.people_to_measure(search)?;
    Ok(People { people: people.into_iter().map(|p| Person { key: p.id.to_string(), name: p.name, ending: p.ending }).collect() })
}

/// What the owner stitches and measures, with the customer's last numbers when there is one.
pub(crate) fn garments(store: &Store, customer: &str) -> StoreResult<Garments> {
    let garments = store
        .job_types()?
        .into_iter()
        .map(|k| {
            let last = if customer.is_empty() { None } else { store.last_measurements(id_of(customer), &k.name)? };
            let (on, last) = last.unwrap_or_default();
            let last_day = parse_date(&on).map(|d| if d == today() { "Today".into() } else { fmt::date_text(&on) }).unwrap_or_default();
            Ok(Garment { key: k.id.to_string(), name: k.name, points: k.fields, last, last_day })
        })
        .collect::<StoreResult<_>>()?;
    Ok(Garments { garments })
}

/// Saves what the owner measured or changed on the phone. The computer's own tailoring pages
/// follow, and keep what is being typed on them.
pub(crate) fn save(c: &Shared, phone: &PairedPhone, change: Change) -> Saved {
    let done = {
        let mut store = c.store.borrow_mut();
        match &change {
            Change::Measure { customer, name, phone: mobile, garment, shown, taken } => {
                let id = Some(id_of(customer)).filter(|_| !customer.is_empty());
                let who = CartCustomer { id, name: name.clone(), phone: mobile.clone(), ..Default::default() };
                store.phone_measure(phone, &who, id_of(garment), shown, taken)
            }
            Change::MeasureJob { order, job, shown, taken } => store.phone_measure_job(phone, id_of(order), id_of(job), shown, taken).map(|()| id_of(order)),
            Change::Garment { garment, was, points_were, name, points } => {
                let shown = Shown { id: Some(id_of(garment)).filter(|_| !garment.is_empty()), name: was.clone(), points: points_were.clone() };
                let points: Vec<JobField> = points.iter().map(|(was, name)| JobField { was: was.clone(), name: name.clone() }).collect();
                store.phone_save_garment(phone, &shown, name, &points)
            }
            Change::RemoveGarment { garment, name } => {
                let shown = Shown { id: Some(id_of(garment)), name: name.clone(), points: vec![] };
                store.phone_remove_garment(phone, &shown).map(|()| id_of(garment))
            }
        }
    };
    match done {
        Ok(id) => {
            crate::tailoring::changed_on_phone(c, &change, id);
            Saved { ok: true, why: String::new(), key: id.to_string() }
        }
        Err(e) => Saved { ok: false, why: e.to_string(), key: String::new() },
    }
}
