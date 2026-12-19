//! Tailoring and stitching orders (the Tailoring module of the product docs).
//!
//! The owner measures; an outside cutter cuts; an outside karigar stitches. The app keeps
//! what each customer gave to stitch, the day promised, what they paid and when, and what
//! they still have to pay. What is stitched and what is measured for it is the owner's list.

use retail_domain::accounting::{Journal, PaymentMode, acct};
use retail_domain::{Paise, Qty};
use rusqlite::{Connection, OptionalExtension, params};
use time::Date;

use crate::clock::{fmt_date, now_string, parse_date, today};
use crate::parties::normalize_phone;
use crate::posting::{TAILORING_BOOK, audit, next_number, post_journal_in, required};
use crate::sales::{Cart, CartCustomer, CartDiscount, CartLine, Checkout, FinalizedSale, SERVICE_HSN, prepare_sale, write_sale};
use crate::setup::{User, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

/// Stitching bills' own number series, e.g. `TL/2026-27/0001` (Tailoring module §9).
pub const BILL_SERIES: &str = "tailoring_bill";
pub const BILL_PREFIX: &str = "TL";

pub const STATUSES: &[(&str, &str)] = &[
    ("booked", "Booked"),
    ("with_cutter", "With cutter"),
    ("with_tailor", "With stitching tailor"),
    ("trial", "Ready for trial"),
    ("alteration", "Alteration"),
    ("ready", "Ready"),
    ("delivered", "Handed over"),
    ("cancelled", "Cancelled"),
];

pub fn status_label(s: &str) -> &'static str {
    STATUSES.iter().find(|(k, _)| *k == s).map(|(_, l)| *l).unwrap_or("Unknown")
}

/// Where an order is, in the words of the Tailoring lists ([`OrderList`]): to stitch, ready,
/// handed over, or cancelled. The steps between (with the cutter, with the tailor, trial,
/// alteration) are no longer used (the user, 2026-12-01: only Ready, which can be undone); an
/// older order still in one is to stitch. Its history keeps the steps it went through.
pub fn order_status_label(s: &str) -> &'static str {
    match s {
        "ready" | "delivered" | "cancelled" => status_label(s),
        _ => "To stitch",
    }
}

/// Something the owner stitches, its usual charge, and what they measure for it, in their own
/// words and order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobType {
    pub id: i64,
    pub name: String,
    pub default_charge: Paise,
    pub fields: Vec<String>,
}

/// One measurement of a job type being saved: its name, and the name it had before (empty
/// for a new one), so what is already measured for customers follows the new name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JobField {
    pub was: String,
    pub name: String,
}

#[derive(Debug, Clone, Default)]
pub struct JobInput {
    pub job_type: String,
    pub description: String,
    /// `customer` (their own cloth) or `shop` (bought here).
    pub fabric_source: String,
    pub measurements: Vec<(String, String)>,
    pub instructions: String,
    /// Charge for one piece.
    pub charge: Paise,
    /// How many pieces of the same thing, on the same measurements (0 counts as 1).
    pub pieces: i64,
}

impl JobInput {
    pub fn pieces(&self) -> i64 {
        self.pieces.max(1)
    }

    /// The charge for all the pieces.
    pub fn line_charge(&self) -> Paise {
        Paise(self.charge.0 * self.pieces())
    }
}

/// "Pant" or "2 × Pant".
pub fn pieces_label(pieces: i64, job_type: &str) -> String {
    if pieces > 1 { format!("{pieces} × {job_type}") } else { job_type.to_string() }
}

#[derive(Debug, Clone, Default)]
pub struct TailoringOrderInput {
    pub customer: CartCustomer,
    /// Family's own clothes: no customer bill; worker costs go to owner's drawings (PRD §10.4).
    pub own_use: bool,
    pub due_on: Option<Date>,
    pub trial_on: Option<Date>,
    pub notes: String,
    pub jobs: Vec<JobInput>,
    pub advance: Vec<(PaymentMode, Paise)>,
    /// The UPI ID a UPI advance went to; `None` for tailoring's own.
    pub upi_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderSummary {
    pub id: i64,
    pub number: String,
    pub customer_name: String,
    pub customer_phone: String,
    pub status: String,
    pub own_use: bool,
    pub booked_on: String,
    pub due_on: String,
    pub trial_on: String,
    /// The day it was handed over; empty before that.
    pub delivered_on: String,
    pub total: Paise,
    /// Paid before it was handed over.
    pub advance: Paise,
    /// What the customer still has to pay: the total less the advance until it is handed
    /// over, then what its stitching bill is still owed; nothing once cancelled.
    pub left: Paise,
    pub jobs: String,
}

impl OrderSummary {
    pub fn is_open(&self) -> bool {
        !matches!(self.status.as_str(), "delivered" | "cancelled")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobDetail {
    pub id: i64,
    pub job_type: String,
    pub description: String,
    pub fabric_source: String,
    pub measurements: Vec<(String, String)>,
    pub instructions: String,
    /// Charge for one piece; [`JobDetail::line_charge`] is for all of them.
    pub charge: Paise,
    pub pieces: i64,
    pub cutter: Option<(i64, String)>,
    pub cutter_cost: Paise,
    pub tailor: Option<(i64, String)>,
    pub tailor_cost: Paise,
    pub cost_posted: bool,
}

impl JobDetail {
    pub fn line_charge(&self) -> Paise {
        Paise(self.charge.0 * self.pieces)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderDetail {
    pub summary: OrderSummary,
    pub customer_id: Option<i64>,
    pub notes: String,
    pub jobs: Vec<JobDetail>,
    pub events: Vec<(String, String, String)>,
    pub invoice_id: Option<i64>,
}

/// The lists on the Tailoring screen, which do not repeat each other (the user, 2026-12-20:
/// Orders, Open, Stitching bills and Dues all showed the same thing).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderList {
    /// Not ready yet, the day promised first on top.
    ToStitch,
    /// Waiting for the customer.
    Ready,
    /// Handed over with money left to pay, the oldest first.
    Owed,
    /// Handed over, the newest first.
    HandedOver,
    /// Every order, cancelled ones too, the newest booked first.
    All,
}

impl OrderList {
    /// The day the list is narrowed by: the day promised until it is handed over, then the
    /// day it was handed over; the day it was booked among all orders.
    fn day(self) -> &'static str {
        match self {
            OrderList::ToStitch | OrderList::Ready => "o.due_on",
            OrderList::Owed | OrderList::HandedOver => "o.delivered_on",
            OrderList::All => "o.booked_on",
        }
    }
}

/// How many orders wait in each list.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OrderCounts {
    pub to_stitch: i64,
    pub ready: i64,
    pub owed: i64,
}

/// SQL: what the customer still has to pay on order `o` ([`OrderSummary::left`]).
fn left_to_pay() -> String {
    format!(
        "CASE WHEN o.status = 'cancelled' OR o.own_use = 1 THEN 0
              WHEN o.status = 'delivered' THEN COALESCE((SELECT {} FROM sales_invoices i WHERE i.id = o.invoice_id AND i.status = 'final'), 0)
              ELSE o.total - o.advance END",
        crate::tailoring_money::DUE_LEFT
    )
}

fn order_select() -> String {
    format!(
        "SELECT o.id, o.number, o.customer_name, o.customer_phone, o.status, o.own_use, o.booked_on, o.due_on, COALESCE(o.trial_on, ''), COALESCE(o.delivered_on, ''),
                o.total, o.advance, {},
                COALESCE((SELECT group_concat(CASE WHEN j.pieces > 1 THEN j.pieces || ' × ' || j.job_type ELSE j.job_type END, ', ') FROM tailoring_jobs j WHERE j.order_id = o.id), '')
         FROM tailoring_orders o",
        left_to_pay()
    )
}

fn map_summary(r: &rusqlite::Row) -> rusqlite::Result<OrderSummary> {
    Ok(OrderSummary {
        id: r.get(0)?,
        number: r.get(1)?,
        customer_name: r.get(2)?,
        customer_phone: r.get(3)?,
        status: r.get(4)?,
        own_use: r.get(5)?,
        booked_on: r.get(6)?,
        due_on: r.get(7)?,
        trial_on: r.get(8)?,
        delivered_on: r.get(9)?,
        total: Paise(r.get(10)?),
        advance: Paise(r.get(11)?),
        left: Paise(r.get(12)?),
        jobs: r.get(13)?,
    })
}

fn event(conn: &Connection, order_id: i64, status: &str, note: &str, user: &User) -> StoreResult<()> {
    conn.execute(
        "INSERT INTO tailoring_events(order_id, status, note, at, user_id) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![order_id, status, note, now_string(), user.id],
    )?;
    Ok(())
}

/// Posts the agreed cutter/tailor cost (per piece, times the pieces) for jobs not yet posted: a payable to each worker,
/// charged to stitching cost (or owner's drawings for own-use orders).
fn post_worker_costs(conn: &Connection, order_id: i64, own_use: bool, user: &User) -> StoreResult<()> {
    post_worker_costs_for(conn, order_id, own_use, user, true, true)
}

/// Posts only the work actually done: on cancellation, the cutter is owed only if the
/// cloth reached them, and the karigar only if it reached stitching. Work not done is
/// recorded as zero so nobody is owed for it.
fn post_worker_costs_for(conn: &Connection, order_id: i64, own_use: bool, user: &User, cutter_done: bool, tailor_done: bool) -> StoreResult<()> {
    if !cutter_done {
        conn.execute("UPDATE tailoring_jobs SET cutter_cost = 0 WHERE order_id = ?1 AND worker_cost_posted = 0", [order_id])?;
    }
    if !tailor_done {
        conn.execute("UPDATE tailoring_jobs SET tailor_cost = 0 WHERE order_id = ?1 AND worker_cost_posted = 0", [order_id])?;
    }
    let jobs: Vec<(i64, i64, i64, String)> = {
        let mut st = conn.prepare("SELECT id, cutter_cost * pieces, tailor_cost * pieces, job_type FROM tailoring_jobs WHERE order_id = ?1 AND worker_cost_posted = 0")?;
        st.query_map([order_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?
    };
    let total: Paise = jobs.iter().map(|(_, c, t, _)| Paise(c + t)).sum();
    for (id, ..) in &jobs {
        conn.execute("UPDATE tailoring_jobs SET worker_cost_posted = 1 WHERE id = ?1", [id])?;
    }
    if total.0 > 0 {
        let number: String = conn.query_row("SELECT number FROM tailoring_orders WHERE id = ?1", [order_id], |r| r.get(0))?;
        let memo = format!("Cutting and stitching for {number}");
        let mut j = Journal::new();
        j.debit(if own_use { acct::OWNER_DRAWINGS } else { acct::STITCHING_COST }, total, &memo);
        j.credit(acct::WORKER_PAYABLES, total, &memo);
        post_journal_in(conn, TAILORING_BOOK, today(), "tailoring_cost", order_id, &memo, Some(user.id), &j)?;
    }
    Ok(())
}

fn record_advance(conn: &Connection, order_id: i64, customer_id: Option<i64>, number: &str, payments: &[(PaymentMode, Paise)], upi_id: Option<i64>, user: &User) -> StoreResult<Paise> {
    let mut sum = Paise::ZERO;
    let memo = format!("Advance for {number}");
    let mut j = Journal::new();
    for (mode, amount) in payments.iter().filter(|(_, a)| a.0 > 0) {
        let (account, upi, book_account) = crate::tailoring_money::money_in(conn, *mode, upi_id, *amount, today(), "tailoring_advance", order_id, &memo, user.id)?;
        crate::bank::record_payment(
            conn,
            &crate::bank::Pay {
                incoming: true,
                party_type: if customer_id.is_some() { "customer" } else { "none" },
                party_id: customer_id,
                mode: *mode,
                account: &account,
                upi_id: upi,
                amount: *amount,
                date: today(),
                doc_type: "tailoring_advance",
                doc_id: order_id,
                note: &memo,
                user_id: user.id,
                utr: "",
            },
        )?;
        j.debit(book_account, *amount, &memo);
        sum += *amount;
    }
    if sum.0 > 0 {
        j.credit(acct::CUSTOMER_ADVANCES, sum, &memo);
        post_journal_in(conn, TAILORING_BOOK, today(), "tailoring_advance", order_id, &memo, Some(user.id), &j)?;
        conn.execute("UPDATE tailoring_orders SET advance = advance + ?1 WHERE id = ?2", (sum.0, order_id))?;
    }
    Ok(sum)
}

/// Whether two names of a job or a measurement are the same one, whatever their capitals: an
/// upgrade wrote "Pant / trouser" as "Pant / Trouser", and what was measured for it stayed
/// under the old spelling.
pub fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Carries customers' saved measurements over to a job's new name and its measurements' new
/// names. A saved measurement whose old name is now another one's gives way to it.
fn rename_measurements(conn: &Connection, was: &str, name: &str, fields: &[JobField]) -> StoreResult<()> {
    let renamed: Vec<&JobField> = fields.iter().filter(|f| !f.was.is_empty() && f.was != f.name).collect();
    if was == name && renamed.is_empty() {
        return Ok(());
    }
    let rows: Vec<(i64, String)> = {
        let mut st = conn.prepare("SELECT id, measurements FROM customer_measurements WHERE lower(job_type) = lower(?1)")?;
        st.query_map([was], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    for (id, json) in rows {
        let taken: Vec<(String, String)> = serde_json::from_str(&json)?;
        let now: Vec<(String, String)> = taken
            .into_iter()
            .filter_map(|(n, v)| match renamed.iter().find(|f| same_name(&f.was, &n)) {
                Some(f) => Some((f.name.clone(), v)),
                None if renamed.iter().any(|f| same_name(&f.name, &n)) => None,
                None => Some((n, v)),
            })
            .collect();
        conn.execute("UPDATE customer_measurements SET job_type = ?1, measurements = ?2 WHERE id = ?3", params![name, serde_json::to_string(&now)?, id])?;
    }
    Ok(())
}

impl Store {
    pub fn job_types(&self) -> StoreResult<Vec<JobType>> {
        let mut st = self.conn().prepare("SELECT id, name, default_charge, measurement_fields FROM job_types WHERE active = 1 ORDER BY sort, name")?;
        let rows = st.query_map([], |r| {
            let fields: String = r.get(3)?;
            Ok(JobType {
                id: r.get(0)?,
                name: r.get(1)?,
                default_charge: Paise(r.get(2)?),
                fields: fields.split(',').map(|f| f.trim().to_string()).filter(|f| !f.is_empty()).collect(),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Adds a job type, or changes one: what the owner stitches, its usual charge, and what
    /// is measured for it. Measurements already taken follow a new name of the job or of a
    /// measurement, so they still fill in on the customer's next order. Orders already
    /// booked keep the words they were booked with.
    pub fn save_job_type(&mut self, owner: &User, id: Option<i64>, name: &str, charge: Paise, fields: &[JobField]) -> StoreResult<i64> {
        require_owner(owner)?;
        let name = retail_domain::casing::proper(&required(name, "job's name")?);
        if charge.is_negative() {
            return invalid("The usual charge cannot be negative");
        }
        let fields: Vec<JobField> = fields
            .iter()
            .map(|f| JobField { was: f.was.clone(), name: retail_domain::casing::proper(&f.name.replace(',', " ")) })
            .filter(|f| !f.name.is_empty())
            .collect();
        for (i, f) in fields.iter().enumerate() {
            if fields[..i].iter().any(|g| same_name(&g.name, &f.name)) {
                return invalid(format!("{} is there twice", f.name));
            }
        }
        let names = fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(",");
        self.tx(|tx| {
            let taken: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM job_types WHERE lower(name) = lower(?1) AND id != ?2)", params![name, id.unwrap_or(0)], |r| r.get(0))?;
            if taken {
                return invalid(format!("{name} is already on the list"));
            }
            let jid = match id {
                Some(jid) => {
                    let was: String = tx
                        .query_row("SELECT name FROM job_types WHERE id = ?1", [jid], |r| r.get(0))
                        .optional()?
                        .ok_or_else(|| StoreError::NotFound("Job".into()))?;
                    tx.execute("UPDATE job_types SET name = ?1, default_charge = ?2, measurement_fields = ?3 WHERE id = ?4", params![name, charge.0, names, jid])?;
                    rename_measurements(tx, &was, &name, &fields)?;
                    jid
                }
                None => {
                    tx.execute(
                        "INSERT INTO job_types(name, default_charge, measurement_fields, sort) VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(sort), 0) + 1 FROM job_types))",
                        params![name, charge.0, names],
                    )?;
                    tx.last_insert_rowid()
                }
            };
            audit(tx, Some(owner.id), "job_type.save", "job_type", Some(jid), &name)?;
            Ok(jid)
        })
    }

    /// Takes a job type off the list. Orders booked with it, and what was measured for it,
    /// stay as they are.
    pub fn remove_job_type(&mut self, owner: &User, id: i64) -> StoreResult<()> {
        require_owner(owner)?;
        self.tx(|tx| {
            let name: String = tx
                .query_row("SELECT name FROM job_types WHERE id = ?1", [id], |r| r.get(0))
                .optional()?
                .ok_or_else(|| StoreError::NotFound("Job".into()))?;
            if tx.query_row("SELECT COUNT(*) FROM job_types WHERE active = 1", [], |r| r.get::<_, i64>(0))? <= 1 {
                return invalid("Keep at least one job to stitch");
            }
            tx.execute("DELETE FROM job_types WHERE id = ?1", [id])?;
            audit(tx, Some(owner.id), "job_type.remove", "job_type", Some(id), &name)
        })
    }

    /// Moves a job type one place up or down the list a new order chooses from.
    pub fn move_job_type(&mut self, owner: &User, id: i64, up: bool) -> StoreResult<()> {
        require_owner(owner)?;
        let mut ids: Vec<i64> = self.job_types()?.iter().map(|j| j.id).collect();
        let Some(at) = ids.iter().position(|j| *j == id) else { return Err(StoreError::NotFound("Job".into())) };
        let to = if up { at.checked_sub(1) } else { Some(at + 1).filter(|t| *t < ids.len()) };
        let Some(to) = to else { return Ok(()) };
        ids.swap(at, to);
        self.tx(|tx| {
            for (i, j) in ids.iter().enumerate() {
                tx.execute("UPDATE job_types SET sort = ?1 WHERE id = ?2", params![i as i64, j])?;
            }
            Ok(())
        })
    }

    /// The customer's most recent measurements for a job type, to pre-fill a new order.
    pub fn last_measurements(&self, customer_id: i64, job_type: &str) -> StoreResult<Option<(String, Vec<(String, String)>)>> {
        let row: Option<(String, String)> = self
            .conn()
            .query_row(
                "SELECT taken_on, measurements FROM customer_measurements WHERE customer_id = ?1 AND lower(job_type) = lower(?2) ORDER BY taken_on DESC, id DESC LIMIT 1",
                params![customer_id, job_type],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match row {
            Some((taken, json)) => Ok(Some((taken, serde_json::from_str(&json)?))),
            None => Ok(None),
        }
    }

    pub fn create_tailoring_order(&mut self, user: &User, input: &TailoringOrderInput) -> StoreResult<(i64, String)> {
        crate::people::require_allowed(self.conn(), user, crate::people::Allow::Stitching)?;
        if input.jobs.is_empty() {
            return invalid("Add at least one stitching job");
        }
        if input.own_use {
            require_owner(user)?;
        }
        let day = today();
        let due = input.due_on.ok_or_else(|| StoreError::Invalid("Choose the date you promised the customer".into()))?;
        if due < day {
            return invalid("The promised date is in the past");
        }
        if let Some(t) = input.trial_on {
            if t < day || t > due {
                return invalid("The trial date must be between today and the promised date");
            }
        }
        for (i, j) in input.jobs.iter().enumerate() {
            if j.job_type.trim().is_empty() {
                return invalid(format!("Job {}: choose what to stitch", i + 1));
            }
            if j.charge.is_negative() {
                return invalid(format!("Job {}: the charge cannot be negative", i + 1));
            }
            if !(0..=99).contains(&j.pieces) {
                return invalid(format!("Job {}: pieces must be from 1 to 99", i + 1));
            }
            if !matches!(j.fabric_source.as_str(), "customer" | "shop") {
                return invalid(format!("Job {}: say whose cloth it is", i + 1));
            }
        }
        let phone = normalize_phone(&input.customer.phone);
        let name = retail_domain::casing::proper(&input.customer.name);
        if !input.own_use && input.customer.id.is_none() && (name.is_empty() || phone.len() != 10) {
            return invalid("Enter the customer's name and 10-digit mobile number");
        }
        let total: Paise = if input.own_use { Paise::ZERO } else { input.jobs.iter().map(|j| j.line_charge()).sum() };
        let advance: Paise = input.advance.iter().map(|(_, a)| *a).sum();
        if input.advance.iter().any(|(_, a)| a.is_negative()) || advance > total {
            return invalid("The advance cannot be more than the total charge");
        }
        self.tx(|tx| {
            let customer_id = match input.customer.id {
                Some(id) => Some(id),
                None if phone.len() == 10 => {
                    let existing: Option<i64> = tx.query_row("SELECT id FROM customers WHERE phone = ?1", [&phone], |r| r.get(0)).optional()?;
                    match existing {
                        Some(id) => Some(id),
                        None => {
                            tx.execute("INSERT INTO customers(name, phone, created_at) VALUES (?1, ?2, ?3)", params![name, phone, now_string()])?;
                            Some(tx.last_insert_rowid())
                        }
                    }
                }
                None => None,
            };
            let (display_name, phone) = if let Some(id) = customer_id {
                tx.query_row("SELECT name, COALESCE(phone, '') FROM customers WHERE id = ?1", [id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            } else if name.is_empty() {
                ("Own use".to_string(), phone.clone())
            } else {
                (name.clone(), phone.clone())
            };
            let (number, _) = next_number(tx, "tailoring", "TO", day)?;
            tx.execute(
                "INSERT INTO tailoring_orders(number, customer_id, customer_name, customer_phone, status, own_use, booked_on, trial_on, due_on, total, notes, created_at, created_by)
                 VALUES (?1, ?2, ?3, ?4, 'booked', ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![number, customer_id, display_name, phone, input.own_use, fmt_date(day), input.trial_on.map(fmt_date), fmt_date(due), total.0, input.notes.trim(), now_string(), user.id],
            )?;
            let order_id = tx.last_insert_rowid();
            for (i, j) in input.jobs.iter().enumerate() {
                let m = serde_json::to_string(&j.measurements.iter().filter(|(_, v)| !v.trim().is_empty()).cloned().collect::<Vec<_>>())?;
                tx.execute(
                    "INSERT INTO tailoring_jobs(order_id, line_no, job_type, description, fabric_source, measurements, instructions, charge, pieces)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                    params![order_id, i as i64 + 1, j.job_type.trim(), j.description.trim(), j.fabric_source, m, j.instructions.trim(), if input.own_use { 0 } else { j.charge.0 }, j.pieces()],
                )?;
                if let Some(cid) = customer_id {
                    if j.measurements.iter().any(|(_, v)| !v.trim().is_empty()) {
                        tx.execute(
                            "INSERT INTO customer_measurements(customer_id, job_type, measurements, taken_on) VALUES (?1, ?2, ?3, ?4)",
                            params![cid, j.job_type.trim(), m, fmt_date(day)],
                        )?;
                    }
                }
            }
            record_advance(tx, order_id, customer_id, &number, &input.advance, input.upi_id, user)?;
            event(tx, order_id, "booked", "", user)?;
            audit(tx, Some(user.id), "tailoring.create", "tailoring_order", Some(order_id), &number)?;
            Ok((order_id, number))
        })
    }

    pub fn add_tailoring_advance(&mut self, user: &User, order_id: i64, mode: PaymentMode, amount: Paise) -> StoreResult<()> {
        self.add_tailoring_advance_to(user, order_id, mode, amount, None)
    }

    /// [`Store::add_tailoring_advance`] with UPI on the given UPI ID.
    pub fn add_tailoring_advance_to(&mut self, user: &User, order_id: i64, mode: PaymentMode, amount: Paise, upi_id: Option<i64>) -> StoreResult<()> {
        crate::people::require_allowed(self.conn(), user, crate::people::Allow::Stitching)?;
        let o = self.tailoring_order(order_id)?;
        if !o.summary.is_open() {
            return invalid("This order is already closed");
        }
        if amount.0 <= 0 {
            return invalid("Enter the amount received");
        }
        if amount > o.summary.left {
            return invalid(format!("Only {} is left to pay on this order", o.summary.left.format_inr()));
        }
        self.tx(|tx| {
            record_advance(tx, order_id, o.customer_id, &o.summary.number, &[(mode, amount)], upi_id, user)?;
            event(tx, order_id, &o.summary.status, &format!("Advance {}", amount), user)
        })
    }

    /// Records who cuts and who stitches a job, and the agreed cost for one piece (owed
    /// times the job's pieces). No screen asks this since 2026-12-01 (Tailoring module §10):
    /// orders from before then keep what they owe, and the tests make such orders with this.
    pub fn assign_workers(&mut self, user: &User, job_id: i64, cutter: Option<(i64, Paise)>, tailor: Option<(i64, Paise)>) -> StoreResult<()> {
        let posted: bool = self
            .conn()
            .query_row("SELECT worker_cost_posted FROM tailoring_jobs WHERE id = ?1", [job_id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| StoreError::NotFound("Job".into()))?;
        if posted {
            return invalid("The cost for this job is already recorded and cannot change");
        }
        if cutter.is_some_and(|(_, c)| c.is_negative()) || tailor.is_some_and(|(_, c)| c.is_negative()) {
            return invalid("Costs cannot be negative");
        }
        self.tx(|tx| {
            tx.execute(
                "UPDATE tailoring_jobs SET cutter_id = ?1, cutter_cost = ?2, tailor_id = ?3, tailor_cost = ?4 WHERE id = ?5",
                params![cutter.map(|c| c.0), cutter.map(|c| c.1 .0).unwrap_or(0), tailor.map(|t| t.0), tailor.map(|t| t.1 .0).unwrap_or(0), job_id],
            )?;
            audit(tx, Some(user.id), "tailoring.assign", "tailoring_job", Some(job_id), "")
        })
    }

    /// Moves an order along: with cutter → with tailor → trial → ready. Delivery and
    /// cancellation have their own commands.
    pub fn set_tailoring_status(&mut self, user: &User, order_id: i64, status: &str, note: &str) -> StoreResult<()> {
        crate::people::require_allowed(self.conn(), user, crate::people::Allow::Stitching)?;
        if !matches!(status, "booked" | "with_cutter" | "with_tailor" | "trial" | "alteration" | "ready") {
            return invalid("Use Hand over or Cancel for those steps");
        }
        let o = self.tailoring_order(order_id)?;
        if !o.summary.is_open() {
            return invalid("This order is already closed");
        }
        self.tx(|tx| {
            tx.execute("UPDATE tailoring_orders SET status = ?1 WHERE id = ?2", (status, order_id))?;
            if status == "ready" {
                post_worker_costs(tx, order_id, o.summary.own_use, user)?;
            }
            event(tx, order_id, status, note.trim(), user)?;
            audit(tx, Some(user.id), "tailoring.status", "tailoring_order", Some(order_id), status)
        })
    }

    /// Hands the finished piece over: makes the stitching bill (advance applied), takes the
    /// balance, posts worker costs, and closes the order — one transaction.
    pub fn deliver_tailoring_order(&mut self, user: &User, order_id: i64, payments: &[(PaymentMode, Paise)], client_key: &str) -> StoreResult<Option<FinalizedSale>> {
        self.deliver_tailoring_order_to(user, order_id, payments, client_key, None)
    }

    /// [`Store::deliver_tailoring_order`] with UPI on the given UPI ID.
    pub fn deliver_tailoring_order_to(&mut self, user: &User, order_id: i64, payments: &[(PaymentMode, Paise)], client_key: &str, upi_id: Option<i64>) -> StoreResult<Option<FinalizedSale>> {
        crate::people::require_allowed(self.conn(), user, crate::people::Allow::Stitching)?;
        let o = self.tailoring_order(order_id)?;
        if !o.summary.is_open() {
            return invalid("This order is already closed");
        }
        if o.summary.own_use {
            self.tx(|tx| {
                post_worker_costs(tx, order_id, true, user)?;
                tx.execute("UPDATE tailoring_orders SET status = 'delivered', delivered_on = ?1 WHERE id = ?2", (fmt_date(today()), order_id))?;
                event(tx, order_id, "delivered", "", user)?;
                audit(tx, Some(user.id), "tailoring.deliver", "tailoring_order", Some(order_id), "own use")
            })?;
            return Ok(None);
        }
        let cart = Cart {
            lines: o
                .jobs
                .iter()
                .filter(|j| j.charge.0 > 0)
                .map(|j| CartLine {
                    variant_id: None,
                    description: if j.description.is_empty() { format!("{} stitching", j.job_type) } else { format!("{} stitching – {}", j.job_type, j.description) },
                    hsn: SERVICE_HSN.into(),
                    is_service: true,
                    unit_price: j.charge.0,
                    qty: Qty::units(j.pieces).0,
                    discount: CartDiscount::None,
                    rate_override_bps: None,
                })
                .collect(),
            bill_discount: 0,
            discount_reason: String::new(),
            customer: Some(CartCustomer { id: o.customer_id, name: o.summary.customer_name.clone(), phone: o.summary.customer_phone.clone(), ..Default::default() }),
            credits: Vec::new(),
        };
        if cart.lines.is_empty() {
            // Free work (e.g. alteration given with a purchase): no bill; the cutter and
            // karigar are still owed, as a shop expense.
            if o.summary.advance.0 > 0 {
                return invalid("This order has an advance but no charge. Cancel it to refund the advance");
            }
            self.tx(|tx| {
                post_worker_costs(tx, order_id, false, user)?;
                tx.execute("UPDATE tailoring_orders SET status = 'delivered', delivered_on = ?1 WHERE id = ?2", (fmt_date(today()), order_id))?;
                event(tx, order_id, "delivered", "Free of charge", user)?;
                audit(tx, Some(user.id), "tailoring.deliver", "tailoring_order", Some(order_id), "free")
            })?;
            return Ok(None);
        }
        let co = Checkout { upi_id, upi_waiting: retail_domain::Paise::ZERO,
            payments: payments.to_vec(),
            client_key: client_key.to_string(),
            stock_override: None,
            tailoring_order_id: Some(order_id),
            advance_applied: o.summary.advance,
        };
        let prepared = prepare_sale(self.conn(), &cart, &co, self.is_counter_only(), None)?;
        self.tx(|tx| {
            let sale = write_sale(tx, user, &cart, &co, &prepared)?;
            post_worker_costs(tx, order_id, false, user)?;
            tx.execute(
                "UPDATE tailoring_orders SET status = 'delivered', delivered_on = ?1, invoice_id = ?2 WHERE id = ?3",
                params![fmt_date(today()), sale.invoice_id, order_id],
            )?;
            event(tx, order_id, "delivered", &sale.number, user)?;
            audit(tx, Some(user.id), "tailoring.deliver", "tailoring_order", Some(order_id), &sale.number)?;
            Ok(Some(sale))
        })
    }

    /// Cancels an open order; any advance is refunded through `refund_mode`.
    pub fn cancel_tailoring_order(&mut self, owner: &User, order_id: i64, reason: &str, refund_mode: PaymentMode) -> StoreResult<()> {
        require_owner(owner)?;
        let reason = required(reason, "reason for cancelling")?;
        let o = self.tailoring_order(order_id)?;
        if !o.summary.is_open() {
            return invalid("This order is already closed");
        }
        self.tx(|tx| {
            if o.summary.advance.0 > 0 {
                let memo = format!("Advance refunded for {}", o.summary.number);
                let (account, upi, book_account) =
                    crate::tailoring_money::money_out(tx, refund_mode, o.summary.advance, today(), "tailoring_refund", order_id, &memo, owner.id, true)?;
                crate::bank::record_payment(
                    tx,
                    &crate::bank::Pay {
                        incoming: false,
                        party_type: if o.customer_id.is_some() { "customer" } else { "none" },
                        party_id: o.customer_id,
                        mode: refund_mode,
                        account: &account,
                        upi_id: upi,
                        amount: o.summary.advance,
                        date: today(),
                        doc_type: "tailoring_refund",
                        doc_id: order_id,
                        note: &memo,
                        user_id: owner.id,
                        utr: "",
                    },
                )?;
                let mut j = Journal::new();
                j.debit(acct::CUSTOMER_ADVANCES, o.summary.advance, &memo).credit(book_account, o.summary.advance, &memo);
                post_journal_in(tx, TAILORING_BOOK, today(), "tailoring_refund", order_id, &memo, Some(owner.id), &j)?;
                tx.execute("UPDATE tailoring_orders SET advance = 0 WHERE id = ?1", [order_id])?;
            }
            // Work already done by the cutter/tailor is still owed to them; work not
            // started is not.
            let st = o.summary.status.as_str();
            let cut = matches!(st, "with_cutter" | "with_tailor" | "trial" | "alteration" | "ready");
            let stitched = matches!(st, "with_tailor" | "trial" | "alteration" | "ready");
            post_worker_costs_for(tx, order_id, o.summary.own_use, owner, cut, stitched)?;
            tx.execute("UPDATE tailoring_orders SET status = 'cancelled' WHERE id = ?1", [order_id])?;
            event(tx, order_id, "cancelled", &reason, owner)?;
            audit(tx, Some(owner.id), "tailoring.cancel", "tailoring_order", Some(order_id), &reason)
        })
    }

    /// One list of orders, found by name, mobile, order number or stitching bill number (or
    /// its scanned barcode), and kept to the list's own day from the first of `days` to the last.
    pub fn tailoring_orders(&self, list: OrderList, days: Option<(Date, Date)>, search: &str) -> StoreResult<Vec<OrderSummary>> {
        let typed = format!("%{}%", search.trim().to_lowercase());
        // A bill's barcode (`26270001`) is found too; ten digits can also be a mobile.
        let scanned = match retail_domain::numbering::bill_number_end(search) {
            Some(end) => format!("% tl{}", end.to_lowercase()),
            None => typed.clone(),
        };
        let left = left_to_pay();
        let (cond, order) = match list {
            OrderList::ToStitch => ("o.status NOT IN ('delivered', 'cancelled', 'ready')".to_string(), "o.due_on, o.id".to_string()),
            OrderList::Ready => ("o.status = 'ready'".into(), "o.due_on, o.id".into()),
            OrderList::Owed => (format!("o.status = 'delivered' AND {left} > 0"), "o.delivered_on, o.id".into()),
            OrderList::HandedOver => ("o.status = 'delivered'".into(), "o.delivered_on DESC, o.id DESC".into()),
            OrderList::All => ("1 = 1".into(), "o.booked_on DESC, o.id DESC".into()),
        };
        let sql = format!(
            "{} WHERE {cond} AND (?3 IS NULL OR {day} >= ?3) AND (?4 IS NULL OR {day} <= ?4)
               AND (lower({text}) LIKE ?1 OR lower({text}) LIKE ?2)
             ORDER BY {order} LIMIT 500",
            order_select(),
            day = list.day(),
            text = "o.number || ' ' || o.customer_name || ' ' || o.customer_phone || COALESCE((SELECT ' ' || i.number FROM sales_invoices i WHERE i.id = o.invoice_id), '')",
        );
        let mut st = self.conn().prepare(&sql)?;
        let rows = st.query_map(params![typed, scanned, days.map(|d| fmt_date(d.0)), days.map(|d| fmt_date(d.1))], map_summary)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// How many orders wait in each list.
    pub fn tailoring_counts(&self) -> StoreResult<OrderCounts> {
        let sql = format!(
            "SELECT COALESCE(SUM(o.status NOT IN ('delivered', 'cancelled', 'ready')), 0),
                    COALESCE(SUM(o.status = 'ready'), 0),
                    COALESCE(SUM(o.status = 'delivered' AND {} > 0), 0)
             FROM tailoring_orders o",
            left_to_pay()
        );
        Ok(self.conn().query_row(&sql, [], |r| Ok(OrderCounts { to_stitch: r.get(0)?, ready: r.get(1)?, owed: r.get(2)? }))?)
    }

    /// One customer's stitching orders, open ones first.
    pub fn customer_tailoring_orders(&self, customer_id: i64) -> StoreResult<Vec<OrderSummary>> {
        let sql = format!("{} WHERE o.customer_id = ?1 ORDER BY CASE WHEN o.status IN ('delivered', 'cancelled') THEN 1 ELSE 0 END, o.due_on DESC, o.id DESC LIMIT 200", order_select());
        let mut st = self.conn().prepare(&sql)?;
        let rows = st.query_map([customer_id], map_summary)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn tailoring_order(&self, id: i64) -> StoreResult<OrderDetail> {
        let summary = self
            .conn()
            .query_row(&format!("{} WHERE o.id = ?1", order_select()), [id], map_summary)
            .optional()?
            .ok_or_else(|| StoreError::NotFound("Tailoring order".into()))?;
        let (customer_id, notes, invoice_id): (Option<i64>, String, Option<i64>) =
            self.conn().query_row("SELECT customer_id, notes, invoice_id FROM tailoring_orders WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let mut st = self.conn().prepare(
            "SELECT j.id, j.job_type, j.description, j.fabric_source, j.measurements, j.instructions, j.charge,
                    j.cutter_id, (SELECT name FROM workers WHERE id = j.cutter_id), j.cutter_cost,
                    j.tailor_id, (SELECT name FROM workers WHERE id = j.tailor_id), j.tailor_cost, j.worker_cost_posted, j.pieces
             FROM tailoring_jobs j WHERE j.order_id = ?1 ORDER BY j.line_no",
        )?;
        let raw: Vec<(i64, String, String, String, String, String, i64, Option<i64>, Option<String>, i64, Option<i64>, Option<String>, i64, bool, i64)> = st
            .query_map([id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?, r.get(12)?, r.get(13)?, r.get(14)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut jobs = Vec::with_capacity(raw.len());
        for (jid, jt, desc, src, m, ins, charge, cid, cname, ccost, tid, tname, tcost, posted, pieces) in raw {
            jobs.push(JobDetail {
                id: jid,
                job_type: jt,
                description: desc,
                fabric_source: src,
                measurements: serde_json::from_str(&m)?,
                instructions: ins,
                charge: Paise(charge),
                pieces,
                cutter: cid.zip(cname),
                cutter_cost: Paise(ccost),
                tailor: tid.zip(tname),
                tailor_cost: Paise(tcost),
                cost_posted: posted,
            });
        }
        let mut st = self.conn().prepare("SELECT status, note, at FROM tailoring_events WHERE order_id = ?1 ORDER BY id")?;
        let events = st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
        Ok(OrderDetail { summary, customer_id, notes, jobs, events, invoice_id })
    }

    pub fn update_due_date(&mut self, user: &User, order_id: i64, due: Date) -> StoreResult<()> {
        crate::people::require_allowed(self.conn(), user, crate::people::Allow::Stitching)?;
        if due < today() {
            return invalid("The new date is in the past");
        }
        self.tx(|tx| {
            tx.execute("UPDATE tailoring_orders SET due_on = ?1 WHERE id = ?2 AND status NOT IN ('delivered', 'cancelled')", (fmt_date(due), order_id))?;
            let status: String = tx.query_row("SELECT status FROM tailoring_orders WHERE id = ?1", [order_id], |r| r.get(0))?;
            event(tx, order_id, &status, &format!("Promised date changed to {}", crate::clock::display_date(due)), user)
        })
    }
}

pub fn parse_optional_date(s: &str) -> StoreResult<Option<Date>> {
    if s.trim().is_empty() { Ok(None) } else { parse_date(s).map(Some) }
}
