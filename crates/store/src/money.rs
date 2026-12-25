//! Money received and money to pay (PRD §14, §15): due collection, vendor and worker
//! payments, and simple expenses.

use retail_domain::Paise;
use retail_domain::accounting::{Journal, PaymentMode, acct};
use rusqlite::OptionalExtension;

use crate::clock::today;
use crate::bank::{Pay, money_account, record_payment};
use crate::posting::{audit, post_journal};
use crate::setup::{User, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

/// Expense heads offered in the simple expense form.
pub const EXPENSE_HEADS: &[(&str, &str)] = &[
    (acct::RENT, "Rent"),
    (acct::SALARY, "Salary"),
    (acct::ELECTRICITY, "Electricity"),
    (acct::TRANSPORT, "Transport"),
    (acct::PACKING, "Packing material"),
    (acct::REPAIRS, "Repairs"),
    (acct::MISC_EXPENSE, "Other expenses"),
];

/// The heads an employee may pay a small expense under, from the drawer.
pub const SMALL_EXPENSE_HEADS: &[(&str, &str)] = &[
    (acct::MISC_EXPENSE, "Tea and other small things"),
    (acct::TRANSPORT, "Courier or auto fare"),
    (acct::PACKING, "Packing material"),
];

/// One expense as recorded (PRD §15): its payment, head, the note typed, and how many
/// photos or PDFs of its receipt it keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpenseEntry {
    pub id: i64,
    pub date: String,
    pub head: String,
    pub note: String,
    pub mode: String,
    pub amount: Paise,
    pub files: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentRow {
    pub id: i64,
    pub date: String,
    pub direction: String,
    pub party: String,
    pub mode: String,
    /// The bank account a UPI or bank payment went to or came from, when it was one.
    pub bank: String,
    pub amount: Paise,
    pub note: String,
}

impl Store {
    /// Customer pays off part or all of what they owe, on their account and not on one bill:
    /// it clears the oldest bills first.
    pub fn receive_due(&mut self, user: &User, customer_id: i64, mode: PaymentMode, amount: Paise, note: &str) -> StoreResult<i64> {
        crate::people::require_allowed(self.conn(), user, crate::people::Allow::CollectDues)?;
        let c = self.customer(customer_id)?;
        if amount > c.dues {
            return invalid(format!("{} owes {}. You entered more than that", c.name, c.dues.max(Paise::ZERO)));
        }
        self.receive_owed(user, &c, None, mode, amount, None, note)
    }

    /// Customer pays part or all of what was left on one bill, by the UPI ID chosen when it is
    /// UPI. Never more than is left on that bill.
    pub fn receive_bill_due(&mut self, user: &User, invoice_id: i64, mode: PaymentMode, amount: Paise, upi_id: Option<i64>) -> StoreResult<i64> {
        crate::people::require_allowed(self.conn(), user, crate::people::Allow::CollectDues)?;
        let (number, status, customer_id, stitching): (String, String, Option<i64>, bool) = self
            .conn()
            .query_row("SELECT number, status, customer_id, tailoring_book = 1 FROM sales_invoices WHERE id = ?1", [invoice_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .optional()?
            .ok_or_else(|| StoreError::NotFound("Bill".into()))?;
        if status != "final" {
            return invalid("This bill is cancelled, so nothing is left to pay on it");
        }
        if stitching {
            return invalid("This is a stitching bill. Collect its money on the order in Tailoring");
        }
        let left = crate::dues::left_on_bill(self.conn(), invoice_id)?;
        let Some(cid) = customer_id.filter(|_| left.0 > 0) else {
            return invalid(format!("Nothing is left to pay on bill {number}"));
        };
        if amount > left {
            return invalid(format!("Only {} is left to pay on bill {number}. You entered more than that", left.format_inr()));
        }
        let c = self.customer(cid)?;
        self.receive_owed(user, &c, Some(invoice_id), mode, amount, upi_id, &format!("Bill {number}"))
    }

    #[allow(clippy::too_many_arguments)]
    fn receive_owed(&mut self, user: &User, c: &crate::parties::Customer, bill: Option<i64>, mode: PaymentMode, amount: Paise, upi_id: Option<i64>, note: &str) -> StoreResult<i64> {
        if amount.0 <= 0 {
            return invalid("Enter the amount received");
        }
        let day = today();
        self.tx(|tx| {
            let (account, upi) = money_account(tx, mode, upi_id, true)?;
            let pid = record_payment(
                tx,
                &Pay { incoming: true, party_type: "customer", party_id: Some(c.id), mode, account: &account, upi_id: upi, amount, date: day, doc_type: "due_receipt", doc_id: 0, note: note.trim(), user_id: user.id, utr: "" },
            )?;
            tx.execute("UPDATE payments SET doc_id = id, bill_id = ?2 WHERE id = ?1", rusqlite::params![pid, bill])?;
            let memo = match bill {
                Some(_) => format!("Received from {} on {}", c.name, note.trim().to_lowercase()),
                None => format!("Dues received from {}", c.name),
            };
            let mut j = Journal::new();
            j.debit(&account, amount, &memo).credit(acct::RECEIVABLES, amount, &memo);
            post_journal(tx, day, "due_receipt", pid, &memo, Some(user.id), &j)?;
            audit(tx, Some(user.id), "payment.receive_due", "customer", Some(c.id), &match bill {
                Some(_) => format!("{} on {}", amount.to_plain(), note.trim().to_lowercase()),
                None => amount.to_plain(),
            })?;
            Ok(pid)
        })
    }

    pub fn pay_vendor(&mut self, owner: &User, vendor_id: i64, mode: PaymentMode, amount: Paise, note: &str) -> StoreResult<i64> {
        require_owner(owner)?;
        if amount.0 <= 0 {
            return invalid("Enter the amount paid");
        }
        let v = self.vendor(vendor_id)?;
        if amount > v.payable {
            return invalid(format!("The shop owes {} only {}", v.name, v.payable.max(Paise::ZERO)));
        }
        let day = today();
        self.tx(|tx| {
            let (account, upi) = money_account(tx, mode, None, false)?;
            let pid = record_payment(
                tx,
                &Pay { incoming: false, party_type: "vendor", party_id: Some(vendor_id), mode, account: &account, upi_id: upi, amount, date: day, doc_type: "vendor_payment", doc_id: 0, note: note.trim(), user_id: owner.id, utr: "" },
            )?;
            tx.execute("UPDATE payments SET doc_id = id WHERE id = ?1", [pid])?;
            let memo = format!("Paid {}", v.name);
            let mut j = Journal::new();
            j.debit(acct::PAYABLES, amount, &memo).credit(&account, amount, &memo);
            post_journal(tx, day, "vendor_payment", pid, &memo, Some(owner.id), &j)?;
            audit(tx, Some(owner.id), "payment.vendor", "vendor", Some(vendor_id), &amount.to_plain())?;
            Ok(pid)
        })
    }

    /// Pays the cutter or stitching tailor for finished pieces.
    pub fn pay_worker(&mut self, owner: &User, worker_id: i64, mode: PaymentMode, amount: Paise, note: &str) -> StoreResult<i64> {
        require_owner(owner)?;
        if amount.0 <= 0 {
            return invalid("Enter the amount paid");
        }
        let w = self.workers()?.into_iter().find(|w| w.id == worker_id).ok_or_else(|| StoreError::NotFound("Tailor".into()))?;
        if amount > w.payable {
            return invalid(format!("The shop owes {} only {} for finished pieces", w.name, w.payable.max(Paise::ZERO)));
        }
        // Cutters and tailors are paid from the tailoring cash, never the shop drawer.
        if mode == PaymentMode::Cash {
            let here = self.tailoring_cash()?;
            if amount > here {
                return invalid(format!(
                    "Tailoring cash has {}. Pay by UPI, or bring cash in from the shop drawer in Tailoring first",
                    here.max(Paise::ZERO).format_inr()
                ));
            }
        }
        let day = today();
        self.tx(|tx| {
            let (account, upi, book_account) = crate::tailoring_money::money_out(tx, mode, amount, day, "worker_payment", worker_id, &format!("Paid {}", w.name), owner.id, false)?;
            let pid = record_payment(
                tx,
                &Pay { incoming: false, party_type: "worker", party_id: Some(worker_id), mode, account: &account, upi_id: upi, amount, date: day, doc_type: "worker_payment", doc_id: 0, note: note.trim(), user_id: owner.id, utr: "" },
            )?;
            tx.execute("UPDATE payments SET doc_id = id WHERE id = ?1", [pid])?;
            let memo = format!("Paid {}", w.name);
            let mut j = Journal::new();
            j.debit(acct::WORKER_PAYABLES, amount, &memo).credit(book_account, amount, &memo);
            crate::posting::post_journal_in(tx, crate::posting::TAILORING_BOOK, day, "worker_payment", pid, &memo, Some(owner.id), &j)?;
            audit(tx, Some(owner.id), "payment.worker", "worker", Some(worker_id), &amount.to_plain())?;
            Ok(pid)
        })
    }

    /// Simple expense paid now (rent, salary, electricity…). GST on expenses comes later.
    pub fn record_expense(&mut self, owner: &User, account: &str, mode: PaymentMode, amount: Paise, note: &str) -> StoreResult<i64> {
        self.record_expense_with_files(owner, account, mode, amount, note, &[])
    }

    /// An expense with photos or PDFs of its receipt, kept in the same transaction: if a
    /// receipt cannot be kept, the expense is not saved either.
    pub fn record_expense_with_files(&mut self, owner: &User, account: &str, mode: PaymentMode, amount: Paise, note: &str, files: &[crate::bill_files::NewBillFile]) -> StoreResult<i64> {
        require_owner(owner)?;
        self.write_expense(owner, account, mode, amount, note, files, "expense.record")
    }

    /// A small expense an employee pays from the drawer (tea, courier, auto fare), up to their
    /// daily limit (Users and Access PRD §6.1): cash, one of [`SMALL_EXPENSE_HEADS`], and a note
    /// of what it was for. The owner records expenses in Money.
    pub fn record_small_expense(&mut self, user: &User, account: &str, amount: Paise, note: &str) -> StoreResult<i64> {
        if !SMALL_EXPENSE_HEADS.iter().any(|(code, _)| *code == account) {
            return invalid("Choose what the money was spent on");
        }
        if note.trim().is_empty() {
            return invalid("Write what it was for, like tea for a customer or a courier to Mysuru");
        }
        if amount.0 <= 0 {
            return invalid("Enter the amount spent");
        }
        let (limit, spent) = self.small_expenses_today(user)?;
        if limit.is_zero() {
            return Err(StoreError::NeedsApproval(format!("Small expenses from the drawer is not switched on for {}; the owner can switch it on in Settings", user.name)));
        }
        if spent + amount > limit {
            let left = (limit - spent).max(Paise::ZERO);
            return invalid(format!("You may pay up to {} a day from the drawer; {} is left today. Ask the owner for more", limit.format_inr(), left.format_inr()));
        }
        self.write_expense(user, account, PaymentMode::Cash, amount, note, &[], "expense.small")
    }

    /// `user`'s daily limit for small expenses and what they paid from the drawer today.
    pub fn small_expenses_today(&self, user: &User) -> StoreResult<(Paise, Paise)> {
        let limit = if user.is_owner() { Paise::ZERO } else { crate::people::allowances_of(self.conn(), user)?.expense_limit };
        let spent: i64 = self.conn().query_row(
            "SELECT COALESCE(SUM(amount), 0) FROM payments WHERE doc_type = 'expense' AND created_by = ?1 AND date = ?2",
            rusqlite::params![user.id, crate::clock::fmt_date(today())],
            |r| r.get(0),
        )?;
        Ok((limit, Paise(spent)))
    }

    #[allow(clippy::too_many_arguments)]
    fn write_expense(&mut self, user: &User, account: &str, mode: PaymentMode, amount: Paise, note: &str, files: &[crate::bill_files::NewBillFile], action: &str) -> StoreResult<i64> {
        if amount.0 <= 0 {
            return invalid("Enter the amount spent");
        }
        let name: String = self
            .conn()
            .query_row("SELECT name FROM accounts WHERE code = ?1 AND kind = 'expense' AND active = 1", [account], |r| r.get(0))
            .optional()?
            .ok_or_else(|| StoreError::Invalid("Choose what the money was spent on".into()))?;
        let day = today();
        self.tx(|tx| {
            let (from, upi) = money_account(tx, mode, None, false)?;
            let pid = record_payment(
                tx,
                &Pay {
                    incoming: false,
                    party_type: "none",
                    party_id: None,
                    mode,
                    account: &from,
                    upi_id: upi,
                    amount,
                    date: day,
                    doc_type: "expense",
                    doc_id: 0,
                    note: &format!("{name}: {}", note.trim()),
                    user_id: user.id,
                    utr: "",
                },
            )?;
            tx.execute("UPDATE payments SET doc_id = id WHERE id = ?1", [pid])?;
            let mut j = Journal::new();
            j.debit(account, amount, note.trim()).credit(&from, amount, note.trim());
            post_journal(tx, day, "expense", pid, &name, Some(user.id), &j)?;
            audit(tx, Some(user.id), action, "expense", Some(pid), &format!("{} {name}: {}", amount.format_inr(), note.trim()))?;
            for f in files {
                crate::bill_files::attach_expense_in(tx, user, pid, f)?;
            }
            Ok(pid)
        })
    }

    /// Expenses recorded in `[from, to]`, newest first, only those of the head named `head`
    /// (as Expenses by head names it) when given, each with how many receipts it keeps.
    pub fn expenses(&self, from: time::Date, to: time::Date, head: Option<&str>) -> StoreResult<Vec<ExpenseEntry>> {
        let mut st = self.conn().prepare(
            "SELECT p.id, p.date, a.name, p.note, p.mode, p.amount, (SELECT COUNT(*) FROM expense_files f WHERE f.payment_id = p.id)
             FROM payments p JOIN journals j ON j.doc_type = 'expense' AND j.doc_id = p.id
             JOIN journal_lines l ON l.journal_id = j.id AND l.debit > 0 JOIN accounts a ON a.code = l.account_code AND a.kind = 'expense'
             WHERE p.doc_type = 'expense' AND p.date BETWEEN ?1 AND ?2 AND (?3 IS NULL OR a.name = ?3)
             ORDER BY p.date DESC, p.id DESC",
        )?;
        let rows = st.query_map(rusqlite::params![crate::clock::fmt_date(from), crate::clock::fmt_date(to), head], |r| {
            let head: String = r.get(2)?;
            let note: String = r.get(3)?;
            // The payment's note starts with the head ("Rent: March"); show only the person's words.
            let note = note.strip_prefix(&format!("{head}:")).map(|n| n.trim().to_string()).unwrap_or(note);
            Ok(ExpenseEntry { id: r.get(0)?, date: r.get(1)?, head, note, mode: r.get(4)?, amount: Paise(r.get(5)?), files: r.get(6)? })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The day a payment was made.
    pub fn payment_date(&self, id: i64) -> StoreResult<Option<String>> {
        Ok(self.conn().query_row("SELECT date FROM payments WHERE id = ?1", [id], |r| r.get(0)).optional()?)
    }

    /// What a payment was for: "expense", "sale", "purchase_bill"…
    pub fn payment_doc_type(&self, id: i64) -> StoreResult<Option<String>> {
        Ok(self.conn().query_row("SELECT doc_type FROM payments WHERE id = ?1", [id], |r| r.get(0)).optional()?)
    }

    pub fn payments_between(&self, from: &str, to: &str) -> StoreResult<Vec<PaymentRow>> {
        let mut st = self.conn().prepare(
            "SELECT p.id, p.date, p.direction,
                    CASE p.party_type WHEN 'customer' THEN (SELECT name FROM customers WHERE id = p.party_id)
                                      WHEN 'vendor' THEN (SELECT name FROM vendors WHERE id = p.party_id)
                                      WHEN 'worker' THEN (SELECT name FROM workers WHERE id = p.party_id)
                                      ELSE '' END,
                    p.mode, p.amount, p.note, COALESCE((SELECT b.name FROM bank_accounts b WHERE b.account_code = p.account_code), '')
             FROM payments p WHERE p.date BETWEEN ?1 AND ?2 ORDER BY p.id DESC",
        )?;
        let rows = st.query_map([from, to], |r| {
            Ok(PaymentRow {
                id: r.get(0)?,
                date: r.get(1)?,
                direction: r.get(2)?,
                party: r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                mode: r.get(4)?,
                amount: Paise(r.get(5)?),
                note: r.get(6)?,
                bank: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
