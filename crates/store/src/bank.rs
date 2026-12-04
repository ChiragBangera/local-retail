//! Bank accounts, their UPI IDs, and UPI money waiting for confirmation (UPI QR PRD).
//!
//! Each bank account is its own account in the books (1010, then 1011 to 1019), so each
//! bank book matches that bank's statement. A UPI ID belongs to one bank account; money
//! sent to it lands straight in that account, or, for an ID that settles through a payment
//! app, in its own clearing account until the settlement arrives. A bill printed with a UPI
//! QR keeps its UPI part in "UPI waiting for confirmation" until the cashier sees the money
//! on the shop's phone and marks it received, paid another way, or dues. The app never
//! assumes a payment arrived.

use retail_domain::Paise;
use retail_domain::accounting::{Journal, PaymentMode, acct};
use retail_domain::upi::{UpiRequest, validate_upi_id, validate_utr};
use rusqlite::{Connection, OptionalExtension, params};
use time::Date;

use crate::clock::{fmt_date, now_string, today};
use crate::parties::normalize_phone;
use crate::posting::{audit, post_journal};
use crate::setup::{User, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

/// Setting: whether a cashier may turn a walk-in customer's unpaid UPI into dues without
/// the owner's PIN ("1") or not (anything else, the default).
pub const CASHIER_WALKIN_DUES: &str = "upi.cashier_walkin_dues";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BankAccount {
    pub id: i64,
    /// Its account in the books, e.g. "1010".
    pub account_code: String,
    /// The name the shop uses, e.g. "SBI current account".
    pub name: String,
    pub bank: String,
    pub last4: String,
    pub account_number: String,
    pub ifsc: String,
    pub is_default: bool,
    /// Its balance in the books today.
    pub balance: Paise,
    pub upi_ids: Vec<UpiId>,
}

impl BankAccount {
    /// e.g. "SBI current account (State Bank of India ··4321)".
    pub fn label(&self) -> String {
        let mut extra = Vec::new();
        if !self.bank.is_empty() {
            extra.push(self.bank.clone());
        }
        if !self.last4.is_empty() {
            extra.push(format!("··{}", self.last4));
        }
        if extra.is_empty() { self.name.clone() } else { format!("{} ({})", self.name, extra.join(" ")) }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpiId {
    pub id: i64,
    pub bank_account_id: i64,
    /// The bank account's name, e.g. "SBI current account".
    pub account_name: String,
    /// The bank account's code in the books.
    pub bank_code: String,
    pub upi_id: String,
    pub payee_name: String,
    /// A business (merchant) UPI ID, or a personal one.
    pub business: bool,
    /// Money arrives straight in the bank account (`true`) or in a settlement from a
    /// payment app, usually the next working day.
    pub direct: bool,
    /// The clearing account for an ID that settles through a payment app.
    pub clearing_code: Option<String>,
    pub merchant_code: String,
    pub is_default: bool,
    pub cashier_allowed: bool,
    /// When the owner scanned the test QR and marked it tested.
    pub tested_on: Option<String>,
}

impl UpiId {
    /// e.g. "SBI current account · demosilks@sbi".
    pub fn label(&self) -> String {
        format!("{} · {}", self.account_name, self.upi_id)
    }

    /// Where money sent to this UPI ID lands in the books.
    pub fn receiving_code(&self) -> &str {
        match (&self.clearing_code, self.direct) {
            (Some(c), false) => c,
            _ => &self.bank_code,
        }
    }

    pub fn request(&self, amount: Paise, note: &str, reference: &str) -> UpiRequest {
        UpiRequest {
            upi_id: self.upi_id.clone(),
            payee_name: self.payee_name.clone(),
            amount,
            note: note.to_string(),
            reference: reference.to_string(),
            merchant_code: if self.business { self.merchant_code.clone() } else { String::new() },
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BankAccountInput {
    pub name: String,
    pub bank: String,
    /// The full account number, optional; its last four digits are kept on their own.
    pub account_number: String,
    /// The last four digits, used when the full number is not given.
    pub last4: String,
    pub ifsc: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpiIdInput {
    pub bank_account_id: i64,
    pub upi_id: String,
    pub payee_name: String,
    pub business: bool,
    pub direct: bool,
    pub merchant_code: String,
    pub cashier_allowed: bool,
}

/// A bill printed with a UPI QR whose money has not been confirmed yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpiWait {
    pub id: i64,
    pub invoice_id: i64,
    pub number: String,
    pub date: String,
    pub customer_name: String,
    pub customer_phone: String,
    /// The bill names a customer (not a walk-in).
    pub has_customer: bool,
    /// The UPI part printed in the QR.
    pub amount: Paise,
    /// What is still waiting (less after a part was received).
    pub left: Paise,
    pub upi_id: Option<i64>,
    /// e.g. "SBI current account · demosilks@sbi".
    pub upi_label: String,
    /// When the bill was printed, `YYYY-MM-DD HH:MM:SS`.
    pub created_at: String,
    pub cashier: String,
}

/// How a waiting UPI payment that did not arrive was settled instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotPaid {
    Cash,
    Card,
    /// Paid to another of the shop's UPI IDs.
    OtherUpi(i64),
    /// Kept as the customer's dues. A walk-in bill needs the customer's name and 10-digit
    /// mobile number, and a cashier needs the owner's approval unless the owner allowed it.
    Dues { name: String, phone: String, approval: Option<User> },
}

/// Creates the first bank account from the Bank account already in the books, once.
pub(crate) fn seed_first_account(conn: &Connection) -> StoreResult<()> {
    let name: Option<String> = conn.query_row("SELECT name FROM accounts WHERE code = ?1", [acct::BANK], |r| r.get(0)).optional()?;
    let has_rows: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM bank_accounts)", [], |r| r.get(0))?;
    if let (Some(name), false) = (name, has_rows) {
        conn.execute(
            "INSERT INTO bank_accounts(account_code, name, is_default, created_at) VALUES (?1, ?2, 1, ?3)",
            params![acct::BANK, name, now_string()],
        )?;
    }
    Ok(())
}

const UPI_SELECT: &str = "SELECT u.id, u.bank_account_id, b.name, b.account_code, u.upi_id, u.payee_name, u.kind, u.settles, u.clearing_code,
        u.merchant_code, u.is_default, u.cashier_allowed, u.tested_on
     FROM upi_ids u JOIN bank_accounts b ON b.id = u.bank_account_id WHERE u.active = 1";

fn map_upi(r: &rusqlite::Row) -> rusqlite::Result<UpiId> {
    Ok(UpiId {
        id: r.get(0)?,
        bank_account_id: r.get(1)?,
        account_name: r.get(2)?,
        bank_code: r.get(3)?,
        upi_id: r.get(4)?,
        payee_name: r.get(5)?,
        business: r.get::<_, String>(6)? == "business",
        direct: r.get::<_, String>(7)? == "direct",
        clearing_code: r.get(8)?,
        merchant_code: r.get(9)?,
        is_default: r.get(10)?,
        cashier_allowed: r.get(11)?,
        tested_on: r.get(12)?,
    })
}

pub(crate) fn upi_ids(conn: &Connection) -> StoreResult<Vec<UpiId>> {
    let mut st = conn.prepare(&format!("{UPI_SELECT} ORDER BY u.is_default DESC, b.id, u.id"))?;
    let rows = st.query_map([], map_upi)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub(crate) fn upi_by_id(conn: &Connection, id: i64) -> StoreResult<UpiId> {
    conn.query_row(&format!("{UPI_SELECT} AND u.id = ?1"), [id], map_upi).optional()?.ok_or_else(|| StoreError::NotFound("That UPI ID".into()))
}

pub(crate) fn default_upi(conn: &Connection) -> StoreResult<Option<UpiId>> {
    Ok(upi_ids(conn)?.into_iter().find(|u| u.is_default))
}

/// The default bank account's code in the books (1010 for a shop with one account).
pub(crate) fn default_bank_code(conn: &Connection) -> StoreResult<String> {
    Ok(conn
        .query_row("SELECT account_code FROM bank_accounts WHERE is_default = 1 AND active = 1 ORDER BY id LIMIT 1", [], |r| r.get(0))
        .optional()?
        .unwrap_or_else(|| acct::BANK.to_string()))
}

/// The account a payment moves money into (`incoming`) or out of, and the UPI ID used.
///
/// Cash and card are fixed accounts. Bank transfers use the default bank account. UPI uses
/// the given UPI ID, else the default one: money in lands where that ID pays in; money out
/// (a refund paid from the shop's phone) leaves its bank account. A shop with no UPI ID set
/// up keeps using "UPI received (not yet in bank)".
pub(crate) fn money_account(conn: &Connection, mode: PaymentMode, upi_id: Option<i64>, incoming: bool) -> StoreResult<(String, Option<i64>)> {
    Ok(match mode {
        PaymentMode::Cash => (acct::CASH.to_string(), None),
        PaymentMode::Card => (acct::CARD_CLEARING.to_string(), None),
        PaymentMode::Bank => (default_bank_code(conn)?, None),
        PaymentMode::Upi => {
            let upi = match upi_id {
                Some(id) => Some(upi_by_id(conn, id)?),
                None => default_upi(conn)?,
            };
            match upi {
                None => (acct::UPI_CLEARING.to_string(), None),
                Some(u) if incoming => (u.receiving_code().to_string(), Some(u.id)),
                Some(u) => (u.bank_code.clone(), Some(u.id)),
            }
        }
    })
}

/// One row in `payments`: money that actually moved, the account it moved, and how.
pub(crate) struct Pay<'a> {
    pub incoming: bool,
    pub party_type: &'a str,
    pub party_id: Option<i64>,
    pub mode: PaymentMode,
    pub account: &'a str,
    pub upi_id: Option<i64>,
    pub amount: Paise,
    pub date: Date,
    pub doc_type: &'a str,
    pub doc_id: i64,
    pub note: &'a str,
    pub user_id: i64,
    pub utr: &'a str,
}

pub(crate) fn record_payment(conn: &Connection, p: &Pay) -> StoreResult<i64> {
    conn.execute(
        "INSERT INTO payments(direction, party_type, party_id, mode, amount, date, doc_type, doc_id, note, created_at, created_by, account_code, upi_id, utr)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            if p.incoming { "in" } else { "out" },
            p.party_type,
            p.party_id,
            p.mode.as_str(),
            p.amount.0,
            fmt_date(p.date),
            p.doc_type,
            p.doc_id,
            p.note,
            now_string(),
            p.user_id,
            p.account,
            p.upi_id,
            p.utr
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

fn next_code(conn: &Connection, from: u32, to: u32) -> StoreResult<String> {
    for code in from..=to {
        let used: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM accounts WHERE code = ?1)", [code.to_string()], |r| r.get(0))?;
        if !used {
            return Ok(code.to_string());
        }
    }
    invalid("The app keeps up to ten of these. Ask for help to add more")
}

fn clean_account(input: &BankAccountInput) -> StoreResult<BankAccountInput> {
    let name = crate::posting::required(&input.name, "name the shop uses for this account, like SBI current account")?;
    let number: String = input.account_number.chars().filter(|c| !c.is_whitespace()).collect();
    if !number.is_empty() && (number.len() < 6 || number.len() > 20 || !number.chars().all(|c| c.is_ascii_digit())) {
        return invalid("The account number is 6 to 20 digits. Leave it empty if you do not want it on bills");
    }
    let last4 = if number.len() >= 4 { number[number.len() - 4..].to_string() } else { input.last4.trim().to_string() };
    if !last4.is_empty() && (last4.len() != 4 || !last4.chars().all(|c| c.is_ascii_digit())) {
        return invalid("Type the last 4 digits of the account number, or leave it empty");
    }
    let ifsc = input.ifsc.trim().to_ascii_uppercase();
    let ifsc_ok = ifsc.is_empty()
        || (ifsc.len() == 11
            && ifsc[..4].chars().all(|c| c.is_ascii_uppercase())
            && &ifsc[4..5] == "0"
            && ifsc[5..].chars().all(|c| c.is_ascii_alphanumeric()));
    if !ifsc_ok {
        return invalid("An IFSC is 11 letters and digits with 0 as the fifth, like SBIN0001234");
    }
    Ok(BankAccountInput { name, bank: input.bank.trim().to_string(), account_number: number, last4, ifsc })
}

impl Store {
    /// The shop's bank accounts with their UPI IDs and balances, default first.
    pub fn bank_accounts(&self) -> StoreResult<Vec<BankAccount>> {
        let c = self.conn();
        let mut st = c.prepare(
            "SELECT id, account_code, name, bank, last4, account_number, ifsc, is_default FROM bank_accounts WHERE active = 1 ORDER BY is_default DESC, id",
        )?;
        let mut out: Vec<BankAccount> = st
            .query_map([], |r| {
                Ok(BankAccount {
                    id: r.get(0)?,
                    account_code: r.get(1)?,
                    name: r.get(2)?,
                    bank: r.get(3)?,
                    last4: r.get(4)?,
                    account_number: r.get(5)?,
                    ifsc: r.get(6)?,
                    is_default: r.get(7)?,
                    balance: Paise::ZERO,
                    upi_ids: Vec::new(),
                })
            })?
            .collect::<Result<_, _>>()?;
        let upis = upi_ids(c)?;
        for b in &mut out {
            b.balance = self.account_balance(&b.account_code)?;
            b.upi_ids = upis.iter().filter(|u| u.bank_account_id == b.id).cloned().collect();
        }
        Ok(out)
    }

    pub fn add_bank_account(&mut self, owner: &User, input: &BankAccountInput) -> StoreResult<i64> {
        require_owner(owner)?;
        let a = clean_account(input)?;
        self.tx(|tx| {
            let taken: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM bank_accounts WHERE active = 1 AND lower(name) = lower(?1))", [&a.name], |r| r.get(0))?;
            if taken {
                return invalid(format!("There is already an account called {}", a.name));
            }
            let code = next_code(tx, 1011, 1019)?;
            tx.execute("INSERT INTO accounts(code, name, kind, is_system) VALUES (?1, ?2, 'asset', 1)", params![code, a.name])?;
            let first: bool = tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM bank_accounts WHERE active = 1)", [], |r| r.get(0))?;
            tx.execute(
                "INSERT INTO bank_accounts(account_code, name, bank, last4, account_number, ifsc, is_default, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![code, a.name, a.bank, a.last4, a.account_number, a.ifsc, first, now_string()],
            )?;
            let id = tx.last_insert_rowid();
            audit(tx, Some(owner.id), "bank.add", "bank_account", Some(id), &format!("{} ({code})", a.name))?;
            Ok(id)
        })
    }

    /// Changes a bank account's details. Its name in the books changes with it; entries
    /// already made stay where they are.
    pub fn edit_bank_account(&mut self, owner: &User, id: i64, input: &BankAccountInput) -> StoreResult<()> {
        require_owner(owner)?;
        let a = clean_account(input)?;
        self.tx(|tx| {
            let code: String = tx
                .query_row("SELECT account_code FROM bank_accounts WHERE id = ?1 AND active = 1", [id], |r| r.get(0))
                .optional()?
                .ok_or_else(|| StoreError::NotFound("That bank account".into()))?;
            let taken: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM bank_accounts WHERE active = 1 AND id <> ?1 AND lower(name) = lower(?2))",
                params![id, a.name],
                |r| r.get(0),
            )?;
            if taken {
                return invalid(format!("There is already an account called {}", a.name));
            }
            tx.execute(
                "UPDATE bank_accounts SET name = ?1, bank = ?2, last4 = ?3, account_number = ?4, ifsc = ?5 WHERE id = ?6",
                params![a.name, a.bank, a.last4, a.account_number, a.ifsc, id],
            )?;
            tx.execute("UPDATE accounts SET name = ?1 WHERE code = ?2", params![a.name, code])?;
            audit(tx, Some(owner.id), "bank.edit", "bank_account", Some(id), &a.name)
        })
    }

    /// The bank account bank transfers use unless another is chosen.
    pub fn set_default_bank_account(&mut self, owner: &User, id: i64) -> StoreResult<()> {
        require_owner(owner)?;
        self.tx(|tx| {
            if tx.execute("UPDATE bank_accounts SET is_default = (id = ?1) WHERE active = 1", [id])? == 0 {
                return Err(StoreError::NotFound("That bank account".into()));
            }
            audit(tx, Some(owner.id), "bank.default", "bank_account", Some(id), "")
        })
    }

    /// Every UPI ID, default first.
    pub fn all_upi_ids(&self) -> StoreResult<Vec<UpiId>> {
        upi_ids(self.conn())
    }

    /// The UPI IDs this person may take money on at the counter: all of them for the owner;
    /// the default and those the owner allowed for a cashier. Default first.
    pub fn upi_choices(&self, user: &User) -> StoreResult<Vec<UpiId>> {
        Ok(upi_ids(self.conn())?.into_iter().filter(|u| user.is_owner() || u.is_default || u.cashier_allowed).collect())
    }

    pub fn default_upi_id(&self) -> StoreResult<Option<UpiId>> {
        default_upi(self.conn())
    }

    pub fn upi_id(&self, id: i64) -> StoreResult<UpiId> {
        upi_by_id(self.conn(), id)
    }

    /// Adds a UPI ID to a bank account. The first becomes the counter default. An ID that
    /// settles through a payment app gets its own clearing account.
    pub fn add_upi_id(&mut self, owner: &User, input: &UpiIdInput) -> StoreResult<i64> {
        require_owner(owner)?;
        let upi = validate_upi_id(&input.upi_id).map_err(StoreError::Invalid)?;
        let payee = crate::posting::required(&input.payee_name, "name the customer's UPI app shows for this UPI ID")?;
        let mc = input.merchant_code.trim().to_string();
        if !mc.is_empty() && (mc.len() != 4 || !mc.chars().all(|c| c.is_ascii_digit())) {
            return invalid("The merchant category code is 4 digits, like 5651. Leave it empty if the bank did not give one");
        }
        self.tx(|tx| {
            let bank: Option<String> = tx.query_row("SELECT name FROM bank_accounts WHERE id = ?1 AND active = 1", [input.bank_account_id], |r| r.get(0)).optional()?;
            let Some(bank) = bank else { return invalid("Choose the bank account this UPI ID pays into") };
            let taken: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM upi_ids WHERE active = 1 AND upi_id = ?1)", [&upi], |r| r.get(0))?;
            if taken {
                return invalid(format!("{upi} is already set up"));
            }
            let clearing = if input.direct {
                None
            } else {
                let code = next_code(tx, 1021, 1029)?;
                tx.execute(
                    "INSERT INTO accounts(code, name, kind, is_system) VALUES (?1, ?2, 'asset', 1)",
                    params![code, format!("UPI to {upi} (not yet in bank)")],
                )?;
                Some(code)
            };
            let first: bool = tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM upi_ids WHERE active = 1)", [], |r| r.get(0))?;
            tx.execute(
                "INSERT INTO upi_ids(bank_account_id, upi_id, payee_name, kind, settles, clearing_code, merchant_code, is_default, cashier_allowed, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    input.bank_account_id,
                    upi,
                    payee,
                    if input.business { "business" } else { "personal" },
                    if input.direct { "direct" } else { "settlement" },
                    clearing,
                    if input.business { mc.clone() } else { String::new() },
                    first,
                    input.cashier_allowed || first,
                    now_string()
                ],
            )?;
            let id = tx.last_insert_rowid();
            audit(tx, Some(owner.id), "upi.add", "upi_id", Some(id), &format!("{upi} on {bank}"))?;
            Ok(id)
        })
    }

    /// The UPI ID the counter, statements, and slips use unless another is chosen.
    pub fn set_default_upi_id(&mut self, owner: &User, id: i64) -> StoreResult<()> {
        require_owner(owner)?;
        let u = self.upi_id(id)?;
        self.tx(|tx| {
            tx.execute("UPDATE upi_ids SET is_default = (id = ?1) WHERE active = 1", [id])?;
            tx.execute("UPDATE upi_ids SET cashier_allowed = 1 WHERE id = ?1", [id])?;
            audit(tx, Some(owner.id), "upi.default", "upi_id", Some(id), &u.upi_id)
        })
    }

    /// Whether a cashier may switch the counter to this UPI ID. The default is always allowed.
    pub fn set_upi_cashier_allowed(&mut self, owner: &User, id: i64, allowed: bool) -> StoreResult<()> {
        require_owner(owner)?;
        let u = self.upi_id(id)?;
        if u.is_default && !allowed {
            return invalid("The counter's default UPI ID is always open to cashiers. Make another one the default first");
        }
        self.tx(|tx| {
            tx.execute("UPDATE upi_ids SET cashier_allowed = ?1 WHERE id = ?2", params![allowed, id])?;
            audit(tx, Some(owner.id), "upi.cashier", "upi_id", Some(id), &format!("{} {}", u.upi_id, if allowed { "allowed" } else { "not allowed" }))
        })
    }

    /// The owner scanned the ₹1 test QR with their own phone and saw the right name.
    pub fn mark_upi_tested(&mut self, owner: &User, id: i64) -> StoreResult<()> {
        require_owner(owner)?;
        let u = self.upi_id(id)?;
        self.tx(|tx| {
            tx.execute("UPDATE upi_ids SET tested_on = ?1 WHERE id = ?2", params![fmt_date(today()), id])?;
            audit(tx, Some(owner.id), "upi.tested", "upi_id", Some(id), &u.upi_id)
        })
    }

    /// Stops using a UPI ID. Bills still waiting for money on it must be settled first. The
    /// default goes to the next UPI ID, if any.
    pub fn remove_upi_id(&mut self, owner: &User, id: i64) -> StoreResult<()> {
        require_owner(owner)?;
        let u = self.upi_id(id)?;
        self.tx(|tx| {
            let waiting: i64 = tx.query_row("SELECT COUNT(*) FROM upi_waits WHERE upi_id = ?1 AND status = 'waiting'", [id], |r| r.get(0))?;
            if waiting > 0 {
                return invalid(format!("{waiting} bill(s) are still waiting for money on {}. Settle them first", u.upi_id));
            }
            tx.execute("UPDATE upi_ids SET active = 0, is_default = 0 WHERE id = ?1", [id])?;
            if u.is_default {
                tx.execute("UPDATE upi_ids SET is_default = 1, cashier_allowed = 1 WHERE id = (SELECT id FROM upi_ids WHERE active = 1 ORDER BY id LIMIT 1)", [])?;
            }
            audit(tx, Some(owner.id), "upi.remove", "upi_id", Some(id), &u.upi_id)
        })
    }

    /// The ₹1 test QR for a UPI ID (UPI QR PRD §4).
    pub fn upi_test_request(&self, id: i64) -> StoreResult<UpiRequest> {
        let u = self.upi_id(id)?;
        Ok(u.request(Paise(100), "Test from the shop's billing app", "TEST"))
    }

    /// Money in "UPI received (not yet in bank)" from before bank accounts were set up.
    pub fn old_upi_clearing(&self) -> StoreResult<Paise> {
        self.account_balance(acct::UPI_CLEARING)
    }

    /// Moves the money sitting in "UPI received (not yet in bank)" to the bank account it
    /// actually went to, as one recorded entry (UPI QR PRD §4, moving from today's setup).
    pub fn move_old_upi_to_bank(&mut self, owner: &User, bank_account_id: i64) -> StoreResult<Paise> {
        require_owner(owner)?;
        let amount = self.old_upi_clearing()?;
        if amount.0 <= 0 {
            return invalid("There is no UPI money waiting to be moved");
        }
        let (code, name): (String, String) = self
            .conn()
            .query_row("SELECT account_code, name FROM bank_accounts WHERE id = ?1 AND active = 1", [bank_account_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .ok_or_else(|| StoreError::NotFound("That bank account".into()))?;
        let day = today();
        self.tx(|tx| {
            let memo = format!("UPI money received before bank accounts were set up, moved to {name}");
            let mut j = Journal::new();
            j.debit(&code, amount, &memo).credit(acct::UPI_CLEARING, amount, &memo);
            post_journal(tx, day, "upi_move", bank_account_id, &memo, Some(owner.id), &j)?;
            audit(tx, Some(owner.id), "upi.move_old", "bank_account", Some(bank_account_id), &format!("{} to {name}", amount.to_plain()))?;
            Ok(amount)
        })
    }

    /// Money received on a payment-app UPI ID that has not reached the bank yet.
    pub fn upi_to_settle(&self, id: i64) -> StoreResult<Paise> {
        match self.upi_id(id)?.clearing_code {
            Some(c) => self.account_balance(&c),
            None => Ok(Paise::ZERO),
        }
    }

    /// A payment app's settlement reached the bank: `arrived` in the bank, `fee` kept by the
    /// app as an expense.
    pub fn record_upi_settlement(&mut self, owner: &User, id: i64, arrived: Paise, fee: Paise) -> StoreResult<()> {
        require_owner(owner)?;
        let u = self.upi_id(id)?;
        let Some(clearing) = u.clearing_code.clone() else { return invalid("Money to this UPI ID goes straight into the bank") };
        if arrived.0 <= 0 || fee.is_negative() {
            return invalid("Enter the amount that reached the bank");
        }
        let waiting = self.account_balance(&clearing)?;
        if arrived + fee > waiting {
            return invalid(format!("Only {} is waiting to reach the bank from {}", waiting.format_inr(), u.upi_id));
        }
        let day = today();
        self.tx(|tx| {
            let memo = format!("Settlement from {} reached {}", u.upi_id, u.account_name);
            let mut j = Journal::new();
            j.debit(&u.bank_code, arrived, &memo).debit(acct::MISC_EXPENSE, fee, "UPI app fee").credit(&clearing, arrived + fee, &memo);
            post_journal(tx, day, "upi_settlement", id, &memo, Some(owner.id), &j)?;
            audit(tx, Some(owner.id), "upi.settlement", "upi_id", Some(id), &format!("{} fee {}", arrived.to_plain(), fee.to_plain()))
        })
    }

    /// A UPI request for a document's amount on the default UPI ID, or `None` when no UPI ID
    /// is set up or nothing is to pay.
    pub fn upi_request_for(&self, upi_id: Option<i64>, amount: Paise, note: &str, reference: &str) -> StoreResult<Option<UpiRequest>> {
        if amount.0 <= 0 {
            return Ok(None);
        }
        let upi = match upi_id {
            Some(id) => upi_by_id(self.conn(), id).ok(),
            None => None,
        };
        let upi = match upi {
            Some(u) => Some(u),
            None => default_upi(self.conn())?,
        };
        Ok(upi.map(|u| u.request(amount, note, reference)))
    }

    /// What is still to pay on a bill: its UPI still waiting plus what is left of its dues
    /// after the customer's payments, which clear the oldest bills first. The UPI ID is the
    /// one the waiting UPI was printed with. Cancelled bills owe nothing.
    pub fn bill_still_to_pay(&self, invoice_id: i64) -> StoreResult<(Paise, Option<i64>)> {
        let c = self.conn();
        let (status, customer_id, due): (String, Option<i64>, i64) =
            c.query_row("SELECT status, customer_id, due FROM sales_invoices WHERE id = ?1", [invoice_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        if status != "final" {
            return Ok((Paise::ZERO, None));
        }
        let (waiting, upi): (i64, Option<i64>) = c.query_row(
            "SELECT COALESCE(SUM(left_to_settle), 0), MAX(upi_id) FROM upi_waits WHERE invoice_id = ?1 AND status = 'waiting'",
            [invoice_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let tailoring: bool = c.query_row("SELECT tailoring_book = 1 FROM sales_invoices WHERE id = ?1", [invoice_id], |r| r.get(0))?;
        let dues_left = match (customer_id, due > 0) {
            // A stitching bill's dues are the tailoring business's own, collected on the bill.
            (_, true) if tailoring => crate::tailoring_money::due_left(c, invoice_id)?,
            (Some(cid), true) => bill_dues_left(c, cid, invoice_id)?,
            _ => Paise::ZERO,
        };
        Ok((Paise(waiting) + dues_left, upi))
    }

    /// Bills printed with a UPI QR whose money is still waiting, oldest first.
    pub fn upi_waiting(&self) -> StoreResult<Vec<UpiWait>> {
        self.waits("w.status = 'waiting'", rusqlite::params![])
    }

    pub fn upi_wait(&self, id: i64) -> StoreResult<UpiWait> {
        self.waits("w.id = ?1", rusqlite::params![id])?.into_iter().next().ok_or_else(|| StoreError::NotFound("That waiting payment".into()))
    }

    fn waits(&self, filter: &str, p: &[&dyn rusqlite::ToSql]) -> StoreResult<Vec<UpiWait>> {
        let mut st = self.conn().prepare(&format!(
            "SELECT w.id, w.invoice_id, i.number, i.date, i.customer_name, i.customer_phone, i.customer_id IS NOT NULL, w.amount, w.left_to_settle,
                    w.upi_id, COALESCE(b.name || ' · ' || u.upi_id, ''), w.created_at, COALESCE(us.name, '')
             FROM upi_waits w JOIN sales_invoices i ON i.id = w.invoice_id
             LEFT JOIN upi_ids u ON u.id = w.upi_id LEFT JOIN bank_accounts b ON b.id = u.bank_account_id
             LEFT JOIN users us ON us.id = w.created_by
             WHERE {filter} ORDER BY w.created_at, w.id"
        ))?;
        let rows = st.query_map(p, |r| {
            Ok(UpiWait {
                id: r.get(0)?,
                invoice_id: r.get(1)?,
                number: r.get(2)?,
                date: r.get(3)?,
                customer_name: r.get(4)?,
                customer_phone: r.get(5)?,
                has_customer: r.get(6)?,
                amount: Paise(r.get(7)?),
                left: Paise(r.get(8)?),
                upi_id: r.get(9)?,
                upi_label: r.get(10)?,
                created_at: r.get(11)?,
                cashier: r.get(12)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The money showed on the shop's phone: records `amount` received on the UPI ID the QR
    /// was printed with. Less than what was waiting leaves the rest waiting. `utr` is the
    /// 12-digit UPI reference, optional.
    pub fn upi_received(&mut self, user: &User, wait_id: i64, amount: Paise, utr: &str) -> StoreResult<()> {
        let w = self.upi_wait(wait_id)?;
        let utr = validate_utr(utr).map_err(StoreError::Invalid)?;
        if w.left.0 <= 0 {
            return invalid(format!("Bill {} is not waiting for UPI any more", w.number));
        }
        if amount.0 <= 0 {
            return invalid("Enter the amount that arrived");
        }
        if amount > w.left {
            return invalid(format!(
                "Only {} was waiting. Record that here; if more arrived, refund the extra from the shop's phone",
                w.left.format_inr()
            ));
        }
        self.settle_wait(user, &w, amount, Settle::Money { mode: PaymentMode::Upi, upi_id: w.upi_id, utr: &utr })
    }

    /// UPI marked received on a bill that never reached the shop (UPI QR PRD §5.4): the owner
    /// takes that payment back, with a reason, and its amount waits for UPI again, so the
    /// bill prints with its QR until the money is seen or it is settled another way. One
    /// reversing entry moves it from the bank (or the UPI ID's clearing account) back to UPI
    /// waiting; the audit keeps what the payment was. Returns the new waiting entry.
    pub fn upi_not_arrived(&mut self, user: &User, approval: &crate::sales::OwnerOverride, payment_id: i64) -> StoreResult<i64> {
        require_owner(&approval.owner)?;
        let reason = approval.reason.trim().to_string();
        if reason.is_empty() {
            return invalid("Write why the UPI is being taken back");
        }
        self.tx(|tx| {
            let found: Option<(i64, String, String, String, i64, Option<String>, Option<i64>, String, String)> = tx
                .query_row(
                    "SELECT doc_id, doc_type, direction, mode, amount, account_code, upi_id, utr, date FROM payments WHERE id = ?1",
                    [payment_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
                )
                .optional()?;
            let Some((invoice_id, doc_type, direction, mode, amount, account, upi_id, utr, paid_on)) = found else {
                return invalid("That payment is not on the bill any more. Open the bill again");
            };
            if doc_type != "sale" || direction != "in" || mode != PaymentMode::Upi.as_str() {
                return invalid("Only a UPI payment taken on a bill can be marked as not arrived");
            }
            let (number, status, edited_into, stitching): (String, String, Option<i64>, bool) = tx.query_row(
                "SELECT number, status, edited_into, tailoring_order_id IS NOT NULL OR tailoring_book = 1 FROM sales_invoices WHERE id = ?1",
                [invoice_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )?;
            if status != "final" || edited_into.is_some() {
                return invalid(format!("Bill {number} is cancelled or was changed; its payments cannot be changed"));
            }
            if stitching {
                return invalid(format!("Bill {number} is a stitching bill; take its money back in Tailoring"));
            }
            let returned: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sales_returns WHERE invoice_id = ?1 AND undone_at IS NULL)", [invoice_id], |r| r.get(0))?;
            if returned {
                return invalid(format!("Items on bill {number} already came back, so its payment cannot be changed here"));
            }
            // The UPI ID it was taken on, or the default one, so the QR asks for it there.
            let upi = match upi_id {
                Some(id) => Some(id),
                None => default_upi(tx)?.map(|u| u.id),
            };
            let Some(upi) = upi else {
                return invalid("Set up the shop's UPI ID in Settings first, so the bill can print its QR");
            };
            let account = account.unwrap_or_else(|| acct::UPI_CLEARING.to_string());
            tx.execute("DELETE FROM payments WHERE id = ?1", [payment_id])?;
            tx.execute("UPDATE sales_invoices SET paid = paid - ?1 WHERE id = ?2", params![amount, invoice_id])?;
            tx.execute(
                "INSERT INTO upi_waits(invoice_id, upi_id, amount, left_to_settle, created_at, created_by) VALUES (?1, ?2, ?3, ?3, ?4, ?5)",
                params![invoice_id, upi, amount, now_string(), user.id],
            )?;
            let wait_id = tx.last_insert_rowid();
            let memo = format!("UPI did not arrive for bill {number}: {reason}");
            let mut j = Journal::new();
            j.debit(acct::UPI_WAITING, Paise(amount), &memo).credit(&account, Paise(amount), &memo);
            post_journal(tx, today(), "upi_not_arrived", wait_id, &memo, Some(user.id), &j)?;
            let utr = if utr.is_empty() { String::new() } else { format!(" UTR {utr}") };
            audit(
                tx,
                Some(approval.owner.id),
                "upi.not_arrived",
                "sale",
                Some(invoice_id),
                &format!("{number} {} taken on {paid_on} to account {account}{utr}, waiting again; by user {} | {reason}", Paise(amount).to_plain(), user.id),
            )?;
            Ok(wait_id)
        })
    }

    /// The money did not arrive by UPI: settles everything still waiting another way.
    pub fn upi_not_paid(&mut self, user: &User, wait_id: i64, how: &NotPaid) -> StoreResult<()> {
        let w = self.upi_wait(wait_id)?;
        if w.left.0 <= 0 {
            return invalid(format!("Bill {} is not waiting for UPI any more", w.number));
        }
        match how {
            NotPaid::Cash => self.settle_wait(user, &w, w.left, Settle::Money { mode: PaymentMode::Cash, upi_id: None, utr: "" }),
            NotPaid::Card => self.settle_wait(user, &w, w.left, Settle::Money { mode: PaymentMode::Card, upi_id: None, utr: "" }),
            NotPaid::OtherUpi(id) => {
                upi_by_id(self.conn(), *id)?;
                self.settle_wait(user, &w, w.left, Settle::Money { mode: PaymentMode::Upi, upi_id: Some(*id), utr: "" })
            }
            NotPaid::Dues { name, phone, approval } => {
                let mut new_customer = None;
                if !w.has_customer {
                    let phone = normalize_phone(phone);
                    if name.trim().is_empty() || phone.len() != 10 {
                        return invalid("To keep it as dues, enter the customer's name and 10-digit mobile number");
                    }
                    let allowed = user.is_owner()
                        || approval.as_ref().is_some_and(User::is_owner)
                        || self.setting(CASHIER_WALKIN_DUES)?.as_deref() == Some("1");
                    if !allowed {
                        return Err(StoreError::NeedsApproval("keeping a walk-in customer's unpaid UPI as dues".into()));
                    }
                    new_customer = Some((name.trim().to_string(), phone));
                }
                self.settle_wait(user, &w, w.left, Settle::Dues { new_customer })
            }
        }
    }

    fn settle_wait(&mut self, user: &User, w: &UpiWait, amount: Paise, how: Settle) -> StoreResult<()> {
        let day = today();
        self.tx(|tx| {
            // Guard against two people settling the same bill at once.
            let changed = tx.execute(
                "UPDATE upi_waits SET left_to_settle = left_to_settle - ?1,
                     status = CASE WHEN left_to_settle - ?1 = 0 THEN 'settled' ELSE status END,
                     settled_at = CASE WHEN left_to_settle - ?1 = 0 THEN ?2 ELSE settled_at END,
                     settled_by = CASE WHEN left_to_settle - ?1 = 0 THEN ?3 ELSE settled_by END
                 WHERE id = ?4 AND status = 'waiting' AND left_to_settle >= ?1",
                params![amount.0, now_string(), user.id, w.id],
            )?;
            if changed != 1 {
                return invalid(format!("Bill {} changed while you were looking at it. Open it again", w.number));
            }
            let mut j = Journal::new();
            let (what, detail) = match &how {
                Settle::Money { mode, upi_id, utr } => {
                    let (account, upi) = money_account(tx, *mode, *upi_id, true)?;
                    let to = match upi {
                        Some(id) => format!(" to {}", upi_by_id(tx, id)?.label()),
                        None => String::new(),
                    };
                    let memo = format!("{} for bill {}{to}", if *mode == PaymentMode::Upi { "UPI received".to_string() } else { format!("Paid by {} instead of UPI", mode.label().to_lowercase()) }, w.number);
                    let customer: Option<i64> = tx.query_row("SELECT customer_id FROM sales_invoices WHERE id = ?1", [w.invoice_id], |r| r.get(0))?;
                    record_payment(
                        tx,
                        &Pay {
                            incoming: true,
                            party_type: if customer.is_some() { "customer" } else { "none" },
                            party_id: customer,
                            mode: *mode,
                            account: &account,
                            upi_id: upi,
                            amount,
                            date: day,
                            doc_type: "sale",
                            doc_id: w.invoice_id,
                            note: &memo,
                            user_id: user.id,
                            utr,
                        },
                    )?;
                    tx.execute("UPDATE sales_invoices SET paid = paid + ?1 WHERE id = ?2", params![amount.0, w.invoice_id])?;
                    j.debit(&account, amount, &memo).credit(acct::UPI_WAITING, amount, &memo);
                    let utr_note = if utr.is_empty() { String::new() } else { format!(" UTR {utr}") };
                    (memo.clone(), format!("{} {}{utr_note}", w.number, amount.to_plain()))
                }
                Settle::Dues { new_customer } => {
                    if let Some((name, phone)) = new_customer {
                        let existing: Option<i64> = tx.query_row("SELECT id FROM customers WHERE phone = ?1", [phone], |r| r.get(0)).optional()?;
                        let cid = match existing {
                            Some(id) => id,
                            None => {
                                tx.execute("INSERT INTO customers(name, phone, created_at) VALUES (?1, ?2, ?3)", params![retail_domain::casing::proper(name), phone, now_string()])?;
                                tx.last_insert_rowid()
                            }
                        };
                        tx.execute(
                            "UPDATE sales_invoices SET customer_id = ?1, customer_name = ?2, customer_phone = ?3 WHERE id = ?4",
                            params![cid, name, phone, w.invoice_id],
                        )?;
                    }
                    tx.execute("UPDATE sales_invoices SET due = due + ?1 WHERE id = ?2", params![amount.0, w.invoice_id])?;
                    let memo = format!("UPI not paid on bill {}, kept as dues", w.number);
                    j.debit(acct::RECEIVABLES, amount, &memo).credit(acct::UPI_WAITING, amount, &memo);
                    (memo, format!("{} {}", w.number, amount.to_plain()))
                }
            };
            post_journal(tx, day, "upi_wait", w.id, &what, Some(user.id), &j)?;
            audit(tx, Some(user.id), "upi.settle", "sale", Some(w.invoice_id), &format!("{what} | {detail}"))
        })
    }
}

enum Settle<'a> {
    Money { mode: PaymentMode, upi_id: Option<i64>, utr: &'a str },
    Dues { new_customer: Option<(String, String)> },
}

/// What is left of one bill's dues after the customer's payments, which clear the oldest
/// bills and old dues first (as dues by age counts them).
fn bill_dues_left(conn: &Connection, customer_id: i64, invoice_id: i64) -> StoreResult<Paise> {
    let mut paid: i64 = conn.query_row(
        "SELECT COALESCE(SUM(amount), 0) FROM payments WHERE party_type = 'customer' AND party_id = ?1 AND doc_type = 'due_receipt'",
        [customer_id],
        |r| r.get(0),
    )?;
    let mut st = conn.prepare(
        "SELECT kind, id, amount FROM (
            SELECT 1 AS kind, id, date, due AS amount FROM sales_invoices WHERE customer_id = ?1 AND status = 'final' AND tailoring_book = 0 AND due > 0
            UNION ALL SELECT 0, id, date, amount FROM opening_balances WHERE party_type = 'customer' AND party_id = ?1)
         ORDER BY date, kind, id",
    )?;
    let charges: Vec<(i64, i64, i64)> = st.query_map([customer_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
    for (kind, id, amount) in charges {
        let used = paid.min(amount).max(0);
        paid -= used;
        if kind == 1 && id == invoice_id {
            return Ok(Paise(amount - used));
        }
    }
    Ok(Paise::ZERO)
}

/// Bills still waiting for UPI, for checks such as end-of-day closing.
pub(crate) fn waiting_numbers(conn: &Connection) -> StoreResult<Vec<String>> {
    let mut st = conn.prepare("SELECT i.number FROM upi_waits w JOIN sales_invoices i ON i.id = w.invoice_id WHERE w.status = 'waiting' ORDER BY w.id")?;
    let rows = st.query_map([], |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}
