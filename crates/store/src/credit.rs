//! Credit limits (PRD §14, §11.4 richer credit): the most a customer may owe.
//!
//! A customer may have a limit of their own; any other customer, a new one included, has
//! the shop's usual limit when the owner sets one. With neither, money can be left due as
//! before. A bill that would leave a customer owing more than their limit needs the owner's
//! PIN and a reason, in the same one approval as stock and price exceptions; the limit
//! never stops a bill the owner approves, and paying dues is never limited.

use retail_domain::Paise;
use rusqlite::{Connection, OptionalExtension, params};

use crate::posting::audit;
use crate::sales::CartCustomer;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// The setting that holds the shop's usual limit, in paise.
const USUAL_LIMIT: &str = "credit.usual_limit";

/// A customer's limit: their own, else the shop's usual one.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CreditLimit {
    pub own: Option<Paise>,
    pub usual: Option<Paise>,
}

impl CreditLimit {
    /// The limit that applies, if any.
    pub fn applies(&self) -> Option<Paise> {
        self.own.or(self.usual)
    }

    /// Whether owing `dues` is more than the limit allows.
    pub fn is_over(&self, dues: Paise) -> bool {
        self.applies().is_some_and(|l| dues > l)
    }
}

/// A bill that would take a customer past their limit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverLimit {
    pub name: String,
    /// What they owe before this bill, and with it.
    pub owes_now: Paise,
    pub owes_after: Paise,
    pub limit: Paise,
}

impl OverLimit {
    /// The line the owner reads before approving.
    pub fn words(&self) -> String {
        let name = if self.name.trim().is_empty() { "The customer".to_string() } else { self.name.trim().to_string() };
        if self.limit.is_zero() {
            format!("{name} may not owe anything without the owner, and would owe {}", self.owes_after.format_inr())
        } else {
            format!("{name} would owe {}, over the {} they may owe", self.owes_after.format_inr(), self.limit.format_inr())
        }
    }
}

fn usual_limit(conn: &Connection) -> StoreResult<Option<Paise>> {
    let v: Option<String> = conn.query_row("SELECT value FROM settings WHERE key = ?1", [USUAL_LIMIT], |r| r.get(0)).optional()?;
    Ok(v.and_then(|v| v.parse::<i64>().ok()).filter(|v| *v >= 0).map(Paise))
}

fn check_amount(limit: Option<Paise>) -> StoreResult<()> {
    match limit {
        Some(l) if l.is_negative() => invalid("A limit cannot be below zero"),
        Some(l) if l.0 > 1_00_00_000_00 => invalid("That limit is more than ₹1 crore. Check the amount"),
        _ => Ok(()),
    }
}

/// What `customer` would owe after a bill leaving `due`, when that is over their limit.
/// The customer is the one chosen, or the one with this mobile number; a new customer has
/// the shop's usual limit and owes nothing yet.
pub(crate) fn over_limit(conn: &Connection, customer: &CartCustomer, phone: &str, due: Paise) -> StoreResult<Option<OverLimit>> {
    if due.0 <= 0 {
        return Ok(None);
    }
    let found: Option<(i64, String, Option<i64>)> = match customer.id {
        Some(id) => conn.query_row("SELECT id, name, credit_limit FROM customers WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?,
        None if !phone.is_empty() => conn.query_row("SELECT id, name, credit_limit FROM customers WHERE phone = ?1", [phone], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?,
        None => None,
    };
    let usual = usual_limit(conn)?;
    let (name, own, owes_now) = match &found {
        Some((id, name, own)) => (name.clone(), own.map(Paise), crate::parties::customer_dues(conn, *id)?),
        None => (customer.name.clone(), None, Paise::ZERO),
    };
    let limit = CreditLimit { own, usual };
    let owes_after = owes_now + due;
    Ok(match limit.applies() {
        Some(l) if owes_after > l => Some(OverLimit { name, owes_now, owes_after, limit: l }),
        _ => None,
    })
}

impl Store {
    /// The shop's usual limit for customers without their own, if the owner set one.
    pub fn usual_credit_limit(&self) -> StoreResult<Option<Paise>> {
        usual_limit(self.conn())
    }

    /// Sets the shop's usual limit, or removes it with `None`. Owner only.
    pub fn set_usual_credit_limit(&mut self, owner: &User, limit: Option<Paise>) -> StoreResult<()> {
        require_owner(owner)?;
        check_amount(limit)?;
        self.tx(|tx| {
            match limit {
                Some(l) => tx.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![USUAL_LIMIT, l.0.to_string()])?,
                None => tx.execute("DELETE FROM settings WHERE key = ?1", [USUAL_LIMIT])?,
            };
            audit(tx, Some(owner.id), "credit.usual_limit", "settings", None, &limit.map(|l| l.to_plain()).unwrap_or_else(|| "none".into()))
        })
    }

    /// A customer's own limit and the shop's usual one.
    pub fn customer_credit_limit(&self, id: i64) -> StoreResult<CreditLimit> {
        let own: Option<i64> = self.conn().query_row("SELECT credit_limit FROM customers WHERE id = ?1", [id], |r| r.get(0)).optional()?.ok_or_else(|| crate::StoreError::NotFound("Customer".into()))?;
        Ok(CreditLimit { own: own.map(Paise), usual: self.usual_credit_limit()? })
    }

    /// Sets the most one customer may owe, or `None` for the shop's usual limit. Owner only.
    /// Lowering it below what they owe now asks nothing of them; their next bill leaving
    /// money due needs the owner.
    pub fn set_credit_limit(&mut self, owner: &User, id: i64, limit: Option<Paise>) -> StoreResult<()> {
        require_owner(owner)?;
        check_amount(limit)?;
        self.customer(id)?;
        self.tx(|tx| {
            tx.execute("UPDATE customers SET credit_limit = ?1 WHERE id = ?2", params![limit.map(|l| l.0), id])?;
            audit(tx, Some(owner.id), "customer.credit_limit", "customer", Some(id), &limit.map(|l| l.to_plain()).unwrap_or_else(|| "usual".into()))
        })
    }
}
