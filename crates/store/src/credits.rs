//! Exchange credit kept with its credit note (Returns PRD §6; the owner, 2026-11-26).
//!
//! An exchange makes a credit note (CN/…), and a return without a bill an NB/… note; either
//! is a credit for goods, never money. The credit is saved here, so it is never lost when the
//! app closes or the counter changes hands: it waits on Returns & exchanges until a new bill
//! uses it. A new bill that uses it lists the returned items and takes the credit off what the
//! customer pays. What the bill does not use stays as the named customer's credit; a walk-in
//! customer must take goods worth at least the credit. An exchange whose credit is still
//! unused can be undone: its items go back to the customer as sold on the first bill.

use retail_domain::accounting::{Journal, acct};
use retail_domain::{Paise, Qty};
use rusqlite::{Connection, OptionalExtension, params};

use crate::clock::{fmt_date, now_string, today};
use crate::posting::{MovementRef, audit, load_position, post_journal, stock_out};
use crate::setup::User;
use crate::{Store, StoreError, StoreResult, invalid};

/// One credit with something left on it, or (for a bill) the part a bill used.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OpenCredit {
    pub id: i64,
    /// CN/2026-27/0001 or NB/2026-27/0001.
    pub number: String,
    pub date: String,
    pub amount: Paise,
    pub used: Paise,
    pub customer_id: Option<i64>,
    pub customer_name: String,
    pub customer_phone: String,
    /// The bill the items came from ("" for a return without a bill).
    pub from_bill: String,
    /// What came back, e.g. "Kurti Teal M × 1, Dupatta Red".
    pub items: String,
    /// True for an exchange whose credit is still unused (a return without a bill is the
    /// owner's decision and is not undone here).
    pub can_undo: bool,
    /// open, used, or undone.
    pub status: String,
}

impl OpenCredit {
    pub fn left(&self) -> Paise {
        self.amount - self.used
    }
}

/// Saves the credit of an exchange or a return without a bill, in the same transaction.
pub(crate) fn create_credit(tx: &Connection, source: &str, source_id: i64, number: &str, amount: Paise, customer_id: Option<i64>) -> StoreResult<i64> {
    tx.execute(
        "INSERT INTO store_credits(source, source_id, number, date, amount, customer_id, status, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![source, source_id, number, fmt_date(today()), amount.0, customer_id, if amount.0 > 0 { "open" } else { "used" }, now_string()],
    )?;
    Ok(tx.last_insert_rowid())
}

const CREDIT_SELECT: &str = "
    SELECT c.id, c.number, c.date, c.amount, c.used, c.customer_id, COALESCE(cu.name, ''), COALESCE(cu.phone, ''), c.source, c.source_id, c.status
    FROM store_credits c LEFT JOIN customers cu ON cu.id = c.customer_id";

fn load(conn: &Connection, sql_where: &str, args: impl rusqlite::Params) -> StoreResult<Vec<OpenCredit>> {
    let mut st = conn.prepare(&format!("{CREDIT_SELECT} {sql_where}"))?;
    let raw: Vec<(OpenCredit, String, i64, String)> = st
        .query_map(args, |r| {
            Ok((
                OpenCredit {
                    id: r.get(0)?,
                    number: r.get(1)?,
                    date: r.get(2)?,
                    amount: Paise(r.get(3)?),
                    used: Paise(r.get(4)?),
                    customer_id: r.get(5)?,
                    customer_name: r.get(6)?,
                    customer_phone: r.get(7)?,
                    ..Default::default()
                },
                r.get::<_, String>(8)?,
                r.get::<_, i64>(9)?,
                r.get::<_, String>(10)?,
            ))
        })?
        .collect::<Result<_, _>>()?;
    let mut out = Vec::with_capacity(raw.len());
    for (mut c, source, sid, status) in raw {
        c.status = status.clone();
        if source == "return" {
            c.from_bill = conn
                .query_row("SELECT i.number FROM sales_returns r JOIN sales_invoices i ON i.id = r.invoice_id WHERE r.id = ?1", [sid], |r| r.get(0))
                .optional()?
                .unwrap_or_default();
            let mut st = conn.prepare(
                "SELECT COALESCE(l.description, ''), rl.qty FROM sales_return_lines rl LEFT JOIN sales_lines l ON l.id = rl.invoice_line_id WHERE rl.return_id = ?1 ORDER BY rl.id",
            )?;
            let items: Vec<String> = st.query_map([sid], |r| Ok((r.get::<_, String>(0)?, Qty(r.get(1)?))))?.map(|x| x.map(|(d, q)| item_words(&d, q))).collect::<Result<_, _>>()?;
            c.items = items.join(", ");
            c.can_undo = status == "open" && c.used.is_zero();
        } else {
            let (desc, q, name, phone): (String, i64, String, String) = conn.query_row(
                "SELECT COALESCE((SELECT p.name || CASE WHEN v.size != '' THEN ' ' || v.size ELSE '' END || CASE WHEN v.color != '' THEN ' ' || v.color ELSE '' END
                         FROM variants v JOIN products p ON p.id = v.product_id WHERE v.id = n.variant_id), ''), n.qty, n.customer_name, n.customer_phone
                 FROM no_bill_returns n WHERE n.id = ?1",
                [sid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
            c.items = item_words(&desc, Qty(q));
            if c.customer_name.is_empty() {
                c.customer_name = name;
                c.customer_phone = phone;
            }
        }
        out.push(c);
    }
    Ok(out)
}

fn item_words(desc: &str, q: Qty) -> String {
    if q == Qty::ONE { desc.to_string() } else { format!("{desc} × {q}") }
}

fn open_one(conn: &Connection, id: i64) -> StoreResult<OpenCredit> {
    load(conn, "WHERE c.id = ?1", [id])?.into_iter().next().ok_or_else(|| StoreError::NotFound("Credit".into()))
}

/// What credit was used on each bill, for the bill and its print.
pub(crate) fn used_on_bill(conn: &Connection, invoice_id: i64) -> StoreResult<Vec<OpenCredit>> {
    let mut st = conn.prepare("SELECT credit_id, SUM(amount) FROM store_credit_uses WHERE invoice_id = ?1 GROUP BY credit_id ORDER BY MIN(id)")?;
    let uses: Vec<(i64, i64)> = st.query_map([invoice_id], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
    let mut out = Vec::new();
    for (cid, amount) in uses {
        let mut c = open_one(conn, cid)?;
        // On a bill, `used` is what this bill took of it.
        c.used = Paise(amount);
        c.can_undo = false;
        out.push(c);
    }
    Ok(out)
}

/// Checks the credits on a cart and works out what the bill uses of them: (credits, used,
/// left over). `total` is the bill total.
pub(crate) fn plan_use(conn: &Connection, ids: &[i64], total: Paise) -> StoreResult<(Vec<OpenCredit>, Paise, Paise)> {
    let mut credits = Vec::new();
    for id in ids {
        if credits.iter().any(|c: &OpenCredit| c.id == *id) {
            continue;
        }
        let c = open_one(conn, *id)?;
        let status: String = conn.query_row("SELECT status FROM store_credits WHERE id = ?1", [id], |r| r.get(0))?;
        if status != "open" || c.left().0 <= 0 {
            return invalid(format!("The credit of {} is already used or undone", c.number));
        }
        credits.push(c);
    }
    let available: Paise = credits.iter().map(|c| c.left()).sum();
    let used = available.min(total);
    Ok((credits, used, available - used))
}

/// Records what a bill used of its credits, oldest first; the rest stays on the customer.
pub(crate) fn apply(tx: &Connection, invoice_id: i64, credits: &[OpenCredit], used: Paise, customer_id: Option<i64>) -> StoreResult<()> {
    let mut rest = used;
    for c in credits {
        let take = c.left().min(rest);
        rest -= take;
        if take.0 > 0 {
            tx.execute(
                "INSERT INTO store_credit_uses(credit_id, invoice_id, amount, at) VALUES (?1, ?2, ?3, ?4)",
                params![c.id, invoice_id, take.0, now_string()],
            )?;
        }
        tx.execute(
            "UPDATE store_credits SET used = used + ?1, status = CASE WHEN used + ?1 >= amount THEN 'used' ELSE 'open' END,
                 customer_id = COALESCE(customer_id, ?2) WHERE id = ?3",
            params![take.0, customer_id, c.id],
        )?;
    }
    Ok(())
}

impl Store {
    /// Credits with something left, for one customer or (with `None`) all of them, newest first.
    pub fn open_credits(&self, customer_id: Option<i64>) -> StoreResult<Vec<OpenCredit>> {
        match customer_id {
            Some(id) => load(self.conn(), "WHERE c.status = 'open' AND c.customer_id = ?1 ORDER BY c.id DESC", [id]),
            None => load(self.conn(), "WHERE c.status = 'open' ORDER BY c.id DESC", []),
        }
    }

    /// One credit, whatever its state.
    pub fn store_credit(&self, id: i64) -> StoreResult<OpenCredit> {
        open_one(self.conn(), id)
    }

    /// The credit made by an exchange credit note or a return without a bill, by its number.
    pub fn credit_by_number(&self, number: &str) -> StoreResult<Option<OpenCredit>> {
        let id: Option<i64> = self.conn().query_row("SELECT id FROM store_credits WHERE number = ?1", [number], |r| r.get(0)).optional()?;
        id.map(|id| open_one(self.conn(), id)).transpose()
    }

    /// The credit a bill used, to show on it and print.
    pub fn credits_on_bill(&self, invoice_id: i64) -> StoreResult<Vec<OpenCredit>> {
        used_on_bill(self.conn(), invoice_id)
    }

    /// Undoes an exchange whose credit is still unused: the items go back to the customer as
    /// sold on the first bill, the credit note is marked undone, and the books return to how
    /// they were. One transaction.
    pub fn undo_exchange(&mut self, user: &User, credit_id: i64) -> StoreResult<String> {
        let c = open_one(self.conn(), credit_id)?;
        let (source, rid, status): (String, i64, String) =
            self.conn().query_row("SELECT source, source_id, status FROM store_credits WHERE id = ?1", [credit_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        if source != "return" {
            return invalid("A return without a bill cannot be undone here");
        }
        if status == "undone" {
            return invalid(format!("{} is already undone", c.number));
        }
        // A credit of nothing (the whole return came off the customer's dues) is "used" with
        // nothing used, and can still be undone.
        if !c.used.is_zero() {
            return invalid(format!("Part of the credit of {} is already used on a bill, so the exchange cannot be undone", c.number));
        }
        let (taxable, cgst, sgst, igst, round_off, total, destination): (i64, i64, i64, i64, i64, i64, String) = self.conn().query_row(
            "SELECT taxable, cgst, sgst, igst, round_off, total, destination FROM sales_returns WHERE id = ?1",
            [rid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
        )?;
        let lines: Vec<(Option<i64>, i64, i64, String)> = {
            let mut st = self.conn().prepare(
                "SELECT rl.variant_id, rl.qty, rl.cost, COALESCE(l.description, '') FROM sales_return_lines rl LEFT JOIN sales_lines l ON l.id = rl.invoice_line_id WHERE rl.return_id = ?1",
            )?;
            st.query_map([rid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?
        };
        // What the exchange took off the customer's dues comes back on them.
        let off_dues: i64 = self.conn().query_row(&format!("SELECT {} FROM sales_returns r WHERE r.id = ?1", crate::returns::off_dues_sql("r")), [rid], |r| r.get(0))?;
        let on_shelf = destination == "available";
        if on_shelf {
            for (vid, q, _, desc) in &lines {
                if let Some(vid) = vid {
                    if load_position(self.conn(), *vid)?.qty < Qty(*q) {
                        return invalid(format!("{desc} is no longer in stock (sold again?), so the exchange cannot be undone"));
                    }
                }
            }
        } else {
            let moved: bool = self.conn().query_row(
                "SELECT EXISTS(SELECT 1 FROM held_stock h WHERE h.return_id = ?1 AND (h.resolved_at IS NOT NULL OR EXISTS(SELECT 1 FROM held_stock_moves m WHERE m.held_id = h.id)))",
                [rid],
                |r| r.get(0),
            )?;
            if moved {
                return invalid("The returned items were already moved on from where they were held, so the exchange cannot be undone");
            }
        }
        let day = today();
        self.tx(|tx| {
            let memo = format!("Exchange {} undone", c.number);
            let mut j = Journal::new();
            // The credit note's sale side, back as it was.
            j.credit(acct::SALES_RETURNS, Paise(taxable), &memo);
            j.credit(acct::OUTPUT_CGST, Paise(cgst), &memo);
            j.credit(acct::OUTPUT_SGST, Paise(sgst), &memo);
            j.credit(acct::OUTPUT_IGST, Paise(igst), &memo);
            j.credit(acct::ROUND_OFF, Paise(round_off), &memo);
            j.debit(acct::CUSTOMER_ADVANCES, Paise(total - off_dues), &memo);
            j.debit(acct::RECEIVABLES, Paise(off_dues), &memo);
            tx.execute(
                &format!("DELETE FROM payments WHERE id IN (SELECT p.id FROM payments p WHERE p.doc_type = 'due_receipt' AND p.doc_id = ?1 AND {})", crate::reports::SET_AGAINST_DUES),
                [rid],
            )?;
            // The goods leave again, as sold.
            let mref = MovementRef { kind: "return_undo", doc_type: "sales_return", doc_id: rid, user_id: Some(user.id), reason: &memo };
            let mut cogs = Paise::ZERO;
            let mut held = Paise::ZERO;
            for (vid, q, cost, _) in &lines {
                let Some(vid) = vid else { continue };
                if on_shelf {
                    cogs += stock_out(tx, *vid, Qty(*q), &mref)?;
                } else {
                    held += Paise(*cost);
                    cogs += Paise(*cost);
                }
            }
            if !on_shelf {
                tx.execute("DELETE FROM held_stock WHERE return_id = ?1", [rid])?;
            }
            j.debit(acct::COGS, cogs, &memo);
            j.credit(acct::INVENTORY, cogs - held, &memo);
            j.credit(acct::STOCK_HELD, held, &memo);
            post_journal(tx, day, "return_undo", rid, &memo, Some(user.id), &j)?;
            // The credit note keeps its number, marked undone with nothing on it, so its
            // items can be returned again later.
            let detail: Vec<String> = lines.iter().map(|(v, q, cost, d)| format!("{d} (variant {v:?}) qty={} cost={}", Qty(*q), Paise(*cost).to_plain())).collect();
            tx.execute("DELETE FROM sales_return_lines WHERE return_id = ?1", [rid])?;
            tx.execute(
                "UPDATE sales_returns SET total = 0, taxable = 0, cgst = 0, sgst = 0, igst = 0, round_off = 0, cost = 0, undone_at = ?1 WHERE id = ?2",
                params![now_string(), rid],
            )?;
            tx.execute("UPDATE store_credits SET status = 'undone', undone_at = ?1, undone_by = ?2 WHERE id = ?3", params![now_string(), user.id, credit_id])?;
            audit(tx, Some(user.id), "sale.exchange_undo", "sales_return", Some(rid), &format!("{} amount={} | {}", c.number, Paise(total).to_plain(), detail.join("; ")))?;
            Ok(c.number.clone())
        })
    }
}

/// Credit from exchanges made before credits were saved: bills that used credit since, and
/// credit handed back in cash, used them up oldest first; the rest is open.
pub(crate) fn seed_from_history(tx: &Connection) -> StoreResult<()> {
    // (created_at, kind, id, amount): kind 0 = credit made, 1 = used on a bill, 2 = handed back.
    let mut events: Vec<(String, u8, i64, i64)> = Vec::new();
    let mut st = tx.prepare("SELECT created_at, id, total FROM sales_returns WHERE settlement = 'exchange_credit' AND total > 0")?;
    events.extend(st.query_map([], |r| Ok((r.get::<_, String>(0)?, 0u8, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))?.collect::<Result<Vec<_>, _>>()?);
    drop(st);
    let mut st = tx.prepare("SELECT created_at, id, total FROM no_bill_returns WHERE total > 0")?;
    events.extend(st.query_map([], |r| Ok((r.get::<_, String>(0)?, 3u8, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))?.collect::<Result<Vec<_>, _>>()?);
    drop(st);
    let mut st = tx.prepare("SELECT created_at, id, advance_applied FROM sales_invoices WHERE advance_applied > 0 AND tailoring_order_id IS NULL AND status = 'final'")?;
    events.extend(st.query_map([], |r| Ok((r.get::<_, String>(0)?, 1u8, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))?.collect::<Result<Vec<_>, _>>()?);
    drop(st);
    let mut st = tx.prepare("SELECT created_at, id, amount FROM payments WHERE doc_type = 'exchange_refund' AND direction = 'out'")?;
    events.extend(st.query_map([], |r| Ok((r.get::<_, String>(0)?, 2u8, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))?.collect::<Result<Vec<_>, _>>()?);
    drop(st);
    // Credits made at the same moment come before what uses them.
    events.sort_by(|a, b| a.0.cmp(&b.0).then((a.1 % 3).cmp(&(b.1 % 3))));
    // (credit id, left)
    let mut open: Vec<(i64, i64)> = Vec::new();
    for (at, kind, id, amount) in events {
        match kind {
            0 | 3 => {
                let (number, date, customer): (String, String, Option<i64>) = if kind == 0 {
                    tx.query_row(
                        "SELECT r.number, r.date, i.customer_id FROM sales_returns r JOIN sales_invoices i ON i.id = r.invoice_id WHERE r.id = ?1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )?
                } else {
                    tx.query_row(
                        "SELECT n.number, n.date, (SELECT c.id FROM customers c WHERE c.phone = n.customer_phone AND n.customer_phone != '') FROM no_bill_returns n WHERE n.id = ?1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )?
                };
                tx.execute(
                    "INSERT INTO store_credits(source, source_id, number, date, amount, customer_id, status, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'open', ?7)",
                    params![if kind == 0 { "return" } else { "no_bill" }, id, number, date, amount, customer, at],
                )?;
                open.push((tx.last_insert_rowid(), amount));
            }
            _ => {
                let mut rest = amount;
                for (cid, left) in open.iter_mut().filter(|(_, l)| *l > 0) {
                    if rest == 0 {
                        break;
                    }
                    let take = (*left).min(rest);
                    *left -= take;
                    rest -= take;
                    tx.execute(
                        "INSERT INTO store_credit_uses(credit_id, invoice_id, amount, at) VALUES (?1, ?2, ?3, ?4)",
                        params![*cid, if kind == 1 { Some(id) } else { None }, take, at],
                    )?;
                    tx.execute("UPDATE store_credits SET used = used + ?1 WHERE id = ?2", params![take, *cid])?;
                }
            }
        }
    }
    tx.execute("UPDATE store_credits SET status = 'used' WHERE used >= amount", [])?;
    Ok(())
}

/// A return, exchange, or return without a bill that was done, for the list on Returns &
/// exchanges (the user, 2026-11-27: earlier ones could not be seen).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReturnDone {
    /// The credit note (CN/…) or no-bill return (NB/…).
    pub number: String,
    pub date: String,
    /// "Exchange", "Return", or "Without a bill".
    pub kind: String,
    /// The bill the items came from, and its id ("" and `None` without a bill).
    pub bill: String,
    pub invoice_id: Option<i64>,
    pub customer: String,
    /// What came back, e.g. "Nitro T-Shirt 732 XL".
    pub items: String,
    pub amount: Paise,
    /// What became of the money: "Refunded in cash", "Taken off dues", "Credit used",
    /// "₹… left", "Credit waiting", "Undone"; for a refund or credit, part of it may have
    /// come off the customer's dues first ([`ReturnDone::off_dues`]).
    pub outcome: String,
    pub undone: bool,
    /// Credit still waiting for a new bill.
    pub waiting: bool,
    /// The bills its credit went on, e.g. "INV/2026-27/0006".
    pub used_on: String,
    /// What it took off the customer's dues instead of refunding or giving as credit: the
    /// bill was not fully paid (all of it when the outcome is "Taken off dues").
    pub off_dues: Paise,
}

impl Store {
    /// Returns, exchanges and returns without a bill since `from` (all when `None`), newest
    /// first, at most `limit`.
    pub fn returns_done(&self, from: Option<time::Date>, limit: i64) -> StoreResult<Vec<ReturnDone>> {
        self.returns_listed(from, limit, None)
    }

    /// What came back from one bill, newest first, with what became of the money: for the
    /// bill's own window.
    pub fn returns_of_bill(&self, invoice_id: i64) -> StoreResult<Vec<ReturnDone>> {
        self.returns_listed(None, 100, Some(invoice_id))
    }

    fn returns_listed(&self, from: Option<time::Date>, limit: i64, bill: Option<i64>) -> StoreResult<Vec<ReturnDone>> {
        let c = self.conn();
        let mut st = c.prepare(&format!(
            "SELECT * FROM (
                SELECT 'bill', r.id, r.number, r.date, r.kind, i.number, i.id, i.customer_name, r.total, r.settlement, r.refund_mode, r.undone_at IS NOT NULL, r.created_at, {off}
                FROM sales_returns r JOIN sales_invoices i ON i.id = r.invoice_id
                WHERE i.tailoring_order_id IS NULL AND (?1 IS NULL OR r.date >= ?1) AND (?3 IS NULL OR i.id = ?3)
                UNION ALL
                SELECT 'no_bill', n.id, n.number, n.date, 'no_bill', '', NULL, n.customer_name, n.total, 'exchange_credit', '', 0, n.created_at, 0
                FROM no_bill_returns n WHERE (?1 IS NULL OR n.date >= ?1) AND ?3 IS NULL)
             ORDER BY 13 DESC LIMIT ?2",
            off = crate::returns::off_dues_sql("r")
        ))?;
        type Raw = (String, i64, String, String, String, String, Option<i64>, String, i64, String, String, bool, i64);
        let raw: Vec<Raw> = st
            .query_map(params![from.map(fmt_date), limit, bill], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?, r.get(13)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut out = Vec::with_capacity(raw.len());
        for (source, sid, number, date, kind, bill, invoice_id, customer, total, settlement, refund_mode, undone, off) in raw {
            let off = Paise(off);
            let credit = load(c, &format!("WHERE c.source = '{}' AND c.source_id = ?1", if source == "bill" { "return" } else { "no_bill" }), [sid])?.into_iter().next();
            let items = match &credit {
                Some(cr) => cr.items.clone(),
                None => {
                    let mut st = c.prepare(
                        "SELECT COALESCE(l.description, ''), rl.qty FROM sales_return_lines rl LEFT JOIN sales_lines l ON l.id = rl.invoice_line_id WHERE rl.return_id = ?1 ORDER BY rl.id",
                    )?;
                    let words: Vec<String> = st.query_map([sid], |r| Ok((r.get::<_, String>(0)?, Qty(r.get(1)?))))?.map(|x| x.map(|(d, q)| item_words(&d, q))).collect::<Result<_, _>>()?;
                    words.join(", ")
                }
            };
            // An undone exchange keeps what it was worth on its credit (its note is zeroed).
            let amount = Paise(if undone { credit.as_ref().map_or(total, |cr| cr.amount.0) } else { total });
            let mut waiting = false;
            let mut used_on = String::new();
            let outcome = if undone {
                "Undone".to_string()
            } else if settlement == "reduce_dues" || (off.0 > 0 && off >= Paise(total)) {
                "Taken off dues".to_string()
            } else if settlement == "refund" {
                let how = retail_domain::accounting::PaymentMode::parse(&refund_mode).map(|m| m.label().to_lowercase()).unwrap_or_else(|| "money".into());
                format!("Refunded in {how}")
            } else {
                match &credit {
                    Some(cr) => {
                        let mut st = c.prepare(
                            "SELECT i.number FROM store_credit_uses u JOIN sales_invoices i ON i.id = u.invoice_id WHERE u.credit_id = ?1 AND i.edited_into IS NULL GROUP BY i.id ORDER BY MIN(u.id)",
                        )?;
                        let bills: Vec<String> = st.query_map([cr.id], |r| r.get(0))?.collect::<Result<_, _>>()?;
                        let left = cr.left();
                        waiting = cr.status == "open" && left.0 > 0;
                        used_on = bills.join(", ");
                        match (bills.is_empty(), waiting) {
                            (true, _) => "Credit waiting".to_string(),
                            (false, false) => "Credit used".to_string(),
                            (false, true) => format!("{} left", left.format_inr()),
                        }
                    }
                    None => "Exchange credit".to_string(),
                }
            };
            let kind = match kind.as_str() {
                "exchange" => "Exchange",
                "no_bill" => "Without a bill",
                _ => "Return",
            };
            out.push(ReturnDone { number, date, kind: kind.into(), bill, invoice_id, customer, items, amount, outcome, undone, waiting, used_on, off_dues: off });
        }
        Ok(out)
    }
}
