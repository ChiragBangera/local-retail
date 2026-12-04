//! The tailoring business, kept apart from the shop (Tailoring module §9, the user,
//! 2026-11-26).
//!
//! Tailoring is a separate business with its own name (on its bills) and its own accountant.
//! It keeps its own book: every entry for it is posted to the tailoring book, which balances
//! on its own and is never in the shop's books, reports or GST. Its bills have their own
//! number series and no GST. Its cash is kept apart from the shop drawer. Its customer dues
//! are its own.
//!
//! The one place the two meet is money that lands in the shop's UPI or bank account (the
//! shop's QR is used for both): the tailoring book shows it as "Tailoring money in the shop's
//! account" and the shop's book as "Money held for tailoring", one entry in each.

use retail_domain::Paise;
use retail_domain::accounting::{AccountKind, Journal, PaymentMode, acct};
use rusqlite::{Connection, OptionalExtension, params};
use time::Date;

use crate::clock::{fmt_date, now_string, today};
use crate::posting::{TAILORING_BOOK, audit, post_journal, post_journal_in};
use crate::reports::{ProfitLoss, StatementLine};
use crate::sales::InvoiceSummary;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// SQL: payment `p` belongs to tailoring: advances and their refunds, money on a stitching
/// bill or its cancellation, dues collected, pay to the cutters and tailors, and tailoring
/// cash moved.
pub(crate) const TAILORING_PAYMENT: &str = "(p.doc_type IN ('tailoring_advance', 'tailoring_refund', 'tailoring_due', 'worker_payment', 'tailoring_cash')
    OR (p.doc_type IN ('sale', 'sale_cancel') AND EXISTS (SELECT 1 FROM sales_invoices ti WHERE ti.id = p.doc_id AND ti.tailoring_order_id IS NOT NULL)))";

/// The tailoring business's name and details, printed on its bills.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TailoringBusiness {
    /// Empty until the owner names it; bills then carry the shop's name.
    pub name: String,
    pub phone: String,
    pub address: String,
    /// The shop's UPI ID tailoring takes money on (and prints as its QR); `None` for the
    /// shop's default.
    pub upi_id: Option<i64>,
}

/// Tailoring's money over a period, for the Tailoring screen only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TailoringMoney {
    /// Advances, bill payments and dues taken from customers, less money handed back.
    pub received: Paise,
    pub cash: Paise,
    pub upi: Paise,
    pub card: Paise,
    pub bank: Paise,
    /// Paid to cutters and tailors.
    pub paid_workers: Paise,
    /// Stitching bills made (delivered orders) and their total.
    pub bills: i64,
    pub billed: Paise,
    /// Orders booked in the period.
    pub orders: i64,
    /// Balances now (not only this period).
    pub cash_in_hand: Paise,
    /// Tailoring's money in the shop's UPI or bank account (negative: the shop paid more for
    /// tailoring than it holds).
    pub in_shop_account: Paise,
    pub workers_owed: Paise,
    pub customers_owe: Paise,
    pub advances_held: Paise,
}

/// A stitching bill with the order it was made for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StitchingBill {
    pub bill: InvoiceSummary,
    pub order_id: i64,
    pub order_number: String,
    /// Still to be paid on the bill.
    pub due_left: Paise,
}

/// A stitching bill not yet fully paid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StitchingDue {
    pub invoice_id: i64,
    pub number: String,
    pub date: String,
    pub customer: String,
    pub phone: String,
    pub order_number: String,
    pub left: Paise,
}

/// One line of the tailoring book, for its accountant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookLine {
    pub date: String,
    pub entry: i64,
    pub narration: String,
    pub account: String,
    pub debit: Paise,
    pub credit: Paise,
}

/// Where tailoring cash goes, or comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CashMove {
    /// The owner takes it home.
    ToOwner,
    /// Paid into the shop's bank account (held there for tailoring).
    ToBank,
    /// Put in the shop drawer (held there for tailoring).
    ToShop,
    /// Taken from the shop drawer into the tailoring cash (to pay a tailor, say).
    FromShop,
}

impl CashMove {
    pub fn at(i: i32) -> CashMove {
        match i {
            1 => CashMove::ToBank,
            2 => CashMove::ToShop,
            3 => CashMove::FromShop,
            _ => CashMove::ToOwner,
        }
    }
}

/// Balance of one account in the tailoring book (debit less credit).
pub(crate) fn balance(conn: &Connection, code: &str) -> StoreResult<Paise> {
    Ok(Paise(conn.query_row(
        "SELECT COALESCE(SUM(debit) - SUM(credit), 0) FROM journal_lines WHERE book = 'tailoring' AND account_code = ?1",
        [code],
        |r| r.get(0),
    )?))
}

/// The UPI ID tailoring takes money on: the one chosen for the payment, else the one set for
/// the tailoring business, else the shop's default.
pub(crate) fn tailoring_upi(conn: &Connection, chosen: Option<i64>) -> StoreResult<Option<i64>> {
    if chosen.is_some() {
        return Ok(chosen);
    }
    let set: Option<String> = conn.query_row("SELECT value FROM settings WHERE key = 'tailoring.upi_id'", [], |r| r.get(0)).optional()?;
    let id = set.and_then(|v| v.parse::<i64>().ok());
    // A UPI ID since removed falls back to the shop's default.
    Ok(match id {
        Some(id) if crate::bank::upi_by_id(conn, id).is_ok() => Some(id),
        _ => None,
    })
}

/// Money taken for tailoring. Cash goes to the tailoring cash. UPI, card or bank lands in the
/// shop's account (UPI on the chosen UPI ID, else tailoring's own), so the shop's book holds
/// it for tailoring (posted here) and the tailoring book debits "in the shop's account".
/// Returns the account the money moved in (for the payment row), its UPI ID, and the
/// tailoring book's account to debit.
#[allow(clippy::too_many_arguments)]
pub(crate) fn money_in(conn: &Connection, mode: PaymentMode, upi_id: Option<i64>, amount: Paise, day: Date, doc_type: &str, doc_id: i64, memo: &str, user: i64) -> StoreResult<(String, Option<i64>, &'static str)> {
    if mode == PaymentMode::Cash {
        return Ok((acct::TAILORING_CASH.to_string(), None, acct::TAILORING_CASH));
    }
    let upi_id = if mode == PaymentMode::Upi { tailoring_upi(conn, upi_id)? } else { None };
    let (account, upi) = crate::bank::money_account(conn, mode, upi_id, true)?;
    let memo = format!("Held for tailoring: {memo}");
    let mut j = Journal::new();
    j.debit(&account, amount, &memo).credit(acct::HELD_FOR_TAILORING, amount, &memo);
    post_journal(conn, day, doc_type, doc_id, &memo, Some(user), &j)?;
    Ok((account, upi, acct::HELD_BY_SHOP))
}

/// Money paid out for tailoring: from the tailoring cash, or from the shop's account against
/// what it holds for tailoring. With `drawer_if_short`, cash the tailoring cash does not have
/// comes from the shop drawer, against what the shop holds for tailoring (an advance taken by
/// UPI and handed back in cash). Returns as [`money_in`]; the tailoring book credits the third.
#[allow(clippy::too_many_arguments)]
pub(crate) fn money_out(conn: &Connection, mode: PaymentMode, amount: Paise, day: Date, doc_type: &str, doc_id: i64, memo: &str, user: i64, drawer_if_short: bool) -> StoreResult<(String, Option<i64>, &'static str)> {
    let short = mode == PaymentMode::Cash && drawer_if_short && balance(conn, acct::TAILORING_CASH)? < amount;
    if mode == PaymentMode::Cash && !short {
        return Ok((acct::TAILORING_CASH.to_string(), None, acct::TAILORING_CASH));
    }
    let (account, upi) = if short { (acct::CASH.to_string(), None) } else { crate::bank::money_account(conn, mode, None, false)? };
    let memo = format!("Paid for tailoring: {memo}");
    let mut j = Journal::new();
    j.debit(acct::HELD_FOR_TAILORING, amount, &memo).credit(&account, amount, &memo);
    post_journal(conn, day, doc_type, doc_id, &memo, Some(user), &j)?;
    Ok((account, upi, acct::HELD_BY_SHOP))
}

/// Tailoring cash below zero can only be cash that came from elsewhere: on 1.0.8 an advance
/// taken by UPI was handed back in cash with nothing in the tailoring cash. That cash came from
/// the shop drawer, so it is booked the way a refund is now: from the drawer, against what
/// the shop holds for tailoring. Runs once, with the 057 migration.
pub(crate) fn repair_short_cash(conn: &Connection) -> StoreResult<()> {
    let has_book: bool = conn.query_row("SELECT COUNT(*) > 0 FROM pragma_table_info('journal_lines') WHERE name = 'book'", [], |r| r.get(0))?;
    if !has_book {
        return Ok(());
    }
    let cash = balance(conn, acct::TAILORING_CASH)?;
    if !cash.is_negative() {
        return Ok(());
    }
    let amount = -cash;
    let day = today();
    let memo = "Cash handed back on a cancelled order, from the shop drawer";
    conn.execute(
        "INSERT INTO tailoring_cash_moves(date, how, amount, note, created_at, created_by) VALUES (?1, 'FromShop', ?2, ?3, ?4, NULL)",
        params![fmt_date(day), amount.0, memo, now_string()],
    )?;
    let id = conn.last_insert_rowid();
    let mut t = Journal::new();
    t.debit(acct::TAILORING_CASH, amount, memo).credit(acct::HELD_BY_SHOP, amount, memo);
    post_journal_in(conn, TAILORING_BOOK, day, "tailoring_cash", id, memo, None, &t)?;
    let mut s = Journal::new();
    s.debit(acct::HELD_FOR_TAILORING, amount, memo).credit(acct::CASH, amount, memo);
    post_journal(conn, day, "tailoring_cash", id, memo, None, &s)?;
    audit(conn, None, "tailoring.cash_repair", "tailoring_cash", Some(id), &amount.to_plain())
}

/// Still to be paid on each stitching bill: its due less tailoring dues collected on it.
const DUE_LEFT: &str = "(i.due - COALESCE((SELECT SUM(p.amount) FROM payments p WHERE p.doc_type = 'tailoring_due' AND p.doc_id = i.id), 0))";

/// Still to be paid on one stitching bill.
pub(crate) fn due_left(conn: &Connection, invoice_id: i64) -> StoreResult<Paise> {
    Ok(Paise(conn.query_row(&format!("SELECT {DUE_LEFT} FROM sales_invoices i WHERE i.id = ?1"), [invoice_id], |r| r.get(0))?))
}

/// What a stitching bill prints beyond a shop bill: the tailoring business and the order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StitchingDoc {
    pub business: TailoringBusiness,
    pub order_number: String,
    pub booked_on: String,
    pub trial_on: String,
    pub due_on: String,
    /// When the first advance was paid, if one was.
    pub advance_on: String,
    /// Collected on the bill after it was made (its dues), by mode.
    pub collected: Vec<(PaymentMode, Paise)>,
    pub due_left: Paise,
}

impl Store {
    /// The stitching part of a bill made in the tailoring book; `None` for a shop bill.
    pub fn stitching_doc(&self, invoice_id: i64) -> StoreResult<Option<StitchingDoc>> {
        let c = self.conn();
        let (book, order): (bool, Option<i64>) =
            c.query_row("SELECT tailoring_book = 1, tailoring_order_id FROM sales_invoices WHERE id = ?1", [invoice_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let (true, Some(order)) = (book, order) else { return Ok(None) };
        let o = self.tailoring_order(order)?;
        let advance_on: Option<String> =
            c.query_row("SELECT MIN(date) FROM payments WHERE doc_type = 'tailoring_advance' AND doc_id = ?1 AND direction = 'in'", [order], |r| r.get(0))?;
        let mut st = c.prepare("SELECT mode, SUM(amount) FROM payments WHERE doc_type = 'tailoring_due' AND doc_id = ?1 GROUP BY mode ORDER BY MIN(id)")?;
        let collected = st
            .query_map([invoice_id], |r| Ok((r.get::<_, String>(0)?, Paise(r.get(1)?))))?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter_map(|(m, a)| PaymentMode::parse(&m).map(|m| (m, a)))
            .collect();
        Ok(Some(StitchingDoc {
            business: self.tailoring_business()?,
            order_number: o.summary.number.clone(),
            booked_on: o.summary.booked_on.clone(),
            trial_on: o.summary.trial_on.clone(),
            due_on: o.summary.due_on.clone(),
            advance_on: advance_on.unwrap_or_default(),
            collected,
            due_left: due_left(c, invoice_id)?,
        }))
    }

    pub fn tailoring_business(&self) -> StoreResult<TailoringBusiness> {
        Ok(TailoringBusiness {
            name: self.setting("tailoring.name")?.unwrap_or_default(),
            phone: self.setting("tailoring.phone")?.unwrap_or_default(),
            address: self.setting("tailoring.address")?.unwrap_or_default(),
            upi_id: tailoring_upi(self.conn(), None)?,
        })
    }

    /// How an order's advance came in (the larger part, if it came in two ways), so it can be
    /// handed back the same way by default.
    pub fn advance_mode(&self, order_id: i64) -> StoreResult<Option<PaymentMode>> {
        let m: Option<String> = self
            .conn()
            .query_row(
                "SELECT mode FROM payments WHERE doc_type = 'tailoring_advance' AND doc_id = ?1 AND direction = 'in' GROUP BY mode ORDER BY SUM(amount) DESC LIMIT 1",
                [order_id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(m.as_deref().and_then(PaymentMode::parse))
    }

    /// The UPI ID tailoring takes money on, and prints as the QR on its bills.
    pub fn tailoring_upi(&self) -> StoreResult<Option<i64>> {
        tailoring_upi(self.conn(), None)
    }

    pub fn save_tailoring_business(&mut self, owner: &User, b: &TailoringBusiness) -> StoreResult<()> {
        require_owner(owner)?;
        if b.name.trim().is_empty() {
            return invalid("Enter the tailoring business's name");
        }
        self.set_setting("tailoring.name", &retail_domain::casing::proper(&b.name))?;
        self.set_setting("tailoring.phone", b.phone.trim())?;
        self.set_setting("tailoring.address", b.address.trim())?;
        self.set_setting("tailoring.upi_id", &b.upi_id.map(|i| i.to_string()).unwrap_or_default())?;
        let c = self.conn();
        audit(c, Some(owner.id), "tailoring.business", "setting", None, b.name.trim())
    }

    /// Balance of one account in the tailoring book.
    pub fn tailoring_balance(&self, code: &str) -> StoreResult<Paise> {
        balance(self.conn(), code)
    }

    /// Tailoring cash in hand.
    pub fn tailoring_cash(&self) -> StoreResult<Paise> {
        balance(self.conn(), acct::TAILORING_CASH)
    }

    pub fn tailoring_money(&self, from: Date, to: Date) -> StoreResult<TailoringMoney> {
        let c = self.conn();
        let (f, t) = (fmt_date(from), fmt_date(to));
        let mut m = TailoringMoney::default();
        let mut st = c.prepare(&format!(
            "SELECT p.mode, SUM(CASE WHEN p.direction = 'in' THEN p.amount ELSE -p.amount END) FROM payments p
             WHERE p.date BETWEEN ?1 AND ?2 AND p.doc_type != 'worker_payment' AND p.doc_type != 'tailoring_cash' AND {TAILORING_PAYMENT}
             GROUP BY p.mode"
        ))?;
        for row in st.query_map([&f, &t], |r| Ok((r.get::<_, String>(0)?, Paise(r.get(1)?))))? {
            let (mode, amount) = row?;
            match PaymentMode::parse(&mode) {
                Some(PaymentMode::Cash) => m.cash += amount,
                Some(PaymentMode::Upi) => m.upi += amount,
                Some(PaymentMode::Card) => m.card += amount,
                Some(PaymentMode::Bank) => m.bank += amount,
                None => {}
            }
            m.received += amount;
        }
        m.paid_workers = Paise(c.query_row(
            "SELECT COALESCE(SUM(amount), 0) FROM payments WHERE doc_type = 'worker_payment' AND date BETWEEN ?1 AND ?2",
            [&f, &t],
            |r| r.get(0),
        )?);
        (m.bills, m.billed) = c.query_row(
            "SELECT COUNT(*), COALESCE(SUM(total), 0) FROM sales_invoices WHERE tailoring_order_id IS NOT NULL AND status = 'final' AND date BETWEEN ?1 AND ?2",
            [&f, &t],
            |r| Ok((r.get(0)?, Paise(r.get(1)?))),
        )?;
        m.orders = c.query_row("SELECT COUNT(*) FROM tailoring_orders WHERE booked_on BETWEEN ?1 AND ?2", [&f, &t], |r| r.get(0))?;
        m.cash_in_hand = balance(c, acct::TAILORING_CASH)?;
        m.in_shop_account = balance(c, acct::HELD_BY_SHOP)?;
        m.workers_owed = -balance(c, acct::WORKER_PAYABLES)?;
        m.customers_owe = balance(c, acct::RECEIVABLES)?;
        m.advances_held = -balance(c, acct::CUSTOMER_ADVANCES)?;
        Ok(m)
    }

    /// Income and costs of the tailoring business, from its own book.
    pub fn tailoring_profit_and_loss(&self, from: Date, to: Date) -> StoreResult<ProfitLoss> {
        let lines = |kind: AccountKind| -> StoreResult<Vec<StatementLine>> {
            let sign = if kind.debit_normal() { 1 } else { -1 };
            let mut st = self.conn().prepare(
                "SELECT a.code, a.name, SUM(l.debit) - SUM(l.credit)
                 FROM journal_lines l JOIN journals j ON j.id = l.journal_id JOIN accounts a ON a.code = l.account_code
                 WHERE l.book = 'tailoring' AND a.kind = ?1 AND j.date BETWEEN ?2 AND ?3
                 GROUP BY a.code HAVING SUM(l.debit) != SUM(l.credit) ORDER BY a.code",
            )?;
            let rows = st.query_map(params![kind.as_str(), fmt_date(from), fmt_date(to)], |r| {
                Ok(StatementLine { code: r.get(0)?, name: r.get(1)?, amount: Paise(sign * r.get::<_, i64>(2)?) })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        };
        let income = lines(AccountKind::Income)?;
        let expenses = lines(AccountKind::Expense)?;
        let total_income: Paise = income.iter().map(|l| l.amount).sum();
        let total_expenses: Paise = expenses.iter().map(|l| l.amount).sum();
        Ok(ProfitLoss { income, expenses, total_income, total_expenses, profit: total_income - total_expenses })
    }

    /// Every line of the tailoring book in a period, in order, for its accountant.
    pub fn tailoring_book(&self, from: Date, to: Date) -> StoreResult<Vec<BookLine>> {
        let mut st = self.conn().prepare(
            "SELECT j.date, j.id, j.narration, a.name, l.debit, l.credit
             FROM journal_lines l JOIN journals j ON j.id = l.journal_id JOIN accounts a ON a.code = l.account_code
             WHERE l.book = 'tailoring' AND j.date BETWEEN ?1 AND ?2 ORDER BY j.date, j.id, l.id",
        )?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| {
            Ok(BookLine { date: r.get(0)?, entry: r.get(1)?, narration: r.get(2)?, account: r.get(3)?, debit: Paise(r.get(4)?), credit: Paise(r.get(5)?) })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Stitching bills, newest first, found by number, name or mobile.
    pub fn stitching_bills(&self, search: &str, limit: i64) -> StoreResult<Vec<StitchingBill>> {
        let bills = crate::sales::invoice_rows(self.conn(), search, None, None, limit, None, true, None)?;
        let mut out = Vec::with_capacity(bills.len());
        for bill in bills {
            let (order_id, order_number, left) = self.conn().query_row(
                &format!("SELECT o.id, o.number, {DUE_LEFT} FROM sales_invoices i JOIN tailoring_orders o ON o.id = i.tailoring_order_id WHERE i.id = ?1"),
                [bill.id],
                |r| Ok((r.get(0)?, r.get(1)?, Paise(r.get(2)?))),
            )?;
            out.push(StitchingBill { bill, order_id, order_number, due_left: left });
        }
        Ok(out)
    }

    /// Stitching bills still owed, oldest first.
    pub fn stitching_dues(&self) -> StoreResult<Vec<StitchingDue>> {
        let mut st = self.conn().prepare(&format!(
            "SELECT i.id, i.number, i.date, i.customer_name, i.customer_phone, o.number, {DUE_LEFT}
             FROM sales_invoices i JOIN tailoring_orders o ON o.id = i.tailoring_order_id
             WHERE i.status = 'final' AND i.due > 0 AND {DUE_LEFT} > 0 ORDER BY i.date, i.id"
        ))?;
        let rows = st.query_map([], |r| {
            Ok(StitchingDue {
                invoice_id: r.get(0)?,
                number: r.get(1)?,
                date: r.get(2)?,
                customer: r.get(3)?,
                phone: r.get(4)?,
                order_number: r.get(5)?,
                left: Paise(r.get(6)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Money received against a stitching bill left partly unpaid.
    pub fn collect_stitching_due(&mut self, user: &User, invoice_id: i64, mode: PaymentMode, amount: Paise, upi_id: Option<i64>) -> StoreResult<()> {
        crate::people::require_allowed(self.conn(), user, crate::people::Allow::Stitching)?;
        let due = self.stitching_dues()?.into_iter().find(|d| d.invoice_id == invoice_id);
        let Some(due) = due else { return invalid("Nothing is owed on this bill") };
        if amount.0 <= 0 {
            return invalid("Enter the amount received");
        }
        if amount > due.left {
            return invalid(format!("Only {} is owed on {}", due.left.format_inr(), due.number));
        }
        let day = today();
        let customer: Option<i64> = self.conn().query_row("SELECT customer_id FROM sales_invoices WHERE id = ?1", [invoice_id], |r| r.get(0))?;
        self.tx(|tx| {
            let memo = format!("Received on {}", due.number);
            let (account, upi, book_account) = money_in(tx, mode, upi_id, amount, day, "tailoring_due", invoice_id, &memo, user.id)?;
            crate::bank::record_payment(
                tx,
                &crate::bank::Pay {
                    incoming: true,
                    party_type: if customer.is_some() { "customer" } else { "none" },
                    party_id: customer,
                    mode,
                    account: &account,
                    upi_id: upi,
                    amount,
                    date: day,
                    doc_type: "tailoring_due",
                    doc_id: invoice_id,
                    note: &memo,
                    user_id: user.id,
                    utr: "",
                },
            )?;
            let mut j = Journal::new();
            j.debit(book_account, amount, &memo).credit(acct::RECEIVABLES, amount, &memo);
            post_journal_in(tx, TAILORING_BOOK, day, "tailoring_due", invoice_id, &memo, Some(user.id), &j)?;
            audit(tx, Some(user.id), "tailoring.due", "sale", Some(invoice_id), &amount.to_plain())
        })
    }

    /// Moves tailoring cash to the owner, the shop's bank or the shop drawer, or brings cash
    /// in from the shop drawer. Owner only; never more than is there. Cash put in the shop's
    /// bank or drawer stays tailoring's, held by the shop.
    pub fn move_tailoring_cash(&mut self, owner: &User, how: CashMove, amount: Paise, note: &str) -> StoreResult<()> {
        require_owner(owner)?;
        if amount.0 <= 0 {
            return invalid("Enter the amount");
        }
        let here = self.tailoring_cash()?;
        let drawer = self.account_balance(acct::CASH)?;
        match how {
            CashMove::FromShop if amount > drawer => {
                return invalid(format!("The shop drawer has {} by the books", drawer.max(Paise::ZERO).format_inr()));
            }
            CashMove::FromShop => {}
            _ if amount > here => return invalid(format!("Tailoring cash has {}", here.max(Paise::ZERO).format_inr())),
            _ => {}
        }
        let day = today();
        self.tx(|tx| {
            let words = match how {
                CashMove::ToOwner => "Tailoring cash taken by the owner",
                CashMove::ToBank => "Tailoring cash paid into the shop's bank",
                CashMove::ToShop => "Tailoring cash put in the shop drawer",
                CashMove::FromShop => "Cash from the shop drawer for tailoring",
            };
            let memo = if note.trim().is_empty() { words.to_string() } else { format!("{words}: {}", note.trim()) };
            tx.execute(
                "INSERT INTO tailoring_cash_moves(date, how, amount, note, created_at, created_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![fmt_date(day), format!("{how:?}"), amount.0, note.trim(), now_string(), owner.id],
            )?;
            let id = tx.last_insert_rowid();
            // The tailoring book's side, and the shop's where the shop's money moves.
            let mut t = Journal::new();
            let mut s = Journal::new();
            match how {
                CashMove::ToOwner => {
                    t.debit(acct::OWNER_DRAWINGS, amount, &memo).credit(acct::TAILORING_CASH, amount, &memo);
                }
                CashMove::ToBank => {
                    t.debit(acct::HELD_BY_SHOP, amount, &memo).credit(acct::TAILORING_CASH, amount, &memo);
                    s.debit(&crate::bank::default_bank_code(tx)?, amount, &memo).credit(acct::HELD_FOR_TAILORING, amount, &memo);
                }
                CashMove::ToShop => {
                    t.debit(acct::HELD_BY_SHOP, amount, &memo).credit(acct::TAILORING_CASH, amount, &memo);
                    s.debit(acct::CASH, amount, &memo).credit(acct::HELD_FOR_TAILORING, amount, &memo);
                }
                CashMove::FromShop => {
                    t.debit(acct::TAILORING_CASH, amount, &memo).credit(acct::HELD_BY_SHOP, amount, &memo);
                    s.debit(acct::HELD_FOR_TAILORING, amount, &memo).credit(acct::CASH, amount, &memo);
                }
            }
            post_journal_in(tx, TAILORING_BOOK, day, "tailoring_cash", id, &memo, Some(owner.id), &t)?;
            if !s.lines.is_empty() {
                post_journal(tx, day, "tailoring_cash", id, &memo, Some(owner.id), &s)?;
            }
            audit(tx, Some(owner.id), "tailoring.cash_move", "tailoring_cash", Some(id), &format!("{how:?} {}", amount.to_plain()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::CompanySetup;

    /// The shop PC on 1.0.8: a ₹300 UPI advance handed back in cash from an empty tailoring
    /// cash left it at −₹300. The repair books that cash from the shop drawer.
    #[test]
    fn tailoring_cash_below_zero_is_repaired_from_the_drawer() {
        let mut s = Store::open_in_memory().unwrap();
        let owner = s.create_company(&CompanySetup { name: "T".into(), state_code: "29".into(), owner_name: "O".into(), owner_pin: "4826".into(), ..Default::default() }).unwrap();
        let p = Paise::from_rupees(300);
        s.tx(|tx| {
            // What 1.0.8 posted: the UPI advance held by the shop, then a cash refund.
            money_in(tx, PaymentMode::Upi, None, p, today(), "tailoring_advance", 1, "Advance", owner.id)?;
            let mut a = Journal::new();
            a.debit(acct::HELD_BY_SHOP, p, "Advance").credit(acct::CUSTOMER_ADVANCES, p, "Advance");
            post_journal_in(tx, TAILORING_BOOK, today(), "tailoring_advance", 1, "Advance", None, &a)?;
            let mut r = Journal::new();
            r.debit(acct::CUSTOMER_ADVANCES, p, "Refund").credit(acct::TAILORING_CASH, p, "Refund");
            post_journal_in(tx, TAILORING_BOOK, today(), "tailoring_refund", 1, "Refund", None, &r)
        })
        .unwrap();
        assert_eq!(s.tailoring_cash().unwrap(), -p);
        repair_short_cash(s.conn()).unwrap();
        assert_eq!(s.tailoring_cash().unwrap(), Paise::ZERO);
        assert_eq!(s.tailoring_balance(acct::HELD_BY_SHOP).unwrap(), Paise::ZERO);
        assert_eq!(s.account_balance(acct::HELD_FOR_TAILORING).unwrap(), Paise::ZERO);
        assert_eq!(s.account_balance(acct::CASH).unwrap(), -p);
        assert!(s.books_balance().unwrap());
        // Running again changes nothing.
        repair_short_cash(s.conn()).unwrap();
        assert_eq!(s.account_balance(acct::CASH).unwrap(), -p);
    }
}
