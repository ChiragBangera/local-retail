//! Opening balances (PRD §16.3 "Opening balance" voucher, §20.1): what the shop had and
//! owed on the day it started with the app. Cash in the drawer, each bank account, deposits
//! paid (such as the shop's rent deposit), and loans the shop owes are entered here; opening
//! stock and old dues have their own screens and are only summed up here.
//!
//! Each save makes one numbered voucher (OB/2026-27/0001) dated on the start day. Its
//! journal moves only what changed, against the Opening balance account, so an earlier
//! voucher is never rewritten and the books always show how the figures came to be. What
//! is left in the Opening balance account is the owner's share at the start.

use retail_domain::Paise;
use retail_domain::accounting::{Journal, acct};
use rusqlite::{Connection, OptionalExtension, params};
use time::Date;

use crate::clock::{display_date, fmt_date, now_string, parse_date, today};
use crate::posting::{audit, next_number, post_journal};
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

const DATE_KEY: &str = "opening.date";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpeningKind {
    Cash,
    Bank,
    Deposits,
    Loans,
}

impl OpeningKind {
    /// Money the shop owes; its amount is a credit.
    pub fn is_owed(self) -> bool {
        self == OpeningKind::Loans
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpeningLine {
    /// The account in the books, e.g. "1000".
    pub code: String,
    pub name: String,
    pub kind: OpeningKind,
    /// What the opening vouchers put in it: money held for cash, banks, and deposits (a
    /// bank may be below zero when overdrawn), money owed for loans.
    pub amount: Paise,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpeningBalances {
    /// The day the shop started with the app; vouchers are dated on it.
    pub date: Date,
    /// True once a voucher is saved: the day then stays as it is.
    pub date_fixed: bool,
    /// Cash, each bank account, deposits, and loans, in that order.
    pub lines: Vec<OpeningLine>,
    /// Opening stock at cost (Add stock → Opening stock).
    pub stock: Paise,
    /// Old dues customers owed and the shop owed vendors (on their pages).
    pub customer_dues: Paise,
    pub vendor_dues: Paise,
    /// What is left in the Opening balance account: what the shop had less what it owed.
    pub owner_share: Paise,
    pub vouchers: i64,
    /// The first day closing on or after the start day, if any: its drawer count did not
    /// know about opening cash entered later.
    pub first_closing: Option<Date>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpeningChange {
    pub name: String,
    pub from: Paise,
    pub to: Paise,
    pub owed: bool,
}

fn opening_amount(conn: &Connection, code: &str, owed: bool) -> StoreResult<Paise> {
    let net: i64 = conn.query_row(
        "SELECT COALESCE(SUM(l.debit - l.credit), 0) FROM journal_lines l JOIN journals j ON j.id = l.journal_id
         WHERE j.doc_type = 'opening_voucher' AND l.account_code = ?1",
        [code],
        |r| r.get(0),
    )?;
    Ok(Paise(if owed { -net } else { net }))
}

fn start_date(conn: &Connection) -> StoreResult<Date> {
    if let Some(d) = conn.query_row("SELECT value FROM settings WHERE key = ?1", [DATE_KEY], |r| r.get::<_, String>(0)).optional()? {
        return parse_date(&d);
    }
    let created: Option<String> = conn.query_row("SELECT created_at FROM company WHERE id = 1", [], |r| r.get(0)).optional()?;
    Ok(created.and_then(|c| c.get(..10).and_then(|d| parse_date(d).ok())).unwrap_or_else(today))
}

fn load(conn: &Connection) -> StoreResult<OpeningBalances> {
    let mut lines = vec![OpeningLine { code: acct::CASH.into(), name: "Cash in the drawer".into(), kind: OpeningKind::Cash, amount: Paise::ZERO }];
    let mut st = conn.prepare("SELECT account_code, name FROM bank_accounts ORDER BY id")?;
    for row in st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (code, name) = row?;
        lines.push(OpeningLine { code, name, kind: OpeningKind::Bank, amount: Paise::ZERO });
    }
    lines.push(OpeningLine { code: acct::DEPOSITS.into(), name: "Deposits paid (rent deposit and others)".into(), kind: OpeningKind::Deposits, amount: Paise::ZERO });
    lines.push(OpeningLine { code: acct::LOANS.into(), name: "Loans the shop owes".into(), kind: OpeningKind::Loans, amount: Paise::ZERO });
    for l in &mut lines {
        l.amount = opening_amount(conn, &l.code, l.kind.is_owed())?;
    }
    let one = |sql: &str| -> StoreResult<i64> { Ok(conn.query_row(sql, [], |r| r.get::<_, Option<i64>>(0))?.unwrap_or(0)) };
    let stock = one(
        "SELECT SUM(l.debit - l.credit) FROM journal_lines l JOIN journals j ON j.id = l.journal_id
         WHERE j.doc_type = 'opening_stock' AND l.account_code = '1200'",
    )?;
    let customer_dues = one("SELECT SUM(amount) FROM opening_balances WHERE party_type = 'customer'")?;
    let vendor_dues = one("SELECT SUM(amount) FROM opening_balances WHERE party_type = 'vendor'")?;
    let owner_share = -one("SELECT SUM(debit - credit) FROM journal_lines WHERE account_code = '3900'")?;
    let vouchers = one("SELECT COUNT(*) FROM opening_vouchers")?;
    let date = start_date(conn)?;
    let first_closing: Option<String> = conn.query_row("SELECT MIN(date) FROM day_closings WHERE date >= ?1", [fmt_date(date)], |r| r.get(0))?;
    Ok(OpeningBalances {
        date,
        date_fixed: vouchers > 0,
        lines,
        stock: Paise(stock),
        customer_dues: Paise(customer_dues),
        vendor_dues: Paise(vendor_dues),
        owner_share: Paise(owner_share),
        vouchers,
        first_closing: first_closing.as_deref().map(parse_date).transpose()?,
    })
}

impl Store {
    pub fn opening_balances(&self) -> StoreResult<OpeningBalances> {
        load(self.conn())
    }

    /// What saving these amounts (account code, amount) would change, for the preview.
    /// Lines not given keep their amount.
    pub fn opening_changes(&self, amounts: &[(String, Paise)]) -> StoreResult<Vec<OpeningChange>> {
        let ob = load(self.conn())?;
        let mut out = Vec::new();
        for (code, to) in amounts {
            let Some(l) = ob.lines.iter().find(|l| &l.code == code) else {
                return invalid(format!("Account {code} cannot take an opening balance here"));
            };
            if *to != l.amount {
                out.push(OpeningChange { name: l.name.clone(), from: l.amount, to: *to, owed: l.kind.is_owed() });
            }
        }
        Ok(out)
    }

    /// Saves the opening balances as one voucher moving only what changed. The day can be
    /// chosen until the first voucher is saved; after that it stays.
    pub fn save_opening_balances(&mut self, owner: &User, date: Date, amounts: &[(String, Paise)], note: &str) -> StoreResult<String> {
        require_owner(owner)?;
        let ob = load(self.conn())?;
        if date > today() {
            return invalid("The start day cannot be after today");
        }
        if ob.date_fixed && date != ob.date {
            return invalid(format!("The start day is {} since opening balances were first saved; it cannot change now", display_date(ob.date)));
        }
        let mut changes = Vec::new();
        for (code, to) in amounts {
            let Some(l) = ob.lines.iter().find(|l| &l.code == code) else {
                return invalid(format!("Account {code} cannot take an opening balance here"));
            };
            if to.is_negative() && l.kind != OpeningKind::Bank {
                return invalid(format!("{} cannot be below zero", l.name));
            }
            if *to != l.amount {
                changes.push((l.clone(), *to - l.amount));
            }
        }
        if changes.is_empty() {
            return invalid("Nothing has changed");
        }
        let note = note.trim().to_string();
        self.tx(|tx| {
            let (number, _) = next_number(tx, "opening_balance", "OB", date)?;
            tx.execute(
                "INSERT INTO opening_vouchers(number, date, note, created_at, created_by) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![number, fmt_date(date), note, now_string(), owner.id],
            )?;
            let id = tx.last_insert_rowid();
            let memo = format!("Opening balances {number}");
            let mut j = Journal::new();
            for (l, delta) in &changes {
                // Money held goes up with a debit; money owed with a credit. The other side is
                // always the Opening balance account.
                let up = if l.kind.is_owed() { -*delta } else { *delta };
                if up.0 > 0 {
                    j.debit(&l.code, up, &memo).credit(acct::OPENING_BALANCE, up, &memo);
                } else {
                    j.debit(acct::OPENING_BALANCE, -up, &memo).credit(&l.code, -up, &memo);
                }
            }
            post_journal(tx, date, "opening_voucher", id, &memo, Some(owner.id), &j)?;
            if !ob.date_fixed {
                tx.execute(
                    "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    (DATE_KEY, fmt_date(date)),
                )?;
            }
            let detail: Vec<String> = changes.iter().map(|(l, d)| format!("{} {} to {}", l.name, l.amount.to_plain(), (l.amount + *d).to_plain())).collect();
            audit(tx, Some(owner.id), "books.opening_balances", "opening_voucher", Some(id), &format!("{number} on {}: {}", fmt_date(date), detail.join("; ")))?;
            Ok(number)
        })
    }
}
