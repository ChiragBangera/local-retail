//! Verified backups using SQLite's online backup API (PRD §20.2). Copying the live file is
//! never presented as a backup.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, MAIN_DB, OpenFlags, OptionalExtension, params};

use crate::clock::now_string;
use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// Settings key for the second backup folder; empty or missing means none.
const SECOND_DIR: &str = "backup.second_dir";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupRecord {
    pub at: String,
    pub kind: String,
    pub path: String,
    pub size_bytes: i64,
    pub verified: bool,
    pub error: String,
    /// A copy in the second backup folder.
    pub second: bool,
    /// A locked copy in the cloud folder ([`crate::cloud`]).
    pub cloud: bool,
}

const COLUMNS: &str = "at, kind, path, size_bytes, verified, error, place";

fn record(r: &rusqlite::Row) -> rusqlite::Result<BackupRecord> {
    Ok(BackupRecord { at: r.get(0)?, kind: r.get(1)?, path: r.get(2)?, size_bytes: r.get(3)?, verified: r.get(4)?, error: r.get(5)?, second: r.get::<_, String>(6)? == "second", cloud: r.get::<_, String>(6)? == "cloud" })
}

/// Where a backup goes: `LocalRetail-YYYYMMDD-HHMMSS.sqlite3` in `dir`, or with `-2`, `-3`
/// added when a backup was already made in that second, so one never overwrites another.
fn backup_file(dir: &Path, at: &str) -> PathBuf {
    let stamp: String = at.chars().filter(|c| c.is_ascii_digit()).collect();
    let base = format!("LocalRetail-{}-{}", &stamp[..8], &stamp[8..]);
    let mut file = dir.join(format!("{base}.sqlite3"));
    let mut n = 2;
    while file.exists() {
        file = dir.join(format!("{base}-{n}.sqlite3"));
        n += 1;
    }
    file
}

/// Makes a backup one self-contained file: the live database runs in WAL mode, and a copy of
/// it would otherwise leave `-wal` and `-shm` files beside it each time it is opened, which a
/// pen drive copy would not carry.
pub(crate) fn finish_copy(path: &Path) -> Result<(), String> {
    single_file(path)
}

fn single_file(path: &Path) -> Result<(), String> {
    let conn = Connection::open(path).map_err(|e| format!("cannot open: {e}"))?;
    conn.pragma_update(None, "journal_mode", "DELETE").map_err(|e| format!("cannot finish the file: {e}"))?;
    drop(conn);
    remove_sidecars(path);
    Ok(())
}

/// Removes the `-wal` and `-shm` files SQLite may leave beside a database file.
fn remove_sidecars(path: &Path) {
    for ext in ["-wal", "-shm"] {
        let mut side = path.as_os_str().to_owned();
        side.push(ext);
        let _ = std::fs::remove_file(PathBuf::from(side));
    }
}

/// Checks that a backup file opens, passes SQLite's integrity check, and holds a company.
pub fn verify_backup(path: &Path) -> Result<(), String> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| format!("cannot open: {e}"))?;
    let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).map_err(|e| format!("cannot check: {e}"))?;
    if check != "ok" {
        return Err(format!("integrity check failed: {check}"));
    }
    let has_company: bool = conn
        .query_row("SELECT EXISTS(SELECT 1 FROM company)", [], |r| r.get(0))
        .map_err(|e| format!("not a shop backup: {e}"))?;
    if !has_company {
        return Err("the backup has no company in it".into());
    }
    Ok(())
}

impl Store {
    /// Writes `LocalRetail-YYYYMMDD-HHMMSS.sqlite3` into `dir`, verifies it, and records it.
    pub fn backup_now(&mut self, dir: &Path, kind: &str) -> StoreResult<BackupRecord> {
        if !matches!(kind, "first" | "manual" | "automatic") {
            return invalid("Unknown backup kind");
        }
        std::fs::create_dir_all(dir)?;
        let file = backup_file(dir, &now_string());
        let result = self
            .conn()
            .backup(MAIN_DB, &file, None::<fn(rusqlite::backup::Progress)>)
            .map_err(|e| format!("could not write the backup: {e}"))
            .and_then(|_| single_file(&file))
            .and_then(|_| verify_backup(&file));
        let size = std::fs::metadata(&file).map(|m| m.len() as i64).unwrap_or(0);
        let rec = BackupRecord {
            at: now_string(),
            kind: kind.to_string(),
            path: file.display().to_string(),
            size_bytes: size,
            verified: result.is_ok(),
            error: result.err().unwrap_or_default(),
            second: false,
            cloud: false,
        };
        self.record_backup(&rec)?;
        Ok(rec)
    }

    pub(crate) fn record_backup(&self, rec: &BackupRecord) -> StoreResult<()> {
        self.conn().execute(
            "INSERT INTO backups(at, kind, path, size_bytes, verified, error, place) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![rec.at, rec.kind, rec.path, rec.size_bytes, rec.verified, rec.error, if rec.cloud { "cloud" } else if rec.second { "second" } else { "main" }],
        )?;
        Ok(())
    }

    /// The second backup folder, if the owner chose one.
    pub fn second_backup_dir(&self) -> StoreResult<Option<PathBuf>> {
        Ok(self.setting(SECOND_DIR)?.filter(|d| !d.trim().is_empty()).map(PathBuf::from))
    }

    /// Sets the second backup folder (a pen drive, another disk, or a synced folder), or
    /// removes it with `None`. It must not be the main backup folder.
    pub fn set_second_backup_dir(&mut self, owner: &User, dir: Option<&Path>) -> StoreResult<()> {
        require_owner(owner)?;
        if let Some(d) = dir {
            let main = self.company()?.backup_dir;
            let same = |a: &Path, b: &Path| a == b || (a.canonicalize().ok().is_some() && a.canonicalize().ok() == b.canonicalize().ok());
            if !main.trim().is_empty() && same(d, Path::new(main.trim())) {
                return invalid("That is the main backup folder. Choose a pen drive, another disk, or a synced folder");
            }
        }
        let value = dir.map(|d| d.display().to_string()).unwrap_or_default();
        self.tx(|tx| {
            tx.execute(
                "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                (SECOND_DIR, &value),
            )?;
            audit(tx, Some(owner.id), "backup.second_folder", "settings", None, if value.is_empty() { "removed" } else { &value })
        })
    }

    /// Copies a checked backup into `dir` (the second folder), checks the copy, and records
    /// it, failed or not: a pen drive that is not plugged in is a failed copy, not an error.
    pub fn copy_backup(&mut self, rec: &BackupRecord, dir: &Path) -> StoreResult<BackupRecord> {
        if !rec.verified {
            return invalid("Only a checked backup is copied");
        }
        let at = now_string();
        let file = Path::new(&rec.path).file_name().map(|n| dir.join(n)).unwrap_or_else(|| backup_file(dir, &at));
        let result = if !dir.exists() && dir.parent().is_some_and(|p| !p.exists()) {
            Err("the folder is not there (is the pen drive plugged in?)".to_string())
        } else {
            std::fs::create_dir_all(dir)
                .and_then(|_| std::fs::copy(&rec.path, &file))
                .map_err(|e| format!("could not copy it there: {e}"))
                .and_then(|_| verify_backup(&file))
        };
        let size = std::fs::metadata(&file).map(|m| m.len() as i64).unwrap_or(0);
        let copy = BackupRecord {
            at,
            kind: rec.kind.clone(),
            path: file.display().to_string(),
            size_bytes: size,
            verified: result.is_ok(),
            error: result.err().unwrap_or_default(),
            second: true,
            cloud: false,
        };
        self.record_backup(&copy)?;
        Ok(copy)
    }

    /// The newest checked copy in the cloud folder.
    pub fn last_cloud_backup(&self) -> StoreResult<Option<BackupRecord>> {
        Ok(self.conn().query_row(&format!("SELECT {COLUMNS} FROM backups WHERE verified = 1 AND place = 'cloud' ORDER BY id DESC LIMIT 1"), [], record).optional()?)
    }

    /// The newest checked copy in the second folder.
    pub fn last_second_backup(&self) -> StoreResult<Option<BackupRecord>> {
        Ok(self.conn().query_row(&format!("SELECT {COLUMNS} FROM backups WHERE verified = 1 AND place = 'second' ORDER BY id DESC LIMIT 1"), [], record).optional()?)
    }

    /// The newest checked backup in the main folder.
    pub fn last_verified_backup(&self) -> StoreResult<Option<BackupRecord>> {
        Ok(self.conn().query_row(&format!("SELECT {COLUMNS} FROM backups WHERE verified = 1 AND place = 'main' ORDER BY id DESC LIMIT 1"), [], record).optional()?)
    }

    pub fn backups(&self, limit: i64) -> StoreResult<Vec<BackupRecord>> {
        let mut st = self.conn().prepare(&format!("SELECT {COLUMNS} FROM backups ORDER BY id DESC LIMIT ?1"))?;
        let rows = st.query_map([limit], record)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Keeps the newest `keep` automatic backups in each folder and deletes older ones made
    /// by the app.
    pub fn prune_automatic_backups(&self, keep: usize) -> StoreResult<usize> {
        let mut rows: Vec<String> = Vec::new();
        for place in ["main", "second"] {
            let mut st = self.conn().prepare("SELECT path FROM backups WHERE kind = 'automatic' AND verified = 1 AND place = ?1 ORDER BY id DESC")?;
            let paths: Vec<String> = st.query_map([place], |r| r.get(0))?.collect::<Result<_, _>>()?;
            rows.extend(paths.into_iter().skip(keep));
        }
        let mut removed = 0;
        for path in rows {
            let p = Path::new(&path);
            let is_ours = p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("LocalRetail-") && n.ends_with(".sqlite3"));
            if is_ours && p.exists() && std::fs::remove_file(p).is_ok() {
                remove_sidecars(p);
                removed += 1;
            }
        }
        Ok(removed)
    }
}
