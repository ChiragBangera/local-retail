//! Opening the shop's data safely (PRD §24 Release hardening, built 2026-11-22): before the
//! app opens the database it looks at it without changing it. A database last opened by a newer
//! version is refused (an older app must never change records it does not understand); one
//! that an update is about to change is first copied and checked; and after the app did not
//! close properly the database is checked before use.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, MAIN_DB, OpenFlags};

use crate::clock::now_string;

/// What the database file holds, seen without changing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataState {
    /// No file yet, or an empty one: the shop is set up on this start.
    New,
    /// Up to date with this version.
    Ready,
    /// This version will update it: `pending` changes to make.
    NeedsUpdate { pending: usize },
    /// A newer version of the app changed it; these are the changes this version does not know.
    Newer { unknown: Vec<String> },
}

fn open_read_only(path: &Path) -> Result<Connection, String> {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| format!("the file cannot be opened: {e}"))
}

/// Looks at the database at `path` without changing it.
pub fn inspect(path: &Path) -> Result<DataState, String> {
    if !path.exists() || std::fs::metadata(path).map(|m| m.len() == 0).unwrap_or(true) {
        return Ok(DataState::New);
    }
    let conn = open_read_only(path)?;
    let has_table: bool = conn
        .query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations')", [], |r| r.get(0))
        .map_err(|e| format!("the file is not a shop database, or it is damaged: {e}"))?;
    if !has_table {
        return Ok(DataState::New);
    }
    let mut st = conn.prepare("SELECT name FROM schema_migrations").map_err(|e| e.to_string())?;
    let done: Vec<String> = st.query_map([], |r| r.get(0)).map_err(|e| e.to_string())?.collect::<Result<_, _>>().map_err(|e| e.to_string())?;
    let known: Vec<&str> = crate::db::migration_names().collect();
    let unknown: Vec<String> = done.iter().filter(|d| !known.contains(&d.as_str())).cloned().collect();
    if !unknown.is_empty() {
        return Ok(DataState::Newer { unknown });
    }
    let pending = known.iter().filter(|k| !done.iter().any(|d| d == *k)).count();
    Ok(if pending > 0 { DataState::NeedsUpdate { pending } } else { DataState::Ready })
}

/// SQLite's quick check of the whole file: `Ok` when nothing is damaged.
pub fn quick_check(path: &Path) -> Result<(), String> {
    let conn = open_read_only(path)?;
    let mut st = conn.prepare("PRAGMA quick_check").map_err(|e| format!("cannot check: {e}"))?;
    let lines: Vec<String> = st.query_map([], |r| r.get(0)).map_err(|e| format!("cannot check: {e}"))?.collect::<Result<_, _>>().map_err(|e| format!("cannot check: {e}"))?;
    if lines.len() == 1 && lines[0] == "ok" { Ok(()) } else { Err(lines.into_iter().take(3).collect::<Vec<_>>().join("; ")) }
}

/// How many copies made before updates are kept.
pub const KEEP_BEFORE_UPDATE: usize = 5;

/// Copies the database into `dir` before an update changes it, checks the copy, and keeps the
/// newest [`KEEP_BEFORE_UPDATE`]. Returns the copy's path.
pub fn copy_before_update(path: &Path, dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make the folder {}: {e}", dir.display()))?;
    let stamp: String = now_string().chars().filter(|c| c.is_ascii_digit()).collect();
    let mut file = dir.join(format!("LocalRetail-before-update-{}-{}.sqlite3", &stamp[..8], &stamp[8..]));
    let mut n = 2;
    while file.exists() {
        file = dir.join(format!("LocalRetail-before-update-{}-{}-{n}.sqlite3", &stamp[..8], &stamp[8..]));
        n += 1;
    }
    let conn = open_read_only(path)?;
    conn.backup(MAIN_DB, &file, None::<fn(rusqlite::backup::Progress)>).map_err(|e| format!("could not write the copy: {e}"))?;
    drop(conn);
    crate::backup::finish_copy(&file)?;
    quick_check(&file).map_err(|e| format!("the copy did not check out: {e}"))?;
    // The oldest copies go; the newest are kept.
    let mut copies: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|r| r.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("LocalRetail-before-update-") && n.ends_with(".sqlite3"))).collect())
        .unwrap_or_default();
    copies.sort_by_key(|p| (std::fs::metadata(p).and_then(|m| m.modified()).ok(), p.clone()));
    while copies.len() > KEEP_BEFORE_UPDATE {
        let _ = std::fs::remove_file(copies.remove(0));
    }
    Ok(file)
}

/// Puts a backup in place of the shop's database, after moving the current file (and SQLite's
/// files beside it) into `damaged_dir`. The backup is checked first; nothing changes if it is
/// not a usable backup.
pub fn restore_in_place(backup: &Path, db: &Path, damaged_dir: &Path) -> Result<PathBuf, String> {
    crate::backup::verify_backup(backup).map_err(|e| format!("This file is not a usable backup: {e}"))?;
    if let DataState::Newer { .. } = inspect(backup)? {
        return Err("This backup was made by a newer version of Local Retail. Install that version to restore it".into());
    }
    std::fs::create_dir_all(damaged_dir).map_err(|e| format!("cannot make the folder {}: {e}", damaged_dir.display()))?;
    let stamp: String = now_string().chars().filter(|c| c.is_ascii_digit()).collect();
    let kept = damaged_dir.join(format!("shop-set-aside-{stamp}.sqlite3"));
    if db.exists() {
        std::fs::rename(db, &kept).map_err(|e| format!("could not move the current data aside: {e}"))?;
    }
    for ext in ["-wal", "-shm"] {
        let mut side = db.as_os_str().to_owned();
        side.push(ext);
        let side = PathBuf::from(side);
        if side.exists() {
            let mut to = kept.as_os_str().to_owned();
            to.push(ext);
            let _ = std::fs::rename(&side, PathBuf::from(to));
        }
    }
    std::fs::copy(backup, db).map_err(|e| format!("could not copy the backup: {e}"))?;
    Ok(kept)
}

/// The records an update must never lose, by table.
const KEPT_TABLES: &[(&str, &str)] = &[
    ("sales_invoices", "bills"),
    ("sales_lines", "bill lines"),
    ("sales_returns", "credit notes"),
    ("payments", "payments"),
    ("journals", "entries in the books"),
    ("journal_lines", "lines in the books"),
    ("stock_movements", "stock movements"),
    ("products", "products"),
    ("variants", "sizes and colours"),
    ("customers", "customers"),
    ("vendors", "vendors"),
    ("purchase_bills", "vendor bills"),
    ("users", "people"),
];

/// The figures an update must never make worse (the user, 2026-11-27: updates installed
/// "without any degradation"), read without changing the data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Health {
    /// Every entry in the books has equal debits and credits, in each book.
    pub books_balance: bool,
    /// The stock's value less the stock account in the books, in paise (0 when they match).
    pub stock_gap: i64,
    /// (table, rows) for [`KEPT_TABLES`] that exist.
    pub counts: Vec<(String, i64)>,
}

impl Health {
    /// What is worse now than `before`, in words; empty when nothing is.
    pub fn worse_than(&self, before: &Health) -> Vec<String> {
        let mut out = Vec::new();
        if before.books_balance && !self.books_balance {
            out.push("the books no longer balance".to_string());
        }
        if self.stock_gap.abs() > before.stock_gap.abs() {
            out.push("the stock's value no longer matches the books".to_string());
        }
        for (table, was) in &before.counts {
            let Some((_, now)) = self.counts.iter().find(|(t, _)| t == table) else { continue };
            if now < was {
                let words = KEPT_TABLES.iter().find(|(t, _)| t == table).map_or(table.as_str(), |(_, w)| w);
                out.push(format!("{} of {was} {words} are missing", was - now));
            }
        }
        out
    }
}

/// The shop data's [`Health`], read without changing it.
pub fn health(path: &Path) -> Result<Health, String> {
    let conn = open_read_only(path)?;
    let e = |e: rusqlite::Error| format!("cannot read the data: {e}");
    let has = |table: &str| -> Result<bool, String> {
        conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)", [table], |r| r.get(0)).map_err(e)
    };
    let has_column = |table: &str, column: &str| -> Result<bool, String> {
        conn.query_row(&format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1)"), [column], |r| r.get(0)).map_err(e)
    };
    let (mut books_balance, mut stock_gap) = (true, 0);
    if has("journal_lines")? {
        let (d, c): (i64, i64) = conn.query_row("SELECT COALESCE(SUM(debit), 0), COALESCE(SUM(credit), 0) FROM journal_lines", [], |r| Ok((r.get(0)?, r.get(1)?))).map_err(e)?;
        let books = has_column("journal_lines", "book")?;
        let off: i64 = if books {
            conn.query_row("SELECT COUNT(*) FROM (SELECT book FROM journal_lines GROUP BY book HAVING SUM(debit) != SUM(credit))", [], |r| r.get(0)).map_err(e)?
        } else {
            0
        };
        books_balance = d == c && off == 0;
        if has("stock_balances")? {
            let stock: i64 = conn.query_row("SELECT COALESCE(SUM(value), 0) FROM stock_balances", [], |r| r.get(0)).map_err(e)?;
            let shop = if books { " AND book = 'shop'" } else { "" };
            let account: i64 = conn
                .query_row(&format!("SELECT COALESCE(SUM(debit) - SUM(credit), 0) FROM journal_lines WHERE account_code = ?1{shop}"), [retail_domain::accounting::acct::INVENTORY], |r| r.get(0))
                .map_err(e)?;
            stock_gap = stock - account;
        }
    }
    let mut counts = Vec::new();
    for (table, _) in KEPT_TABLES {
        if has(table)? {
            counts.push((table.to_string(), conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).map_err(e)?));
        }
    }
    Ok(Health { books_balance, stock_gap, counts })
}

impl crate::Store {
    /// Writes everything into the database file itself (SQLite's write-ahead log emptied), so
    /// the file is complete on its own: before an update's installer runs.
    pub fn checkpoint(&self) -> crate::StoreResult<()> {
        self.conn().query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }

    /// When the computer's date is earlier than the newest bill, credit note, or debit note:
    /// (today, that day). Bills are refused until the date is corrected.
    pub fn clock_behind(&self) -> crate::StoreResult<Option<(String, String)>> {
        let today = crate::clock::fmt_date(crate::clock::today());
        Ok(crate::posting::latest_gst_day(self.conn())?.filter(|l| *l > today).map(|l| (today, l)))
    }
}
