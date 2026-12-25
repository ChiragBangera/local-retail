//! Cancelling a bill made by mistake on the same day (PRD §13: "same-day full mistakes
//! can use cancellation and recreation").
//!
//! A cancelled bill is never deleted or renumbered. It stays in the records marked
//! cancelled, with who approved it, when, and why. Cancelling posts the exact mirror of
//! the bill's journal, gives the goods back to stock at the cost they left at, and
//! records the money handed back in the way it was paid. Older bills, and bills already
//! touched by a return, exchange credit, or a stitching order, use Returns instead,
//! which makes a credit note.

use retail_domain::accounting::{Journal, PaymentMode, acct};
use retail_domain::{Paise, Qty};
use rusqlite::{Connection, OptionalExtension, params};

use crate::clock::{now_string, parse_date, today};
use crate::posting::{MovementRef, audit, post_journal, stock_in};
use crate::sales::OwnerOverride;
use crate::setup::User;
use crate::{Store, StoreError, StoreResult, invalid};

/// What cancelling a bill would do, shown before the owner confirms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelPreview {
    pub invoice_id: i64,
    pub number: String,
    pub total: Paise,
    /// Goods that go back on the shelf (service lines have none).
    pub items_back: Qty,
    /// Money to hand back, per way it was paid.
    pub refunds: Vec<(PaymentMode, Paise)>,
    /// Money the customer still owed on this bill, which is simply cancelled.
    pub dues_cancelled: Paise,
    /// Why this bill cannot be cancelled, in plain words. `None` when it can.
    pub blocked: Option<String>,
}

impl CancelPreview {
    pub fn refund_total(&self) -> Paise {
        self.refunds.iter().map(|(_, a)| *a).sum()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CancelResult {
    pub number: String,
    pub refunds: Vec<(PaymentMode, Paise)>,
    pub dues_cancelled: Paise,
}

fn preview(conn: &Connection, invoice_id: i64) -> StoreResult<CancelPreview> {
    let (number, date, status, total, due, advance, order): (String, String, String, i64, i64, i64, Option<i64>) = conn
        .query_row(
            "SELECT number, date, status, total, due, advance_applied, tailoring_order_id FROM sales_invoices WHERE id = ?1",
            [invoice_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound("Bill".into()))?;
    let items_back = Qty(conn.query_row(
        "SELECT COALESCE(SUM(qty), 0) FROM sales_lines WHERE invoice_id = ?1 AND is_service = 0 AND variant_id IS NOT NULL",
        [invoice_id],
        |r| r.get(0),
    )?);
    let mut refunds: Vec<(PaymentMode, Paise)> = Vec::new();
    for (m, _, _, amount, _) in paid_parts(conn, invoice_id)? {
        match refunds.iter_mut().find(|(r, _)| *r == m) {
            Some((_, a)) => *a += amount,
            None => refunds.push((m, amount)),
        }
    }
    let has_returns: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM sales_returns WHERE invoice_id = ?1 AND undone_at IS NULL)", [invoice_id], |r| r.get(0))?;
    let returned_all: bool = conn.query_row(&format!("SELECT {} FROM sales_invoices i WHERE i.id = ?1", crate::sales::returned_in_full("i")), [invoice_id], |r| r.get(0))?;
    // Exchange credit used on the bill (an edited bill's advance is what was paid before).
    let credit_used: i64 = conn.query_row("SELECT COALESCE(SUM(amount), 0) FROM store_credit_uses WHERE invoice_id = ?1", [invoice_id], |r| r.get(0))?;
    let edited: bool = conn.query_row("SELECT edit_of IS NOT NULL FROM sales_invoices WHERE id = ?1", [invoice_id], |r| r.get(0))?;
    let used_credit = credit_used > 0 || (advance > 0 && !edited);

    let blocked = if status == "cancelled" {
        Some("This bill is already cancelled.".to_string())
    } else if parse_date(&date)? != today() && quarter_paid(conn, &date)? {
        // An older bill can be cancelled by the owner (a test bill, a bill made by mistake;
        // the user, 2026-11-26), unless the Composition tax of its quarter is already paid.
        Some("The Composition tax for this bill's quarter is already paid. Use Returns & exchanges, which makes a credit note.".into())
    } else if order.is_some() {
        Some("This bill is for a stitching order, so it cannot be cancelled here.".into())
    } else if used_credit {
        Some("This bill used exchange credit. Use Returns & exchanges instead.".into())
    } else if has_returns && returned_all {
        Some("Every item on this bill was already returned, so it is no longer counted as a sale. Nothing is left to change.".into())
    } else if has_returns {
        Some("Items on this bill were already returned. Use Returns & exchanges for the rest.".into())
    } else if due > 0 && crate::dues::left_on_bill(conn, invoice_id)? < Paise(due) {
        Some("Money left to pay on this bill has already been collected. Use Returns & exchanges instead.".into())
    } else {
        None
    };
    Ok(CancelPreview { invoice_id, number, total: Paise(total), items_back, refunds, dues_cancelled: Paise(due), blocked })
}

/// Money received on a bill, by mode, account, and UPI ID, in the order it came in.
fn money_in(conn: &Connection, invoice_id: i64) -> StoreResult<Vec<(PaymentMode, String, Option<i64>, Paise)>> {
    let mut st = conn.prepare(
        "SELECT mode, COALESCE(account_code, ''), upi_id, SUM(amount) FROM payments WHERE doc_type = 'sale' AND doc_id = ?1 AND direction = 'in'
         GROUP BY mode, account_code, upi_id ORDER BY MIN(id)",
    )?;
    let rows: Vec<(String, String, Option<i64>, i64)> = st.query_map([invoice_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?;
    Ok(rows.into_iter().filter_map(|(m, a, u, amt)| PaymentMode::parse(&m).map(|m| (m, a, u, Paise(amt)))).collect())
}

/// What an edited bill counts as paid from its earlier versions.
fn carried(conn: &Connection, invoice_id: i64) -> StoreResult<Paise> {
    Ok(Paise(conn.query_row(
        "SELECT CASE WHEN edit_of IS NULL THEN 0 ELSE advance_applied - COALESCE((SELECT SUM(amount) FROM store_credit_uses WHERE invoice_id = ?1), 0) END FROM sales_invoices WHERE id = ?1",
        [invoice_id],
        |r| r.get(0),
    )?))
}

/// Money given back when an earlier edit made the bill cheaper, by the way it went.
fn money_back(conn: &Connection, invoice_id: i64) -> StoreResult<Vec<(PaymentMode, String, Option<i64>, Paise)>> {
    let mut st = conn.prepare("SELECT mode, COALESCE(account_code, ''), upi_id, amount FROM payments WHERE doc_type = 'sale_edit' AND doc_id = ?1 AND direction = 'out' ORDER BY id")?;
    let rows: Vec<(String, String, Option<i64>, i64)> = st.query_map([invoice_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?;
    Ok(rows.into_iter().filter_map(|(m, a, u, amt)| PaymentMode::parse(&m).map(|m| (m, a, u, Paise(amt)))).collect())
}

/// All the money received for a bill: what came in on it, then (for an edited
/// bill) what was paid on its earlier versions and carried over, by the way it came in,
/// less what each edit already gave back. The last field is true for a carried part.
pub(crate) fn paid_parts(conn: &Connection, invoice_id: i64) -> StoreResult<Vec<(PaymentMode, String, Option<i64>, Paise, bool)>> {
    let mut out: Vec<_> = money_in(conn, invoice_id)?.into_iter().map(|(m, a, u, amt)| (m, a, u, amt, false)).collect();
    let mut left = carried(conn, invoice_id)?;
    let before = |at: i64| -> StoreResult<Option<i64>> { Ok(conn.query_row("SELECT edit_of FROM sales_invoices WHERE id = ?1", [at], |r| r.get(0))?) };
    let mut earlier = Vec::new();
    let mut back = money_back(conn, invoice_id)?;
    let mut at = before(invoice_id)?;
    while let Some(old) = at {
        earlier.extend(money_in(conn, old)?.into_iter().rev());
        back.extend(money_back(conn, old)?);
        at = before(old)?;
    }
    for (m, a, u, amt) in earlier {
        let mut amt = amt;
        for b in back.iter_mut().filter(|b| b.0 == m && b.1 == a && b.2 == u) {
            let gone = amt.min(b.3);
            amt -= gone;
            b.3 -= gone;
        }
        let take = amt.min(left);
        if take.0 > 0 {
            out.push((m, a, u, take, true));
            left -= take;
        }
    }
    if left.0 > 0 {
        // Nothing says how it came in: cash.
        out.push((PaymentMode::Cash, acct::CASH.to_string(), None, left, true));
    }
    Ok(out)
}

/// Whether the Composition tax (CMP-08) of the quarter `date` falls in has been paid.
fn quarter_paid(conn: &Connection, date: &str) -> StoreResult<bool> {
    Ok(conn.query_row("SELECT EXISTS(SELECT 1 FROM composition_payments WHERE quarter_from <= ?1 AND quarter_to >= ?1)", [date], |r| r.get(0))?)
}

impl Store {
    /// The days money came in this way on the earlier versions of an edited bill, oldest first.
    pub fn days_paid_before(&self, invoice_id: i64, mode: PaymentMode) -> StoreResult<Vec<String>> {
        let mut st = self.conn().prepare(
            "WITH RECURSIVE v(id) AS (SELECT edit_of FROM sales_invoices WHERE id = ?1 AND edit_of IS NOT NULL
                UNION ALL SELECT s.edit_of FROM sales_invoices s JOIN v ON s.id = v.id WHERE s.edit_of IS NOT NULL)
             SELECT DISTINCT date FROM payments WHERE doc_type = 'sale' AND direction = 'in' AND mode = ?2 AND doc_id IN (SELECT id FROM v) ORDER BY date",
        )?;
        let days = st.query_map(params![invoice_id, mode.as_str()], |r| r.get(0))?.collect::<Result<_, _>>()?;
        Ok(days)
    }

    pub fn cancel_preview(&self, invoice_id: i64) -> StoreResult<CancelPreview> {
        preview(self.conn(), invoice_id)
    }

    /// Cancels a bill. Needs the owner (signed in, or their PIN) and a reason.
    pub fn cancel_bill(&mut self, user: &User, invoice_id: i64, approval: &OwnerOverride) -> StoreResult<CancelResult> {
        self.cancel_bill_with(user, invoice_id, approval, true)
    }

    /// [`Store::cancel_bill`], choosing whether the items go back in stock. A test bill whose
    /// items never left the shelf, after a count that already took them off, keeps stock as
    /// it is (`items_back` false): their cost is written off as a stock correction instead.
    pub fn cancel_bill_with(&mut self, user: &User, invoice_id: i64, approval: &OwnerOverride, items_back: bool) -> StoreResult<CancelResult> {
        if !approval.owner.is_owner() {
            return Err(StoreError::NeedsApproval("cancelling a bill".into()));
        }
        let reason = approval.reason.trim().to_string();
        if reason.is_empty() {
            return invalid("Write why the bill is being cancelled");
        }
        let p = preview(self.conn(), invoice_id)?;
        if let Some(why) = &p.blocked {
            return invalid(why.clone());
        }
        let day = today();
        self.tx(|tx| {
            let changed = tx.execute(
                "UPDATE sales_invoices SET status = 'cancelled', cancelled_at = ?1, cancelled_by = ?2, cancel_reason = ?3 WHERE id = ?4 AND status = 'final'",
                params![now_string(), approval.owner.id, reason, invoice_id],
            )?;
            if changed != 1 {
                return invalid("This bill is already cancelled.");
            }
            let memo = format!("Cancelled bill {}", p.number);
            let mut j = reverse_bill(tx, user, invoice_id, &memo, &reason, items_back)?;

            // Money handed back the way it came in (for an edited bill, also what was paid on
            // its earlier versions, held for it until now).
            let customer_id: Option<i64> = tx.query_row("SELECT customer_id FROM sales_invoices WHERE id = ?1", [invoice_id], |r| r.get(0))?;
            let note = format!("{memo}: money given back");
            for (mode, account, upi, amount, was_carried) in paid_parts(tx, invoice_id)?.into_iter().filter(|p| p.3 .0 > 0) {
                if was_carried {
                    j.debit(acct::CUSTOMER_ADVANCES, amount, &note).credit(&account, amount, &note);
                }
                crate::bank::record_payment(
                    tx,
                    &crate::bank::Pay {
                        incoming: false,
                        party_type: if customer_id.is_some() { "customer" } else { "none" },
                        party_id: customer_id,
                        mode,
                        account: &account,
                        upi_id: upi,
                        amount,
                        date: day,
                        doc_type: "sale_cancel",
                        doc_id: invoice_id,
                        note: &note,
                        user_id: user.id,
                        utr: "",
                    },
                )?;
            }
            post_journal(tx, day, "sale_cancel", invoice_id, &memo, Some(user.id), &j)?;
            let approved = if approval.owner.id == user.id { String::new() } else { format!(" approved by {}", approval.owner.name) };
            let kept = if items_back { "" } else { " items kept out of stock" };
            audit(tx, Some(user.id), "sale.cancel", "sale", Some(invoice_id), &format!("{} total={}{approved}{kept} | {reason}", p.number, p.total.to_plain()))?;
            Ok(CancelResult { number: p.number.clone(), refunds: p.refunds.clone(), dues_cancelled: p.dues_cancelled })
        })
    }
}

/// The exact mirror of a bill's own journal: sales, GST, round-off, dues, money received,
/// and the cost of goods all reverse to the paisa. A UPI part printed as a QR is reversed
/// with the entries that settled it later (received, paid another way, or dues), and
/// whatever still waits is cancelled. The goods go back on the shelf at the cost they left
/// at (or, with `items_back` false, their cost is written off).
fn reverse_bill(tx: &Connection, user: &User, invoice_id: i64, memo: &str, reason: &str, items_back: bool) -> StoreResult<Journal> {
    let memo = memo.to_string();
    let reason = reason.to_string();
    {
            let mut j = Journal::new();
            let mut st = tx.prepare(
                "SELECT l.account_code, l.debit, l.credit FROM journal_lines l JOIN journals h ON h.id = l.journal_id
                 WHERE (h.doc_type = 'sale' AND h.doc_id = ?1)
                    OR (h.doc_type = 'upi_wait' AND h.doc_id IN (SELECT id FROM upi_waits WHERE invoice_id = ?1))
                 ORDER BY l.id",
            )?;
            let lines: Vec<(String, i64, i64)> = st.query_map([invoice_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
            tx.execute(
                "UPDATE upi_waits SET status = 'cancelled', left_to_settle = 0, settled_at = ?1, settled_by = ?2 WHERE invoice_id = ?3 AND status = 'waiting'",
                params![now_string(), user.id, invoice_id],
            )?;
            drop(st);
            if lines.is_empty() {
                return invalid("This bill has no accounting entry to reverse");
            }
            for (account, debit, credit) in &lines {
                j.debit(account, Paise(*credit), &memo);
                j.credit(account, Paise(*debit), &memo);
            }

            // Goods back on the shelf at the cost they left at.
            let mref = MovementRef { kind: "sale_cancel", doc_type: "sale_cancel", doc_id: invoice_id, user_id: Some(user.id), reason: &reason };
            let mut st = tx.prepare("SELECT variant_id, qty, cost FROM sales_lines WHERE invoice_id = ?1 AND is_service = 0 AND variant_id IS NOT NULL ORDER BY line_no")?;
            let goods: Vec<(i64, i64, i64)> = st.query_map([invoice_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
            drop(st);
            let mut residual = Paise::ZERO;
            for (vid, qty, cost) in goods {
                if items_back {
                    residual += stock_in(tx, vid, Qty(qty), Paise(cost), &mref)?;
                } else {
                    // Stock stays as it is: the cost the reversal puts back is written off.
                    residual += Paise(cost);
                }
            }
            if !residual.is_zero() {
                j.debit(acct::STOCK_ADJUSTMENT, residual, "Cost settlement").credit(acct::INVENTORY, residual, "Cost settlement");
            }
            Ok(j)
    }
}

impl Store {
    /// The items of a cancelled bill as a new cart, to make the bill again correctly (PRD §13
    /// "cancellation and recreation"): the same items, quantities, prices, line and bill
    /// discounts, and customer. A scheduled sale's part of a line's discount is left off, as
    /// the sales on the day of the new bill apply again. Goods take today's GST rule when the
    /// new bill is made;
    /// services and free-text lines keep their rate. Only a cancelled bill can be made again,
    /// so a bill is never copied while it still stands.
    pub fn cart_from_cancelled_bill(&self, invoice_id: i64) -> StoreResult<crate::sales::Cart> {
        cart_of(self.conn(), invoice_id, true)
    }
}

/// A bill's items, quantities, prices, discounts and customer as a cart. `cancelled_only`
/// refuses a bill that still stands.
fn cart_of(c: &Connection, invoice_id: i64, cancelled_only: bool) -> StoreResult<crate::sales::Cart> {
        use crate::sales::{Cart, CartCustomer, CartDiscount, CartLine};
        let (status, number, customer_id, name, phone, gstin, state, reason): (String, String, Option<i64>, String, String, String, String, String) = c
            .query_row(
                "SELECT status, number, customer_id, customer_name, customer_phone, customer_gstin, customer_state, discount_reason FROM sales_invoices WHERE id = ?1",
                [invoice_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
            )
            .optional()?
            .ok_or_else(|| crate::StoreError::NotFound("Bill".into()))?;
        if cancelled_only && status != "cancelled" {
            return crate::invalid(format!("Bill {number} is not cancelled. Cancel it first, then make it again"));
        }
        let mut st = c.prepare(
            "SELECT variant_id, description, hsn, is_service, unit_price, qty, line_discount - campaign_discount - price_list_discount, bill_share, rate_bps FROM sales_lines WHERE invoice_id = ?1 ORDER BY line_no",
        )?;
        let mut bill_discount = 0i64;
        let lines = st
            .query_map([invoice_id], |r| {
                let variant_id: Option<i64> = r.get(0)?;
                let line_discount: i64 = r.get(6)?;
                let share: i64 = r.get(7)?;
                Ok((
                    CartLine {
                        variant_id,
                        description: r.get(1)?,
                        hsn: r.get(2)?,
                        is_service: r.get(3)?,
                        unit_price: r.get(4)?,
                        qty: r.get(5)?,
                        discount: if line_discount > 0 { CartDiscount::Amount(line_discount) } else { CartDiscount::None },
                        rate_override_bps: if variant_id.is_none() { Some(r.get(8)?) } else { None },
                    },
                    share,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .map(|(l, share)| {
                bill_discount += share;
                l
            })
            .collect();
        // A walk-in bill ("Walk-in customer", no id, mobile, or GSTIN) stays a walk-in.
        let customer = (customer_id.is_some() || !phone.is_empty() || !gstin.is_empty()).then(|| CartCustomer { id: customer_id, name, phone, gstin, state_code: state });
        Ok(Cart { lines, bill_discount, discount_reason: reason, customer, credits: Vec::new() })
}

/// Whether the owner can edit a bill, and what the customer already paid on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditCheck {
    pub number: String,
    /// Money already received on the bill; the edited bill counts it as paid.
    pub paid_before: Paise,
    /// UPI printed on it as a QR and not seen yet, and its UPI ID. Editing the bill stops
    /// waiting for it: the edited bill is printed with a new QR, and the old bill's must not
    /// be paid.
    pub waiting: Paise,
    pub waiting_upi: Option<i64>,
    /// Why it cannot be edited, in plain words. `None` when it can.
    pub blocked: Option<String>,
}

/// An edited bill: the same number, and money given back when it now costs less.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditResult {
    pub sale: crate::sales::FinalizedSale,
    pub given_back: Vec<(PaymentMode, Paise)>,
}

fn edit_check(conn: &Connection, invoice_id: i64) -> StoreResult<EditCheck> {
    let p = preview(conn, invoice_id)?;
    let (date, edited_into): (String, Option<i64>) =
        conn.query_row("SELECT date, edited_into FROM sales_invoices WHERE id = ?1", [invoice_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    // A QR bill whose money is in edits like any other (the money is on the bill's payments).
    let (waiting, waiting_upi): (i64, Option<i64>) =
        conn.query_row("SELECT COALESCE(SUM(left_to_settle), 0), MAX(upi_id) FROM upi_waits WHERE invoice_id = ?1 AND status = 'waiting'", [invoice_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let paid_before = p.refund_total();
    // The owner edits any time (the owner, 2026-11-26), until the quarter's Composition tax
    // is paid; the cancel checks say what else stops it.
    let blocked = if edited_into.is_some() {
        Some("This is an old version of an edited bill.".to_string())
    } else if quarter_paid(conn, &date)? {
        Some("The Composition tax for this bill's quarter is already paid, so it cannot be edited. Use Returns & exchanges, which makes a credit note.".into())
    } else {
        p.blocked.map(|b| b.replace("cancelled here", "edited").replace("cannot be cancelled", "cannot be edited").replace("already cancelled", "cancelled, so it cannot be edited"))
    };
    Ok(EditCheck { number: p.number, paid_before, waiting: Paise(waiting), waiting_upi, blocked })
}

impl Store {
    /// Whether the owner can edit this bill, and what was paid on it already.
    pub fn edit_check(&self, invoice_id: i64) -> StoreResult<EditCheck> {
        edit_check(self.conn(), invoice_id)
    }

    /// The bill's items, prices, discounts and customer, to change on New bill.
    pub fn cart_for_edit(&self, invoice_id: i64) -> StoreResult<crate::sales::Cart> {
        if let Some(why) = edit_check(self.conn(), invoice_id)?.blocked {
            return invalid(why);
        }
        cart_of(self.conn(), invoice_id, false)
    }

    /// The owner edits a bill (the owner, 2026-11-26): the bill keeps its number and date, its
    /// old version is kept as "(edit n)", cancelled and pointing at the new one. What was paid
    /// counts on the new version; `co.payments` is only the difference, and money is given
    /// back the way it came in when the bill now costs less. One transaction.
    pub fn edit_bill(&mut self, owner: &User, invoice_id: i64, cart: &crate::sales::Cart, co: &crate::sales::Checkout, reason: &str) -> StoreResult<EditResult> {
        use crate::sales::{KeptNumber, OwnerOverride, prepare_sale, write_sale_as};
        if !owner.is_owner() {
            return Err(StoreError::NeedsApproval("editing a bill".into()));
        }
        if !cart.credits.is_empty() {
            return invalid("An edited bill cannot use exchange credit");
        }
        let check = edit_check(self.conn(), invoice_id)?;
        if let Some(why) = check.blocked {
            return invalid(why);
        }
        let reason = if reason.trim().is_empty() { "Bill corrected".to_string() } else { reason.trim().to_string() };
        let (number, fy, date, return_by, exchange_by, cashier_id): (String, String, String, Option<String>, Option<String>, i64) = self.conn().query_row(
            "SELECT number, fy, date, return_by, exchange_by, cashier_id FROM sales_invoices WHERE id = ?1",
            [invoice_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )?;
        let paid_before = check.paid_before;
        let day = today();
        self.tx(|tx| {
            // The old version: kept, cancelled, renamed so the number moves to the new one.
            let n: i64 = tx.query_row("SELECT COUNT(*) FROM sales_invoices WHERE number LIKE ?1", [format!("{number} (edit %")], |r| r.get(0))?;
            let old_name = format!("{number} (edit {})", n + 1);
            tx.execute(
                "UPDATE sales_invoices SET status = 'cancelled', number = ?1, cancelled_at = ?2, cancelled_by = ?3, cancel_reason = ?4 WHERE id = ?5 AND status = 'final'",
                params![old_name, now_string(), owner.id, format!("Edited: {reason}"), invoice_id],
            )?;
            let memo = format!("Bill {number} edited");
            let money = paid_parts(tx, invoice_id)?;
            let mut j = reverse_bill(tx, owner, invoice_id, &memo, &reason, true)?;
            // What was paid stays paid: it is held for the new version, not handed back (what
            // an earlier edit carried is held already).
            for (_, account, _, amount, was_carried) in &money {
                if !was_carried {
                    j.debit(account, *amount, &memo);
                    j.credit(acct::CUSTOMER_ADVANCES, *amount, &memo);
                }
            }
            post_journal(tx, day, "sale_edit", invoice_id, &memo, Some(owner.id), &j)?;

            // The new version, under the same number and date.
            let total = crate::sales::preview_on(tx, cart)?.totals.grand_total;
            let applied = paid_before.min(total);
            let co = crate::sales::Checkout {
                advance_applied: applied,
                stock_override: Some(OwnerOverride { owner: owner.clone(), reason: format!("Bill edited: {reason}") }),
                tailoring_order_id: None,
                ..co.clone()
            };
            let prepared = prepare_sale(tx, cart, &co, false, None)?;
            let keep = KeptNumber { number: number.clone(), fy, date, return_by, exchange_by: exchange_by.unwrap_or_default() };
            let sale = write_sale_as(tx, owner, cart, &co, &prepared, Some(&keep))?;
            tx.execute("UPDATE sales_invoices SET cashier_id = ?1, edit_of = ?2 WHERE id = ?3", params![cashier_id, invoice_id, sale.invoice_id])?;
            tx.execute("UPDATE sales_invoices SET edited_into = ?1 WHERE id = ?2", params![sale.invoice_id, invoice_id])?;

            // It now costs less than was paid: the rest goes back the way it came in, last
            // payment first.
            let mut given_back = Vec::new();
            let mut rest = paid_before - applied;
            let customer_id: Option<i64> = tx.query_row("SELECT customer_id FROM sales_invoices WHERE id = ?1", [sale.invoice_id], |r| r.get(0))?;
            for (mode, account, upi, amount, _) in &money {
                if rest.0 <= 0 {
                    break;
                }
                let back = rest.min(*amount);
                rest -= back;
                let note = format!("{memo}: money given back");
                crate::bank::record_payment(
                    tx,
                    &crate::bank::Pay {
                        incoming: false,
                        party_type: if customer_id.is_some() { "customer" } else { "none" },
                        party_id: customer_id,
                        mode: *mode,
                        account,
                        upi_id: *upi,
                        amount: back,
                        date: day,
                        doc_type: "sale_edit",
                        doc_id: sale.invoice_id,
                        note: &note,
                        user_id: owner.id,
                        utr: "",
                    },
                )?;
                let mut j = Journal::new();
                j.debit(acct::CUSTOMER_ADVANCES, back, &note).credit(account, back, &note);
                post_journal(tx, day, "sale_edit", sale.invoice_id, &note, Some(owner.id), &j)?;
                match given_back.iter_mut().find(|(m, _)| m == mode) {
                    Some((_, a)) => *a += back,
                    None => given_back.push((*mode, back)),
                }
            }
            let old_total = check_total(tx, invoice_id)?;
            audit(tx, Some(owner.id), "sale.edit", "sale", Some(sale.invoice_id), &format!("{number} was {} now {} (old version {old_name}) | {reason}", old_total.to_plain(), sale.total.to_plain()))?;
            Ok(EditResult { sale, given_back })
        })
    }

    /// The versions a bill had before the owner edited it, newest first: (old number, when,
    /// by whom, its total, why).
    pub fn bill_edits(&self, invoice_id: i64) -> StoreResult<Vec<(String, String, String, Paise, String)>> {
        let mut out = Vec::new();
        let mut at = invoice_id;
        loop {
            let prev: Option<i64> = self.conn().query_row("SELECT edit_of FROM sales_invoices WHERE id = ?1", [at], |r| r.get(0)).optional()?.flatten();
            let Some(prev) = prev else { break };
            out.push(self.conn().query_row(
                "SELECT i.number, COALESCE(i.cancelled_at, ''), COALESCE(u.name, ''), i.total, i.cancel_reason FROM sales_invoices i LEFT JOIN users u ON u.id = i.cancelled_by WHERE i.id = ?1",
                [prev],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, Paise(r.get(3)?), r.get::<_, String>(4)?.trim_start_matches("Edited: ").to_string())),
            )?);
            at = prev;
        }
        Ok(out)
    }
}

fn check_total(conn: &Connection, invoice_id: i64) -> StoreResult<Paise> {
    Ok(Paise(conn.query_row("SELECT total FROM sales_invoices WHERE id = ?1", [invoice_id], |r| r.get(0))?))
}
