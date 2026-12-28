//! SQLite persistence and the shop's application commands.
//!
//! Every business action (post a vendor bill, finalize a sale, deliver a tailoring order)
//! is one command that runs in one database transaction and writes its stock, money,
//! GST, journal, and audit effects together (PRD §21.2). Screens never write tables.

pub mod adjust;
pub mod backup;
pub mod bank;
pub mod bill_files;
pub mod browse;
pub mod budget;
pub mod campaigns;
pub mod cancel;
pub mod cat_budget;
pub mod catalog;
pub mod change_customer;
pub mod claims;
pub mod clock;
pub mod closing;
pub mod cloud;
pub mod combos;
pub mod credit;
pub mod credits;
pub mod customer_reports;
pub mod customers;
pub mod cuts;
pub mod db;
pub mod details;
pub mod dues;
pub mod full_count;
pub mod funding;
pub mod gst_export;
pub mod gst_scheme;
pub mod held;
pub mod import;
pub mod import_parties;
pub mod items;
pub mod labels;
/// "a brand", "an item": the word with its article.
pub(crate) fn lists_a(word: &str) -> String {
    let an = word.trim().chars().next().is_some_and(|c| "aeiouAEIOU".contains(c));
    format!("{} {word}", if an { "an" } else { "a" })
}

pub mod money;
pub mod names;
pub mod nobill;
pub mod old_records;
pub mod opening;
pub mod outcomes;
pub mod ownuse;
pub mod pairs;
pub mod oversight;
pub mod owing;
pub mod owners;
pub mod people;
pub mod phones;
pub mod parties;
pub mod posting;
pub mod price_lists;
pub mod purchase;
pub mod purchase_reports;
pub mod reorder;
pub mod reminders;
pub mod remove;
pub mod reports;
pub mod returns;
pub mod returns_reports;
pub mod same_vendor;
pub mod sale_calendar;
pub mod sale_plans;
pub mod sales;
pub mod setup;
pub mod shelf;
pub mod startup;
pub mod tailoring;
pub mod tailoring_money;
pub mod tailoring_phone;
pub mod vendor_history;
pub mod test_bill;
pub mod what_if;

use std::path::{Path, PathBuf};

use retail_domain::accounting::JournalError;
use retail_domain::purchase::PurchaseError;
use retail_domain::sale::SaleError;
use rusqlite::{Connection, Transaction};

pub type StoreResult<T> = Result<T, StoreError>;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// A problem the user can fix; the message is shown as-is.
    #[error("{0}")]
    Invalid(String),
    #[error("{0} was not found")]
    NotFound(String),
    /// The action needs the owner's PIN (and usually a reason).
    #[error("Owner approval needed: {0}")]
    NeedsApproval(String),
    #[error("That PIN is not correct")]
    WrongPin,
    #[error(transparent)]
    Sale(#[from] SaleError),
    #[error(transparent)]
    Purchase(#[from] PurchaseError),
    #[error("Accounting check failed: {0}")]
    Journal(#[from] JournalError),
    #[error("Database problem: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("File problem: {0}")]
    Io(#[from] std::io::Error),
    #[error("Data problem: {0}")]
    Json(#[from] serde_json::Error),
}

/// Why a change is refused in the accountant's session.
pub const READ_ONLY: &str = "the accountant can look at everything but change nothing; sign in as the owner or a cashier to do this";

pub fn invalid<T>(msg: impl Into<String>) -> StoreResult<T> {
    Err(StoreError::Invalid(msg.into()))
}

/// The shop database. Owns one SQLite connection.
pub struct Store {
    conn: Connection,
    path: Option<PathBuf>,
    /// Set while the accountant is signed in: they look, and nothing they do changes the
    /// shop's records (PRD §3.3).
    read_only: bool,
    /// Set while an employee (cashier) is signed in: reports, the books, and owner figures are
    /// not read (Users and Access PRD §5.2, §12).
    counter_only: bool,
}

impl Store {
    /// Opens (creating if needed) the database file and applies migrations.
    pub fn open(path: &Path) -> StoreResult<Store> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut conn = Connection::open(path)?;
        db::configure(&conn)?;
        db::migrate(&mut conn)?;
        names::load(&conn)?;
        Ok(Store { conn, path: Some(path.to_path_buf()), read_only: false, counter_only: false })
    }

    /// In-memory database for tests and previews.
    pub fn open_in_memory() -> StoreResult<Store> {
        let mut conn = Connection::open_in_memory()?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")?;
        db::migrate(&mut conn)?;
        names::load(&conn)?;
        Ok(Store { conn, path: None, read_only: false, counter_only: false })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// Makes every change refused (for the accountant's session) or allowed again.
    pub fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    /// Makes reports and the books refuse to be read (an employee's session) or allows them.
    pub fn set_counter_only(&mut self, counter_only: bool) {
        self.counter_only = counter_only;
    }

    pub fn is_counter_only(&self) -> bool {
        self.counter_only
    }

    /// Refuses in an employee's session: reports and the books are for the owner and the
    /// accountant (Users and Access PRD §5.2).
    pub(crate) fn books_open(&self) -> StoreResult<()> {
        if self.counter_only {
            return Err(StoreError::NeedsApproval("reports and the books are for the owner and the accountant".into()));
        }
        Ok(())
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Runs `f` in an IMMEDIATE transaction; commits on Ok, rolls back on Err. Refused while
    /// the accountant is signed in.
    pub fn tx<T>(&mut self, f: impl FnOnce(&Transaction) -> StoreResult<T>) -> StoreResult<T> {
        if self.read_only {
            return Err(StoreError::NeedsApproval(READ_ONLY.into()));
        }
        let tx = self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let out = f(&tx)?;
        tx.commit()?;
        Ok(out)
    }
}
