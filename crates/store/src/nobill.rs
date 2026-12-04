//! Returns without a bill (Returns PRD §6.3): when no sale can be found for an item, the
//! owner decides in Settings whether the shop takes it back at all. Until they choose, it
//! does not ("Not accepted"). The one other choice is "Exchange only": the item is taken back
//! for credit on a new bill at once, never for money, at the lowest price it sold for in the
//! last 90 days and never more than today's price, with the owner's approval and why.
//!
//! There is no bill to link a credit note to, so no GST is taken back: the credit is a sales
//! return in the books and the GST paid on the original sale stays paid. That is the safe
//! side for the shop; the accountant may decide otherwise. Each one is its own numbered
//! document (NB/2026-27/0001), reported apart from normal returns.

use retail_domain::accounting::{Journal, acct};
use retail_domain::{Paise, Qty};
use rusqlite::{OptionalExtension, params};
use time::Duration;

use crate::clock::{display_date, fmt_date, now_string, today};
use crate::posting::{MovementRef, audit, load_position, next_number, post_journal, stock_in};
use crate::returns::Destination;
use crate::sales::OwnerOverride;
use crate::setup::{User, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

const POLICY: &str = "policy.no_bill";
/// How far back a sale counts for the price.
pub const PRICE_DAYS: i64 = 90;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoBillPolicy {
    NotAccepted,
    ExchangeOnly,
}

/// What a returned piece without a bill is credited at, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoBillPrice {
    /// Credit for one piece (GST included, as the customer paid).
    pub unit: Paise,
    /// The lowest price paid for one piece in the last 90 days, the bill, and the day.
    pub lowest: Paise,
    pub bill: String,
    pub date: String,
    /// Today's selling price.
    pub current: Paise,
}

#[derive(Debug, Clone)]
pub struct NoBillRequest {
    pub variant_id: i64,
    pub qty: Qty,
    pub destination: Destination,
    pub reason: String,
    pub condition: String,
    /// Optional: a customer who gives their name or number.
    pub customer_name: String,
    pub customer_phone: String,
    pub client_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoBillResult {
    pub id: i64,
    pub number: String,
    pub amount: Paise,
    pub was_duplicate: bool,
}

impl Store {
    pub fn no_bill_policy(&self) -> StoreResult<NoBillPolicy> {
        Ok(match self.setting(POLICY)?.as_deref() {
            Some("exchange") => NoBillPolicy::ExchangeOnly,
            _ => NoBillPolicy::NotAccepted,
        })
    }

    pub fn set_no_bill_policy(&mut self, owner: &User, policy: NoBillPolicy) -> StoreResult<()> {
        require_owner(owner)?;
        let value = match policy {
            NoBillPolicy::NotAccepted => "none",
            NoBillPolicy::ExchangeOnly => "exchange",
        };
        self.tx(|tx| {
            tx.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", (POLICY, value))?;
            audit(tx, Some(owner.id), "policy.no_bill", "settings", None, if value == "none" { "returns without a bill not accepted" } else { "exchange only" })
        })
    }

    /// The credit for one piece of an item returned without a bill: the lowest price it
    /// sold for on a bill in the last 90 days (after discounts, GST included), never more
    /// than today's price. `None` when it has not sold in that time, so its price cannot be
    /// checked.
    pub fn no_bill_price(&self, variant_id: i64) -> StoreResult<Option<NoBillPrice>> {
        let since = fmt_date(today() - Duration::days(PRICE_DAYS - 1));
        let lowest: Option<(i64, String, String)> = self
            .conn()
            .query_row(
                "SELECT (l.net * 1000 + l.qty / 2) / l.qty AS each_paid, i.number, i.date
                 FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
                 WHERE l.variant_id = ?1 AND i.status = 'final' AND i.date >= ?2 AND l.qty > 0
                 ORDER BY each_paid, i.date DESC LIMIT 1",
                params![variant_id, since],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((lowest, bill, date)) = lowest else { return Ok(None) };
        let current = self.variant(variant_id)?.price;
        Ok(Some(NoBillPrice { unit: Paise(lowest).min(current), lowest: Paise(lowest), bill, date, current }))
    }

    /// Takes an item back without a bill for credit on a new bill now (see the module
    /// notes). Needs the owner's approval with why it was accepted.
    pub fn post_no_bill_return(&mut self, user: &User, approval: &OwnerOverride, req: &NoBillRequest) -> StoreResult<NoBillResult> {
        if req.client_key.trim().is_empty() {
            return invalid("Missing return key");
        }
        if let Some(r) = self
            .conn()
            .query_row("SELECT id, number, total FROM no_bill_returns WHERE client_key = ?1", [&req.client_key], |r| {
                Ok(NoBillResult { id: r.get(0)?, number: r.get(1)?, amount: Paise(r.get(2)?), was_duplicate: true })
            })
            .optional()?
        {
            return Ok(r);
        }
        if self.no_bill_policy()? == NoBillPolicy::NotAccepted {
            return invalid("Returns without a bill are not accepted. The owner can change this in Settings → Selling and returns → Returns without a bill");
        }
        require_owner(&approval.owner)?;
        let why = approval.reason.trim().to_string();
        if why.is_empty() {
            return Err(StoreError::NeedsApproval("say why it is taken back without a bill".into()));
        }
        if !req.qty.is_positive() || !req.qty.is_whole() {
            return invalid("Say how many pieces");
        }
        if req.reason.trim().is_empty() {
            return invalid("Choose why the item is coming back");
        }
        let phone = crate::parties::normalize_phone(&req.customer_phone);
        if !phone.is_empty() && phone.len() != 10 {
            return invalid("Enter a 10-digit mobile number, or leave it empty");
        }
        let v = self.variant(req.variant_id)?;
        let price = self.no_bill_price(req.variant_id)?.ok_or_else(|| {
            StoreError::Invalid(format!("{} has not sold on a bill in the last {PRICE_DAYS} days, so its price cannot be checked. It cannot be taken back without a bill", v.display_name()))
        })?;
        let unit_cost = load_position(self.conn(), req.variant_id)?.unit_cost();
        if unit_cost.0 <= 0 {
            return invalid(format!("{} has no cost yet, so it cannot be taken back without a bill", v.display_name()));
        }
        let amount = req.qty.times(price.unit);
        let cost = req.qty.times(unit_cost);
        let day = today();
        self.tx(|tx| {
            let (number, _) = next_number(tx, "no_bill_return", "NB", day)?;
            tx.execute(
                "INSERT INTO no_bill_returns(number, date, variant_id, qty, unit_value, total, cost, destination, reason, condition, note, customer_name, customer_phone,
                    approved_by, client_key, created_at, created_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
                params![
                    number,
                    fmt_date(day),
                    req.variant_id,
                    req.qty.0,
                    price.unit.0,
                    amount.0,
                    cost.0,
                    req.destination.as_str(),
                    req.reason.trim(),
                    req.condition.trim(),
                    why,
                    req.customer_name.trim(),
                    phone,
                    approval.owner.id,
                    req.client_key,
                    now_string(),
                    user.id
                ],
            )?;
            let id = tx.last_insert_rowid();
            let memo = format!("Returned without a bill {number}");
            let mut j = Journal::new();
            if req.destination == Destination::Available {
                let mref = MovementRef { kind: "no_bill_return", doc_type: "no_bill_return", doc_id: id, user_id: Some(user.id), reason: &memo };
                let residual = stock_in(tx, req.variant_id, req.qty, cost, &mref)?;
                j.debit(acct::INVENTORY, cost - residual, &memo).debit(acct::STOCK_ADJUSTMENT, residual, &memo);
            } else {
                tx.execute(
                    "INSERT INTO held_stock(variant_id, state, qty, value, return_id, at, user_id, note) VALUES (?1, ?2, ?3, ?4, NULL, ?5, ?6, ?7)",
                    params![req.variant_id, req.destination.held_state(), req.qty.0, cost.0, now_string(), user.id, format!("{memo}: {}", req.reason.trim())],
                )?;
                j.debit(acct::STOCK_HELD, cost, &memo);
            }
            j.credit(acct::COGS, cost, &memo);
            // No GST is taken back without a bill: the whole credit is a sales return.
            j.debit(acct::SALES_RETURNS, amount, &memo).credit(acct::CUSTOMER_ADVANCES, amount, &memo);
            post_journal(tx, day, "no_bill_return", id, &memo, Some(user.id), &j)?;
            let customer: Option<i64> = if phone.is_empty() { None } else { tx.query_row("SELECT id FROM customers WHERE phone = ?1", [&phone], |r| r.get(0)).optional()? };
            crate::credits::create_credit(tx, "no_bill", id, &number, amount, customer)?;
            audit(
                tx,
                Some(approval.owner.id),
                "sale.no_bill_return",
                "no_bill_return",
                Some(id),
                &format!(
                    "{number}: {} {} at {} each ({} lowest since {}, on {}), credit {}: {why}",
                    req.qty,
                    v.display_name(),
                    price.unit.format_inr(),
                    price.lowest.format_inr(),
                    display_date(day - Duration::days(PRICE_DAYS - 1)),
                    price.bill,
                    amount.format_inr()
                ),
            )?;
            Ok(NoBillResult { id, number, amount, was_duplicate: false })
        })
    }
}
