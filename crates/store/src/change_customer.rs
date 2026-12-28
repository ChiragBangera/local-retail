//! Who a bill or a stitching order is for, put right after it was made (PRD: the owner, or
//! their PIN). A name or mobile typed wrong is corrected; a bill made for the wrong person
//! goes to the right one, or to a walk-in, with everything that hangs on it: its earlier
//! versions, what was paid and is left to pay on it, its returns and their credit, and for
//! stitching the advance and what was measured.
//!
//! No amount, no stock and no journal entry changes: what customers owe in all is one account,
//! and only whose part it is moves. What the old customer paid on their account, not on this
//! bill, cannot be split between two people, so a bill it already cleared a part of stays.

use retail_domain::Paise;
use retail_domain::casing::proper;
use retail_domain::gst::{GstScheme, SupplyKind};
use rusqlite::{Connection, OptionalExtension, Transaction, params};

use crate::clock::now_string;
use crate::credit::OverLimit;
use crate::parties::{normalize_phone, rename_customer};
use crate::posting::{audit, required};
use crate::purchase::supply_to_str;
use crate::reports::SET_AGAINST_DUES;
use crate::sales::{Cart, CartCustomer};
use crate::setup::{User, require_owner, state_name};
use crate::{Store, StoreError, StoreResult, invalid};

const WALK_IN: &str = "Walk-in customer";

/// What the customer is changed on. A stitching bill and its order always change together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Doc {
    Bill(i64),
    Order(i64),
}

#[derive(Debug, Clone)]
pub enum WhoFix {
    /// The same person, their name or mobile typed wrong: their record is corrected too.
    Correct { name: String, phone: String },
    /// Someone else: a saved customer by id or mobile, or a new one with a name and mobile.
    Other(CartCustomer),
    /// Nobody by name. Shop bills with nothing left to pay only.
    WalkIn,
}

/// Who a bill or order is for now, what goes with it, and what stops a change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomerCheck {
    pub number: String,
    /// Their name and mobile as saved now; both empty for a walk-in.
    pub name: String,
    pub phone: String,
    /// A stitching order or its bill.
    pub stitching: bool,
    /// Left to pay on the bill, which goes with it.
    pub left: Paise,
    /// The advance on an order not handed over yet, which goes with it.
    pub advance: Paise,
    /// Why nothing about its customer can change, in plain words.
    pub blocked: Option<String>,
    /// Why it cannot go to someone else, though the name can still be corrected.
    pub move_blocked: Option<String>,
}

/// One change of customer, for the bill's history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomerFix {
    pub at: String,
    pub who: String,
    pub from: String,
    pub to: String,
}

struct Bill {
    id: i64,
    due: Paise,
    supply: String,
    gst: i64,
    gstin: String,
    state: String,
    /// Among the shop's dues: every shop bill, and stitching bills from before tailoring had
    /// its own book.
    shop_dues: bool,
}

struct Target {
    order: Option<i64>,
    bill: Option<Bill>,
    number: String,
    customer_id: Option<i64>,
    /// As printed on it.
    printed: (String, String),
    /// As saved now, or as printed when it is on no saved customer.
    now: Person,
    blocked: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Person {
    pub(crate) id: Option<i64>,
    pub(crate) name: String,
    phone: String,
    gstin: String,
    state: String,
    removed: bool,
}

impl Person {
    fn words(&self) -> String {
        if self.name.is_empty() { "Walk-in".into() } else { format!("{} {}", self.name, self.phone).trim().to_string() }
    }
}

fn person(conn: &Connection, id: i64) -> StoreResult<Person> {
    conn.query_row("SELECT name, COALESCE(phone, ''), gstin, state_code, removed_at IS NOT NULL FROM customers WHERE id = ?1", [id], |r| {
        Ok(Person { id: Some(id), name: r.get(0)?, phone: r.get(1)?, gstin: r.get(2)?, state: r.get(3)?, removed: r.get(4)? })
    })
    .optional()?
    .ok_or_else(|| StoreError::NotFound("Customer".into()))
}

fn holder_of(conn: &Connection, phone: &str) -> StoreResult<Option<i64>> {
    Ok(conn.query_row("SELECT id FROM customers WHERE phone = ?1", [phone], |r| r.get(0)).optional()?)
}

fn target(conn: &Connection, doc: Doc) -> StoreResult<Target> {
    let (order, bill_id) = match doc {
        Doc::Bill(id) => {
            let order: Option<i64> = conn.query_row("SELECT tailoring_order_id FROM sales_invoices WHERE id = ?1", [id], |r| r.get(0)).optional()?.ok_or_else(|| StoreError::NotFound("Bill".into()))?;
            (order, Some(id))
        }
        Doc::Order(id) => {
            let bill: Option<i64> = conn.query_row("SELECT invoice_id FROM tailoring_orders WHERE id = ?1", [id], |r| r.get(0)).optional()?.ok_or_else(|| StoreError::NotFound("Tailoring order".into()))?;
            (Some(id), bill)
        }
    };
    let mut t = Target { order, bill: None, number: String::new(), customer_id: None, printed: Default::default(), now: Person::default(), blocked: None };
    if let Some(id) = bill_id {
        let (status, old_version): (String, bool);
        (t.number, t.customer_id, t.printed, status, old_version, t.bill) = conn.query_row(
            "SELECT number, customer_id, customer_name, customer_phone, status, edited_into IS NOT NULL, due, supply, cgst + sgst + igst, customer_gstin, customer_state, tailoring_book = 0
             FROM sales_invoices WHERE id = ?1",
            [id],
            |r| {
                let bill = Bill { id, due: Paise(r.get(6)?), supply: r.get(7)?, gst: r.get(8)?, gstin: r.get(9)?, state: r.get(10)?, shop_dues: r.get(11)? };
                Ok((r.get(0)?, r.get(1)?, (r.get(2)?, r.get(3)?), r.get(4)?, r.get(5)?, Some(bill)))
            },
        )?;
        if old_version {
            t.blocked = Some("This is an old version of an edited bill. Change the customer on the bill itself".into());
        } else if status != "final" {
            t.blocked = Some("This bill is cancelled, so its customer stays as it is".into());
        }
    }
    if let Some(id) = order {
        let (status, own_use): (String, bool);
        (t.number, t.customer_id, t.printed, status, own_use) = conn.query_row(
            "SELECT number, customer_id, customer_name, customer_phone, status, own_use FROM tailoring_orders WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, (r.get(2)?, r.get(3)?), r.get(4)?, r.get(5)?)),
        )?;
        if own_use {
            t.blocked = Some("This order is for own use, so it has no customer".into());
        } else if status == "cancelled" {
            t.blocked = Some("This order is cancelled, so its customer stays as it is".into());
        }
    }
    t.now = match t.customer_id {
        Some(id) => person(conn, id)?,
        None if t.printed.0 == WALK_IN && t.printed.1.is_empty() => Person::default(),
        None => Person { name: t.printed.0.clone(), phone: t.printed.1.clone(), ..Default::default() },
    };
    if t.now.removed && t.blocked.is_none() {
        t.blocked = Some("This customer asked to be removed, so the name cannot be changed".into());
    }
    Ok(t)
}

/// What goes with a bill or order when it changes hands.
struct Goes {
    /// The bill and its earlier versions, and the returns of all of them, as JSON lists.
    bills: String,
    returns: String,
    /// Exchange credits: made by its returns, or a walk-in's that became this customer's only
    /// because this bill used them.
    credits: String,
    credit_left: Paise,
}

fn goes(conn: &Connection, t: &Target) -> StoreResult<Goes> {
    let list = |sql: &str, p: &[&dyn rusqlite::ToSql]| -> StoreResult<String> {
        let mut st = conn.prepare(sql)?;
        let ids: Vec<i64> = st.query_map(p, |r| r.get(0))?.collect::<Result<_, _>>()?;
        Ok(serde_json::to_string(&ids)?)
    };
    let bills = list(
        "WITH RECURSIVE v(id) AS (SELECT ?1 WHERE ?1 IS NOT NULL
            UNION ALL SELECT s.edit_of FROM sales_invoices s JOIN v ON s.id = v.id WHERE s.edit_of IS NOT NULL) SELECT id FROM v",
        params![t.bill.as_ref().map(|b| b.id)],
    )?;
    let returns = list("SELECT id FROM sales_returns WHERE invoice_id IN (SELECT value FROM json_each(?1))", params![bills])?;
    let credits = list(
        "SELECT c.id FROM store_credits c WHERE c.customer_id IS ?3 AND (
            (c.source = 'return' AND c.source_id IN (SELECT value FROM json_each(?2)))
            OR (c.customer_id IS NOT NULL
                AND EXISTS (SELECT 1 FROM store_credit_uses u WHERE u.credit_id = c.id AND u.invoice_id IN (SELECT value FROM json_each(?1)))
                AND NOT EXISTS (SELECT 1 FROM store_credit_uses u WHERE u.credit_id = c.id AND u.invoice_id NOT IN (SELECT value FROM json_each(?1)))
                AND CASE c.source
                    WHEN 'return' THEN (SELECT i.customer_id FROM sales_returns r JOIN sales_invoices i ON i.id = r.invoice_id WHERE r.id = c.source_id) IS NULL
                    ELSE (SELECT n.customer_phone FROM no_bill_returns n WHERE n.id = c.source_id) = '' END))",
        params![bills, returns, t.customer_id],
    )?;
    let credit_left = Paise(conn.query_row("SELECT COALESCE(SUM(amount - used), 0) FROM store_credits WHERE status = 'open' AND id IN (SELECT value FROM json_each(?1))", [&credits], |r| r.get(0))?);
    Ok(Goes { bills, returns, credits, credit_left })
}

/// What this bill's returns took off its customer's dues.
fn off_dues(conn: &Connection, g: &Goes) -> StoreResult<Paise> {
    Ok(Paise(conn.query_row(
        &format!("SELECT COALESCE(SUM(p.amount), 0) FROM payments p WHERE {SET_AGAINST_DUES} AND p.doc_id IN (SELECT value FROM json_each(?1))"),
        [&g.returns],
        |r| r.get(0),
    )?))
}

/// Why the bill cannot leave its customer: money of theirs that is not this bill's own cleared
/// a part of it, or a return on it cleared some other bill of theirs.
fn move_blocked(conn: &Connection, t: &Target, g: &Goes) -> StoreResult<Option<String>> {
    let Some(b) = t.bill.as_ref().filter(|b| b.shop_dues) else { return Ok(None) };
    if t.customer_id.is_none() {
        return Ok(None);
    }
    let collected = Paise(conn.query_row("SELECT COALESCE(SUM(amount), 0) FROM payments WHERE doc_type = 'due_receipt' AND bill_id IN (SELECT value FROM json_each(?1))", [&g.bills], |r| r.get(0))?);
    let own = collected + off_dues(conn, g)?;
    let only_name = "If only the name is wrong, choose Correct the name or mobile";
    if own > b.due {
        return Ok(Some(format!("Items that came back on this bill took {} off what {} owed on other bills, so it stays theirs. {only_name}", (own - b.due).format_inr(), t.now.name)));
    }
    let from_account = b.due - own - crate::dues::left_on_bill(conn, b.id)?;
    if from_account.0 > 0 {
        return Ok(Some(format!("{} of this bill is already paid with money {} gave for all their dues, so it stays theirs. {only_name}", from_account.format_inr(), t.now.name)));
    }
    Ok(None)
}

/// The bill's supply for its new customer's state, refused where that or a GSTIN would change
/// the GST already on it.
fn supply_for(conn: &Connection, b: &Bill, to: &Person) -> StoreResult<SupplyKind> {
    let company = crate::setup::load_company(conn)?;
    crate::sales::check_supply(&company, &Cart { customer: Some(CartCustomer { state_code: to.state.clone(), ..Default::default() }), ..Default::default() })?;
    let supply = SupplyKind::between(&company.state_code, Some(&to.state));
    if b.gst != 0 {
        let name = if to.name.is_empty() { "a walk-in customer" } else { &to.name };
        if !b.gstin.is_empty() {
            return invalid(format!("This bill is made on the GSTIN {}, so its GST would change. Use Edit bill", b.gstin));
        }
        if !to.gstin.is_empty() {
            return invalid(format!("{name} has a GSTIN, which changes the GST on this bill. Use Edit bill"));
        }
        if supply_to_str(supply) != b.supply {
            let state = if supply == SupplyKind::InterState { &to.state } else { &b.state };
            return invalid(format!("The GST on this bill would change for {name}, because of {}. Use Edit bill", state_name(state)));
        }
    }
    if company.scheme == GstScheme::Composition { Ok(SupplyKind::IntraState) } else { Ok(supply) }
}

/// The customer it goes to: a saved one, or a new one with a name and a mobile.
pub(crate) fn find_or_add(tx: &Transaction, who: &CartCustomer) -> StoreResult<Person> {
    let phone = normalize_phone(&who.phone);
    let id = match who.id {
        Some(id) => Some(id),
        None if phone.len() == 10 => holder_of(tx, &phone)?,
        None => None,
    };
    if let Some(id) = id {
        let p = person(tx, id)?;
        return if p.removed { invalid("That customer asked to be removed. Choose another") } else { Ok(p) };
    }
    let name = proper(&who.name);
    if name.is_empty() || phone.len() != 10 {
        return invalid("Enter their name and 10-digit mobile number");
    }
    tx.execute("INSERT INTO customers(name, phone, created_at) VALUES (?1, ?2, ?3)", params![name, phone, now_string()])?;
    person(tx, tx.last_insert_rowid())
}

/// Everything of the bill or order goes to `to`, a walk-in when it has no id.
fn hand_over(tx: &Transaction, t: &Target, g: &Goes, to: &Person) -> StoreResult<()> {
    let printed = if to.name.is_empty() { WALK_IN } else { &to.name };
    if let Some(b) = &t.bill {
        // A stitching bill carries no GST and no GSTIN.
        let shop_bill = t.order.is_none();
        let supply = if shop_bill { supply_to_str(supply_for(tx, b, to)?) } else { &b.supply };
        tx.execute(
            "UPDATE sales_invoices SET customer_id = ?1, customer_name = ?2, customer_phone = ?3,
                customer_gstin = CASE WHEN ?7 THEN ?4 ELSE customer_gstin END, customer_state = CASE WHEN ?7 THEN ?5 ELSE customer_state END, supply = ?6
             WHERE id IN (SELECT value FROM json_each(?8))",
            params![to.id, printed, to.phone, to.gstin, to.state, supply, shop_bill, g.bills],
        )?;
    }
    let party = if to.id.is_some() { "customer" } else { "none" };
    tx.execute(
        &format!(
            "UPDATE payments AS p SET party_type = ?1, party_id = ?2 WHERE
                (p.doc_type IN ('sale', 'sale_cancel', 'sale_edit', 'tailoring_due') AND p.doc_id IN (SELECT value FROM json_each(?3)))
                OR (p.doc_type = 'sales_return' AND p.doc_id IN (SELECT value FROM json_each(?4)))
                OR (p.doc_type = 'due_receipt' AND p.bill_id IN (SELECT value FROM json_each(?3)))
                OR (p.doc_id IN (SELECT value FROM json_each(?4)) AND {SET_AGAINST_DUES})
                OR (p.doc_type IN ('tailoring_advance', 'tailoring_refund') AND p.doc_id = ?5)"
        ),
        params![party, to.id, g.bills, g.returns, t.order],
    )?;
    tx.execute("UPDATE store_credits SET customer_id = ?1 WHERE id IN (SELECT value FROM json_each(?2))", params![to.id, g.credits])?;
    if let Some(order) = t.order {
        // What was measured for this order goes with it: one saved measuring for each job.
        let jobs: Vec<(i64, String, String, String)> = {
            let mut st = tx.prepare("SELECT j.id, j.job_type, j.measurements, o.booked_on FROM tailoring_jobs j JOIN tailoring_orders o ON o.id = j.order_id WHERE o.id = ?1")?;
            st.query_map([order], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?
        };
        let mut moving = Vec::new();
        for (id, job, taken, day) in jobs {
            let taken: Vec<(String, String)> = serde_json::from_str(&taken)?;
            moving.extend(crate::tailoring::saved_measuring(tx, t.customer_id, (order, id), &job, &taken, &day)?.map(|m| m.id));
        }
        for id in moving {
            tx.execute("UPDATE customer_measurements SET customer_id = ?1 WHERE id = ?2", params![to.id, id])?;
        }
        tx.execute("UPDATE tailoring_orders SET customer_id = ?1, customer_name = ?2, customer_phone = ?3 WHERE id = ?4", params![to.id, to.name, to.phone, order])?;
    }
    Ok(())
}

/// The name and mobile corrected, on the customer's record and on what is being changed.
/// Returns the person as they are now, or `None` when nothing was different.
fn correct(tx: &Transaction, t: &Target, g: &Goes, name: &str, phone: &str) -> StoreResult<Option<Person>> {
    let name = proper(&required(name, "customer's name")?);
    let phone = normalize_phone(phone);
    if !phone.is_empty() && phone.len() != 10 {
        return invalid("Enter a 10-digit mobile number, or leave it empty");
    }
    let holder = if phone.is_empty() { None } else { holder_of(tx, &phone)? };
    if let Some(other) = holder.filter(|h| Some(*h) != t.customer_id) {
        return invalid(format!("That number is {}'s. Choose It was someone else, or merge the two customers", person(tx, other)?.name));
    }
    if (&t.now.name, &t.now.phone) == (&name, &phone) && t.printed == (name.clone(), phone.clone()) {
        return Ok(None);
    }
    let now = Person { name, phone, ..t.now.clone() };
    match t.customer_id {
        Some(id) => rename_customer(tx, id, &now.name, &now.phone)?,
        // On no saved customer: with a mobile they become one, and the bill is theirs.
        None if !now.phone.is_empty() => {
            let new = find_or_add(tx, &CartCustomer { name: now.name.clone(), phone: now.phone.clone(), ..Default::default() })?;
            hand_over(tx, t, g, &new)?;
            return Ok(Some(new));
        }
        None => {}
    }
    if let Some(b) = &t.bill {
        tx.execute("UPDATE sales_invoices SET customer_name = ?1, customer_phone = ?2 WHERE id = ?3", params![now.name, now.phone, b.id])?;
    }
    if let Some(order) = t.order {
        tx.execute("UPDATE tailoring_orders SET customer_name = ?1, customer_phone = ?2 WHERE id = ?3", params![now.name, now.phone, order])?;
    }
    Ok(Some(now))
}

impl Store {
    /// Who the bill or order is for, and whether that can change.
    pub fn customer_change_check(&self, doc: Doc) -> StoreResult<CustomerCheck> {
        let c = self.conn();
        let t = target(c, doc)?;
        let left = match &t.bill {
            Some(b) => crate::dues::left_on_bill(c, b.id)?,
            None => Paise::ZERO,
        };
        let advance = match (t.order, &t.bill) {
            (Some(o), None) => Paise(c.query_row("SELECT advance FROM tailoring_orders WHERE id = ?1", [o], |r| r.get(0))?),
            _ => Paise::ZERO,
        };
        let move_blocked = move_blocked(c, &t, &goes(c, &t)?)?;
        Ok(CustomerCheck { number: t.number, name: t.now.name, phone: t.now.phone, stitching: t.order.is_some(), left, advance, blocked: t.blocked, move_blocked })
    }

    /// Changes who a bill or stitching order is for. Owner only; one transaction, recorded
    /// with the old and the new. Nothing else about it changes.
    pub fn change_customer(&mut self, owner: &User, doc: Doc, who: &WhoFix) -> StoreResult<()> {
        require_owner(owner)?;
        self.tx(|tx| {
            let t = target(tx, doc)?;
            if let Some(why) = &t.blocked {
                return invalid(why.clone());
            }
            let g = goes(tx, &t)?;
            let left = match &t.bill {
                Some(b) => crate::dues::left_on_bill(tx, b.id)?,
                None => Paise::ZERO,
            };
            let to = match who {
                WhoFix::Correct { name, phone } => match correct(tx, &t, &g, name, phone)? {
                    Some(p) => p,
                    None => return Ok(()),
                },
                WhoFix::Other(who) => {
                    let to = find_or_add(tx, who)?;
                    if to.id == t.customer_id {
                        return invalid(format!("It is already {}'s", to.name));
                    }
                    if let Some(why) = move_blocked(tx, &t, &g)? {
                        return invalid(why);
                    }
                    hand_over(tx, &t, &g, &to)?;
                    to
                }
                WhoFix::WalkIn => {
                    if t.order.is_some() {
                        return invalid("A stitching order needs the customer's name");
                    }
                    if t.now.name.is_empty() {
                        return invalid("It is already a walk-in customer's");
                    }
                    if left.0 > 0 {
                        return invalid(format!("{} is left to pay on this bill, so it needs a customer", left.format_inr()));
                    }
                    if let Some(why) = move_blocked(tx, &t, &g)? {
                        return invalid(why);
                    }
                    // Undoing that exchange puts the money back on someone.
                    if off_dues(tx, &g)?.0 > 0 {
                        return invalid("Items came back on this bill and came off what was left to pay, so it needs a customer");
                    }
                    if g.credit_left.0 > 0 {
                        return invalid(format!("An exchange credit of {} from this bill is kept for {}, so it needs a customer", g.credit_left.format_inr(), t.now.name));
                    }
                    hand_over(tx, &t, &g, &Person::default())?;
                    Person::default()
                }
            };
            // Their own page may have been put right before this was: then it says what was on it.
            let from = match who {
                WhoFix::Correct { .. } if t.now.words() == to.words() => format!("{} {}", t.printed.0, t.printed.1).trim().to_string(),
                _ => t.now.words(),
            };
            let words = format!("{from} → {}", to.words());
            let moved = if left.0 > 0 && !matches!(who, WhoFix::Correct { .. }) { format!(" | {} left to pay goes with it", left.format_inr()) } else { String::new() };
            let detail = format!("{} | {words}{moved}", t.number);
            match (t.order, &t.bill) {
                (Some(order), _) => {
                    crate::tailoring::event(tx, order, crate::tailoring::CHANGED, &format!("Customer: {words}"), owner)?;
                    audit(tx, Some(owner.id), "tailoring.customer", "tailoring_order", Some(order), &detail)
                }
                (None, bill) => audit(tx, Some(owner.id), "sale.customer", "sale", bill.as_ref().map(|b| b.id), &detail),
            }
        })
    }

    /// The changes of customer on a bill (its earlier versions too) or order, newest first.
    pub fn customer_changes(&self, doc: Doc) -> StoreResult<Vec<CustomerFix>> {
        let c = self.conn();
        let t = target(c, doc)?;
        let g = goes(c, &t)?;
        let mut st = c.prepare(
            "SELECT a.at, COALESCE(u.name, ''), a.detail FROM audit_events a LEFT JOIN users u ON u.id = a.user_id
             WHERE (a.action = 'sale.customer' AND a.entity_id IN (SELECT value FROM json_each(?1))) OR (a.action = 'tailoring.customer' AND a.entity_id = ?2)
             ORDER BY a.id DESC",
        )?;
        let rows: Vec<(String, String, String)> = st.query_map(params![g.bills, t.order], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
        Ok(rows
            .into_iter()
            .filter_map(|(at, who, detail)| {
                let (from, to) = detail.split(" | ").nth(1)?.split_once(" → ")?;
                Some(CustomerFix { at, who, from: from.to_string(), to: to.to_string() })
            })
            .collect())
    }

    /// Whether `due` more would take a customer past what they may owe. The owner is told;
    /// a bill moving to its right customer is not stopped by it.
    pub fn over_credit_limit(&self, who: &CartCustomer, due: Paise) -> StoreResult<Option<OverLimit>> {
        crate::credit::over_limit(self.conn(), who, &normalize_phone(&who.phone), due)
    }
}
