//! Photos and PDFs of vendor bills (PRD §9.1, §9.3): kept in the shop database with the bill
//! they belong to, so every backup is still one checked file and carries them, and a restore
//! brings them back with the bills (§20.2, §20.3). The app makes photos smaller before they
//! come here; this module checks what a file is, how big it is, and who may add or remove it.
//!
//! A draft's files are whoever enters the draft's to change, saved with the draft. A bill added
//! to stock is the owner's record: only the owner adds a file to it later or removes one, and
//! every change is in the activity log. The accountant only looks.

use rusqlite::{Connection, OptionalExtension, params};

use crate::clock::now_string;
use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

/// The largest file kept, so backups stay small enough to copy to a pen drive.
pub const MAX_FILE_BYTES: usize = 10 * 1024 * 1024;
/// The most files one vendor bill keeps.
pub const MAX_FILES: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Jpeg,
    Png,
    Pdf,
}

impl FileKind {
    /// What the file is, from its first bytes (never from its name).
    pub fn sniff(bytes: &[u8]) -> Option<FileKind> {
        if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(FileKind::Jpeg)
        } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(FileKind::Png)
        } else if bytes.starts_with(b"%PDF-") {
            Some(FileKind::Pdf)
        } else {
            None
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            FileKind::Jpeg => "jpeg",
            FileKind::Png => "png",
            FileKind::Pdf => "pdf",
        }
    }

    pub(crate) fn parse(s: &str) -> FileKind {
        match s {
            "png" => FileKind::Png,
            "pdf" => FileKind::Pdf,
            _ => FileKind::Jpeg,
        }
    }

    /// The file name ending the computer's own viewer expects.
    pub fn ext(self) -> &'static str {
        match self {
            FileKind::Jpeg => "jpg",
            FileKind::Png => "png",
            FileKind::Pdf => "pdf",
        }
    }

    pub fn is_photo(self) -> bool {
        self != FileKind::Pdf
    }
}

/// An iPhone photo in the HEIC (HEIF) format, which the app cannot read: recognised so it can
/// say what to do instead of calling it an unknown file.
pub fn is_heic(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[4..8] == b"ftyp" && matches!(&bytes[8..12], b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"mif1" | b"msf1")
}

/// Shown when a file is not a photo or PDF the app keeps.
pub const NOT_A_BILL_FILE: &str = "Choose a photo (JPG or PNG) or a PDF of the bill";
/// Shown for an iPhone HEIC photo.
pub const HEIC_PHOTO: &str = "This photo is in the iPhone's HEIC format, which the app cannot open. Send it to yourself on WhatsApp and attach the copy WhatsApp saves, or choose a JPG";

/// Sizes as people read them: "412 KB", "3.4 MB".
pub fn size_text(bytes: i64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{} KB", ((bytes + 1023) / 1024).max(1))
    }
}

/// A file about to be kept with a bill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewBillFile {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// A file kept with a bill (without its bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BillFile {
    pub id: i64,
    pub bill_id: i64,
    pub name: String,
    pub kind: FileKind,
    pub size_bytes: i64,
    pub added_at: String,
    pub added_by: String,
}

/// One of the year's files for the accountant: a vendor bill's photo or PDF, or an expense
/// receipt, with what names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YearFile {
    pub id: i64,
    /// An expense receipt rather than a vendor bill's file.
    pub expense: bool,
    pub name: String,
    pub kind: FileKind,
    pub size_bytes: i64,
    /// The bill date, or the day the expense was paid.
    pub date: String,
    /// The vendor, or the expense head.
    pub who: String,
    /// The vendor's bill number, or the expense's note.
    pub what: String,
}

impl YearFile {
    /// The file's name in the folder: "2026-04-12 Metro Apparel MA-7.pdf", or "2026-05-01
    /// Rent November.jpg", without characters Windows refuses in a name.
    pub fn file_name(&self) -> String {
        let stem = [self.date.as_str(), self.who.as_str(), self.what.as_str()].iter().map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
        let stem: String = stem.chars().map(|c| if "\\/:*?\"<>|".contains(c) || c.is_control() { '-' } else { c }).take(120).collect();
        format!("{}.{}", stem.trim_end_matches(['.', ' ']), self.kind.ext())
    }
}

/// The same file kept with another vendor bill: likely a mix-up, which the app mentions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SameFile {
    pub bill_id: i64,
    pub vendor: String,
    pub supplier_bill_no: String,
}

/// The file's own name without any folder, with the ending its contents need, at most 120
/// characters: "IMG-20261121-WA0003.jpg".
pub fn clean_name(name: &str, kind: FileKind) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let base: String = base.chars().filter(|c| !c.is_control()).collect();
    let base = base.trim();
    // A photo or document ending is replaced by the one the contents need ("scan.png" made
    // smaller is "scan.jpg"); any other dot belongs to the name.
    const ENDINGS: &[&str] = &["jpg", "jpeg", "png", "pdf", "heic", "heif", "webp", "gif", "bmp", "tif", "tiff"];
    let (stem, ext) = match base.rsplit_once('.') {
        Some((s, e)) if !s.trim().is_empty() && ENDINGS.contains(&e.to_ascii_lowercase().as_str()) => (s.trim(), e.to_ascii_lowercase()),
        _ => (base, String::new()),
    };
    let stem = if stem.is_empty() { if kind.is_photo() { "Bill photo" } else { "Bill" } } else { stem };
    let stem: String = stem.chars().take(110).collect();
    let fits = ext == kind.ext() || (kind == FileKind::Jpeg && ext == "jpeg");
    format!("{stem}.{}", if fits { ext.as_str() } else { kind.ext() })
}

const COLUMNS: &str = "f.id, f.bill_id, f.name, f.kind, f.size_bytes, f.added_at, COALESCE(u.name, '')";
const EXPENSE_COLUMNS: &str = "f.id, f.payment_id, f.name, f.kind, f.size_bytes, f.added_at, COALESCE(u.name, '')";

/// An expense is a payment out recorded as one.
fn expense_exists(conn: &Connection, payment_id: i64) -> StoreResult<()> {
    let found: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM payments WHERE id = ?1 AND doc_type = 'expense')", [payment_id], |r| r.get(0))?;
    if found { Ok(()) } else { Err(StoreError::NotFound("That expense".into())) }
}

/// Checks and keeps one receipt with an expense, inside the caller's transaction.
pub(crate) fn attach_expense_in(tx: &Connection, user: &User, payment_id: i64, file: &NewBillFile) -> StoreResult<i64> {
    let (name, kind) = check_new(tx, EXPENSE, payment_id, file)?;
    let size = file.bytes.len() as i64;
    tx.execute(
        "INSERT INTO expense_files(payment_id, name, kind, size_bytes, added_at, added_by, bytes) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![payment_id, name, kind.as_str(), size, now_string(), user.id, file.bytes],
    )?;
    let id = tx.last_insert_rowid();
    audit(tx, Some(user.id), "expense.file_add", "expense", Some(payment_id), &format!("{name} ({})", size_text(size)))?;
    Ok(id)
}

fn file_row(r: &rusqlite::Row) -> rusqlite::Result<BillFile> {
    Ok(BillFile { id: r.get(0)?, bill_id: r.get(1)?, name: r.get(2)?, kind: FileKind::parse(&r.get::<_, String>(3)?), size_bytes: r.get(4)?, added_at: r.get(5)?, added_by: r.get(6)? })
}

fn bill_status(conn: &Connection, bill_id: i64) -> StoreResult<String> {
    conn.query_row("SELECT status FROM purchase_bills WHERE id = ?1", [bill_id], |r| r.get(0)).optional()?.ok_or_else(|| StoreError::NotFound("Vendor bill".into()))
}

/// Where files are kept: a vendor bill's or an expense's.
#[derive(Clone, Copy)]
struct Holder {
    table: &'static str,
    column: &'static str,
    /// "A vendor bill", "An expense".
    one: &'static str,
    /// "this bill", "this expense".
    this: &'static str,
}

const BILL: Holder = Holder { table: "purchase_bill_files", column: "bill_id", one: "A vendor bill", this: "this bill" };
const EXPENSE: Holder = Holder { table: "expense_files", column: "payment_id", one: "An expense", this: "this expense" };

/// Checks a file before it is kept with `id`: a photo or PDF, not too big, not one too many,
/// and not the same file twice. Returns its name and kind.
fn check_new(tx: &Connection, h: Holder, id: i64, file: &NewBillFile) -> StoreResult<(String, FileKind)> {
    let Some(kind) = FileKind::sniff(&file.bytes) else {
        return invalid(if is_heic(&file.bytes) { HEIC_PHOTO } else { NOT_A_BILL_FILE });
    };
    let name = clean_name(&file.name, kind);
    if file.bytes.len() > MAX_FILE_BYTES {
        return invalid(format!(
            "{name} is {}. The app keeps files up to {} so backups stay small. Scan it again in black and white or at a lower quality, or photograph the pages instead",
            size_text(file.bytes.len() as i64),
            size_text(MAX_FILE_BYTES as i64)
        ));
    }
    let count: i64 = tx.query_row(&format!("SELECT COUNT(*) FROM {} WHERE {} = ?1", h.table, h.column), [id], |r| r.get(0))?;
    if count as usize >= MAX_FILES {
        return invalid(format!("{} keeps up to {MAX_FILES} photos or PDFs. Remove one first, or put the pages in one PDF", h.one));
    }
    let twice: bool = tx.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM {} WHERE {} = ?1 AND size_bytes = ?2 AND bytes = ?3)", h.table, h.column),
        params![id, file.bytes.len() as i64, file.bytes],
        |r| r.get(0),
    )?;
    if twice {
        return invalid(format!("{name} is already kept with {}", h.this));
    }
    Ok((name, kind))
}

/// Checks and keeps one file with a bill, inside the caller's transaction.
pub(crate) fn attach_in(tx: &Connection, user: &User, bill_id: i64, file: &NewBillFile) -> StoreResult<i64> {
    let (name, kind) = check_new(tx, BILL, bill_id, file)?;
    let size = file.bytes.len() as i64;
    tx.execute(
        "INSERT INTO purchase_bill_files(bill_id, name, kind, size_bytes, added_at, added_by, bytes) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![bill_id, name, kind.as_str(), size, now_string(), user.id, file.bytes],
    )?;
    let id = tx.last_insert_rowid();
    audit(tx, Some(user.id), "purchase.file_add", "purchase_bill", Some(bill_id), &format!("{name} ({})", size_text(size)))?;
    Ok(id)
}

/// Removes one of a bill's files inside the caller's transaction; `bill_id` must be its bill.
pub(crate) fn remove_in(tx: &Connection, user: &User, bill_id: i64, file_id: i64) -> StoreResult<()> {
    let name: String = tx
        .query_row("SELECT name FROM purchase_bill_files WHERE id = ?1 AND bill_id = ?2", [file_id, bill_id], |r| r.get(0))
        .optional()?
        .ok_or_else(|| StoreError::NotFound("That photo or PDF".into()))?;
    tx.execute("DELETE FROM purchase_bill_files WHERE id = ?1", [file_id])?;
    audit(tx, Some(user.id), "purchase.file_remove", "purchase_bill", Some(bill_id), &name)
}

impl Store {
    /// The files kept with a vendor bill, in the order they were added.
    pub fn bill_files(&self, bill_id: i64) -> StoreResult<Vec<BillFile>> {
        let mut st = self.conn().prepare(&format!("SELECT {COLUMNS} FROM purchase_bill_files f LEFT JOIN users u ON u.id = f.added_by WHERE f.bill_id = ?1 ORDER BY f.id"))?;
        let rows = st.query_map([bill_id], file_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// One file with its bytes, to open or save a copy.
    pub fn bill_file(&self, file_id: i64) -> StoreResult<(BillFile, Vec<u8>)> {
        self.conn()
            .query_row(&format!("SELECT {COLUMNS}, f.bytes FROM purchase_bill_files f LEFT JOIN users u ON u.id = f.added_by WHERE f.id = ?1"), [file_id], |r| Ok((file_row(r)?, r.get(7)?)))
            .optional()?
            .ok_or_else(|| StoreError::NotFound("That photo or PDF".into()))
    }

    /// Keeps a file with a bill straight away. A draft's files are usually saved with the
    /// draft instead (`save_purchase_draft_with_files`); a bill already added to stock takes a
    /// file only from the owner.
    pub fn attach_bill_file(&mut self, user: &User, bill_id: i64, file: &NewBillFile) -> StoreResult<BillFile> {
        if bill_status(self.conn(), bill_id)? == "posted" {
            require_owner(user)?;
        }
        let id = self.tx(|tx| attach_in(tx, user, bill_id, file))?;
        Ok(self.bill_file(id)?.0)
    }

    /// Removes a file from a bill. On a bill already added to stock, only the owner may.
    pub fn remove_bill_file(&mut self, user: &User, file_id: i64) -> StoreResult<()> {
        let bill_id: i64 = self
            .conn()
            .query_row("SELECT bill_id FROM purchase_bill_files WHERE id = ?1", [file_id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| StoreError::NotFound("That photo or PDF".into()))?;
        if bill_status(self.conn(), bill_id)? == "posted" {
            require_owner(user)?;
        }
        self.tx(|tx| remove_in(tx, user, bill_id, file_id))
    }

    /// Other vendor bills that keep exactly the same file as `file_id`.
    pub fn same_file_elsewhere(&self, file_id: i64) -> StoreResult<Vec<SameFile>> {
        let mut st = self.conn().prepare(
            "SELECT b.id, v.name, b.supplier_bill_no FROM purchase_bill_files f
             JOIN purchase_bill_files o ON o.id <> f.id AND o.bill_id <> f.bill_id AND o.size_bytes = f.size_bytes AND o.bytes = f.bytes
             JOIN purchase_bills b ON b.id = o.bill_id JOIN vendors v ON v.id = b.vendor_id
             WHERE f.id = ?1 GROUP BY b.id ORDER BY b.id",
        )?;
        let rows = st.query_map([file_id], |r| Ok(SameFile { bill_id: r.get(0)?, vendor: r.get(1)?, supplier_bill_no: r.get(2)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// How many bill and receipt files the shop keeps and their size in all (every backup
    /// carries them).
    pub fn bill_files_total(&self) -> StoreResult<(i64, i64)> {
        Ok(self.conn().query_row(
            "SELECT COUNT(*), COALESCE(SUM(size_bytes), 0) FROM (SELECT size_bytes FROM purchase_bill_files UNION ALL SELECT size_bytes FROM expense_files)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    /// The year's files for the accountant (PRD §19.4): every photo or PDF kept with a vendor
    /// bill in stock dated `from` to `to`, and with an expense paid then, oldest first.
    pub fn files_between(&self, from: time::Date, to: time::Date) -> StoreResult<Vec<YearFile>> {
        let (f, t) = (crate::clock::fmt_date(from), crate::clock::fmt_date(to));
        let mut out: Vec<YearFile> = Vec::new();
        {
            let mut st = self.conn().prepare(
                "SELECT f.id, f.name, f.kind, f.size_bytes, b.bill_date, v.name, b.supplier_bill_no FROM purchase_bill_files f
                 JOIN purchase_bills b ON b.id = f.bill_id JOIN vendors v ON v.id = b.vendor_id
                 WHERE b.status = 'posted' AND b.bill_date BETWEEN ?1 AND ?2 ORDER BY b.bill_date, b.id, f.id",
            )?;
            let rows = st.query_map([&f, &t], |r| {
                Ok(YearFile { id: r.get(0)?, expense: false, name: r.get(1)?, kind: FileKind::parse(&r.get::<_, String>(2)?), size_bytes: r.get(3)?, date: r.get(4)?, who: r.get(5)?, what: r.get(6)? })
            })?;
            out.extend(rows.collect::<Result<Vec<_>, _>>()?);
        }
        {
            let mut st = self.conn().prepare(
                "SELECT f.id, f.name, f.kind, f.size_bytes, p.date, COALESCE(a.name, 'Expense'), p.note FROM expense_files f
                 JOIN payments p ON p.id = f.payment_id
                 LEFT JOIN journals j ON j.doc_type = 'expense' AND j.doc_id = p.id
                 LEFT JOIN journal_lines l ON l.journal_id = j.id AND l.debit > 0
                 LEFT JOIN accounts a ON a.code = l.account_code AND a.kind = 'expense'
                 WHERE p.date BETWEEN ?1 AND ?2 AND a.code IS NOT NULL ORDER BY p.date, p.id, f.id",
            )?;
            let rows = st.query_map([&f, &t], |r| {
                let head: String = r.get(5)?;
                let note: String = r.get(6)?;
                let note = note.strip_prefix(&format!("{head}:")).map(|n| n.trim().to_string()).unwrap_or(note);
                Ok(YearFile { id: r.get(0)?, expense: true, name: r.get(1)?, kind: FileKind::parse(&r.get::<_, String>(2)?), size_bytes: r.get(3)?, date: r.get(4)?, who: head, what: note })
            })?;
            out.extend(rows.collect::<Result<Vec<_>, _>>()?);
        }
        out.sort_by(|a, b| a.date.cmp(&b.date).then(a.expense.cmp(&b.expense)));
        Ok(out)
    }

    /// The receipts kept with an expense (its payment), in the order they were added. A
    /// [`BillFile`]'s `bill_id` is the expense here.
    pub fn expense_files(&self, payment_id: i64) -> StoreResult<Vec<BillFile>> {
        let mut st = self.conn().prepare(&format!("SELECT {EXPENSE_COLUMNS} FROM expense_files f LEFT JOIN users u ON u.id = f.added_by WHERE f.payment_id = ?1 ORDER BY f.id"))?;
        let rows = st.query_map([payment_id], file_row)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// One receipt with its bytes, to open or save a copy.
    pub fn expense_file(&self, file_id: i64) -> StoreResult<(BillFile, Vec<u8>)> {
        self.conn()
            .query_row(&format!("SELECT {EXPENSE_COLUMNS}, f.bytes FROM expense_files f LEFT JOIN users u ON u.id = f.added_by WHERE f.id = ?1"), [file_id], |r| Ok((file_row(r)?, r.get(7)?)))
            .optional()?
            .ok_or_else(|| StoreError::NotFound("That receipt".into()))
    }

    /// Keeps a receipt with an expense recorded earlier. Owner only, like the expense.
    pub fn attach_expense_file(&mut self, owner: &User, payment_id: i64, file: &NewBillFile) -> StoreResult<BillFile> {
        require_owner(owner)?;
        expense_exists(self.conn(), payment_id)?;
        let id = self.tx(|tx| attach_expense_in(tx, owner, payment_id, file))?;
        Ok(self.expense_file(id)?.0)
    }

    /// Removes a receipt from an expense. Owner only.
    pub fn remove_expense_file(&mut self, owner: &User, file_id: i64) -> StoreResult<()> {
        require_owner(owner)?;
        self.tx(|tx| {
            let (payment_id, name): (i64, String) = tx
                .query_row("SELECT payment_id, name FROM expense_files WHERE id = ?1", [file_id], |r| Ok((r.get(0)?, r.get(1)?)))
                .optional()?
                .ok_or_else(|| StoreError::NotFound("That receipt".into()))?;
            tx.execute("DELETE FROM expense_files WHERE id = ?1", [file_id])?;
            audit(tx, Some(owner.id), "expense.file_remove", "expense", Some(payment_id), &name)
        })
    }
}
