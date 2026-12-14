//! Tailoring and stitching orders (the Tailoring module of the product docs).
//!
//! The owner measures; an outside cutter cuts; an outside karigar stitches. The app tracks
//! who has each customer's cloth, advances and balances, and what the shop owes workers.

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
    ("ready", "Ready to hand over"),
    ("delivered", "Delivered"),
    ("cancelled", "Cancelled"),
];

pub fn status_label(s: &str) -> &'static str {
    STATUSES.iter().find(|(k, _)| *k == s).map(|(_, l)| *l).unwrap_or("Unknown")
}

/// What an order says it is: booked, ready, delivered, or cancelled. The steps between
/// (with the cutter, with the tailor, trial, alteration) are no longer used (the user,
/// 2026-12-01: only Ready, which can be undone); an older order still in one is booked. Its
/// history keeps the steps it went through.
pub fn order_status_label(s: &str) -> &'static str {
    match s {
        "ready" | "delivered" | "cancelled" => status_label(s),
        _ => "Booked",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobType {
    pub id: i64,
    pub name: String,
    pub default_charge: Paise,
    pub fields: Vec<String>,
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
    pub total: Paise,
    pub advance: Paise,
    pub jobs: String,
}

impl OrderSummary {
    pub fn balance(&self) -> Paise {
        self.total - self.advance
    }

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderFilter {
    Open,
    DueToday,
    Overdue,
    Ready,
    All,
}

const ORDER_SELECT: &str = "
    SELECT o.id, o.number, o.customer_name, o.customer_phone, o.status, o.own_use, o.booked_on, o.due_on, COALESCE(o.trial_on, ''),
           o.total, o.advance, COALESCE((SELECT group_concat(CASE WHEN j.pieces > 1 THEN j.pieces || ' × ' || j.job_type ELSE j.job_type END, ', ') FROM tailoring_jobs j WHERE j.order_id = o.id), '')
    FROM tailoring_orders o";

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
        total: Paise(r.get(9)?),
        advance: Paise(r.get(10)?),
        jobs: r.get(11)?,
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

    /// Adds or edits a job type ("any stitching job": the list is the owner's).
    pub fn save_job_type(&mut self, owner: &User, id: Option<i64>, name: &str, charge: Paise, fields: &[String]) -> StoreResult<i64> {
        require_owner(owner)?;
        let name = retail_domain::casing::proper(&required(name, "job name")?);
        let fields = fields.iter().map(|f| f.trim().replace(',', " ")).filter(|f| !f.is_empty()).collect::<Vec<_>>().join(",");
        self.tx(|tx| {
            let jid = match id {
                Some(jid) => {
                    tx.execute("UPDATE job_types SET name = ?1, default_charge = ?2, measurement_fields = ?3 WHERE id = ?4", params![name, charge.0, fields, jid])?;
                    jid
                }
                None => {
                    tx.execute(
                        "INSERT INTO job_types(name, default_charge, measurement_fields, sort) VALUES (?1, ?2, ?3, (SELECT COALESCE(MAX(sort), 0) + 1 FROM job_types))",
                        params![name, charge.0, fields],
                    )?;
                    tx.last_insert_rowid()
                }
            };
            audit(tx, Some(owner.id), "job_type.save", "job_type", Some(jid), &name)?;
            Ok(jid)
        })
    }

    /// The customer's most recent measurements for a job type, to pre-fill a new order.
    pub fn last_measurements(&self, customer_id: i64, job_type: &str) -> StoreResult<Option<(String, Vec<(String, String)>)>> {
        let row: Option<(String, String)> = self
            .conn()
            .query_row(
                "SELECT taken_on, measurements FROM customer_measurements WHERE customer_id = ?1 AND job_type = ?2 ORDER BY taken_on DESC, id DESC LIMIT 1",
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
        if amount.0 <= 0 || amount > o.summary.balance() {
            return invalid(format!("The balance on this order is {}", o.summary.balance()));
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

    pub fn tailoring_orders(&self, filter: OrderFilter, search: &str) -> StoreResult<Vec<OrderSummary>> {
        let today = fmt_date(today());
        let like = format!("%{}%", search.trim().to_lowercase());
        let cond = match filter {
            OrderFilter::Open => "o.status NOT IN ('delivered', 'cancelled')",
            OrderFilter::DueToday => "o.status NOT IN ('delivered', 'cancelled') AND o.due_on = ?2",
            // A ready order past its date is not late: it waits in Ready to hand over.
            OrderFilter::Overdue => "o.status NOT IN ('delivered', 'cancelled', 'ready') AND o.due_on < ?2",
            OrderFilter::Ready => "o.status = 'ready'",
            OrderFilter::All => "1 = 1",
        };
        // Open orders first, soonest due first; then the finished ones, newest first
        // (2026-11-28: oldest first, so past 500 orders All left out the newest finished ones).
        let sql = format!(
            "{ORDER_SELECT} WHERE {cond} AND lower(o.number || ' ' || o.customer_name || ' ' || o.customer_phone) LIKE ?1 AND (?2 = ?2)
             ORDER BY CASE WHEN o.status IN ('delivered', 'cancelled') THEN 1 ELSE 0 END,
                      CASE WHEN o.status IN ('delivered', 'cancelled') THEN '' ELSE o.due_on END,
                      CASE WHEN o.status IN ('delivered', 'cancelled') THEN o.due_on END DESC,
                      CASE WHEN o.status IN ('delivered', 'cancelled') THEN -o.id ELSE o.id END
             LIMIT 500"
        );
        let mut st = self.conn().prepare(&sql)?;
        let rows = st.query_map(params![like, today], map_summary)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// One customer's stitching orders, open ones first.
    pub fn customer_tailoring_orders(&self, customer_id: i64) -> StoreResult<Vec<OrderSummary>> {
        let sql = format!("{ORDER_SELECT} WHERE o.customer_id = ?1 ORDER BY CASE WHEN o.status IN ('delivered', 'cancelled') THEN 1 ELSE 0 END, o.due_on DESC, o.id DESC LIMIT 200");
        let mut st = self.conn().prepare(&sql)?;
        let rows = st.query_map([customer_id], map_summary)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn tailoring_order(&self, id: i64) -> StoreResult<OrderDetail> {
        let summary = self
            .conn()
            .query_row(&format!("{ORDER_SELECT} WHERE o.id = ?1"), [id], map_summary)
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
