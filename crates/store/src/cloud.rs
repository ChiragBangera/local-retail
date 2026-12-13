//! Cloud backup (PRD §20.2, §24 Phase 5 B1): every checked backup is also copied, compressed
//! and locked, into a folder the shop's own OneDrive or Google Drive keeps in the cloud.
//!
//! The lock is an [age](https://age-encryption.org) file made for the shop's key. The computer
//! keeps only the key's public half, which can lock but not open, so automatic backups need
//! nobody to type anything. The other half, which opens the copies, is printed once for the
//! owner to keep at home and is never kept on the computer: someone who gets into the cloud
//! account, or the cloud company itself, cannot read the shop's data. The key is the
//! post-quantum kind age recommends for new keys, as copies may sit in the cloud for years.
//!
//! A copy is the checked backup file, gzip-compressed, then locked:
//! `LocalRetail-YYYYMMDD-HHMMSS.sqlite3.gz.age`. Anyone with the key can open it by hand with
//! the `age` and `gunzip` programs. The work on the file ([`make_copy`], [`open_copy`],
//! [`check_key`]) needs no database, so the app runs it away from the window's thread; the
//! store records what happened.

use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use age::secrecy::ExposeSecret;
use flate2::Crc;

use crate::backup::BackupRecord;
use crate::clock::{fmt_date, now_string, today};
use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

const DIR: &str = "backup.cloud_dir";
const LOCK: &str = "backup.cloud_lock";
const KEEP: &str = "backup.cloud_keep";
const KEY_MADE: &str = "backup.cloud_key_made";
const KEY_CHECKED: &str = "backup.cloud_key_checked";

/// How many copies the cloud folder keeps unless the owner chooses another number: about
/// two weeks of daily backups.
pub const DEFAULT_KEEP: usize = 14;
/// The owner is asked to check the printed key this often, so a lost or faded key is found
/// while the backups on the computer are still there.
pub const CHECK_KEY_DAYS: i64 = 90;
/// What a cloud copy's name ends with.
pub const COPY_END: &str = ".sqlite3.gz.age";

/// The shop's cloud backup, when it is on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudBackup {
    pub dir: PathBuf,
    /// The key's public half (`age1pq1…`): locks copies, cannot open them.
    pub lock: String,
    /// How many copies the folder keeps.
    pub keep: usize,
    /// When the key was made (YYYY-MM-DD).
    pub key_made: String,
    /// When the owner last showed the key works (YYYY-MM-DD).
    pub key_checked: String,
}

impl CloudBackup {
    /// Days since the owner last showed the key works.
    pub fn days_since_check(&self) -> i64 {
        crate::clock::parse_date(&self.key_checked).map(|d| (today() - d).whole_days()).unwrap_or(i64::MAX)
    }
}

/// A new key: the secret half to print, and the public half the computer keeps.
pub struct NewKey {
    /// `AGE-SECRET-KEY-PQ-1…`, in capitals.
    pub secret: String,
    pub lock: String,
}

/// Makes a new key for the shop's cloud copies.
pub fn new_key() -> NewKey {
    let id = age::pq::Identity::generate();
    NewKey { secret: id.to_string().expose_secret().to_string(), lock: id.to_public().to_string() }
}

/// Reads a key typed or scanned from the printed slip: spaces, line breaks, and small letters
/// are allowed, as the slip prints it in groups. The key's own check letters catch a mistyped
/// letter.
pub fn read_key(text: &str) -> Result<age::pq::Identity, String> {
    let clean: String = text.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_uppercase();
    if clean.is_empty() {
        return Err("Scan or type the backup recovery key".into());
    }
    if !clean.starts_with("AGE-SECRET-KEY-PQ-1") {
        return Err("That is not a backup recovery key: it starts AGE-SECRET-KEY-PQ-1".into());
    }
    age::pq::Identity::from_str(&clean).map_err(|_| "That key is not right: a letter is missing or mistyped. Check it against the printed slip".to_string())
}

/// The public half of a key typed or scanned from the slip.
pub fn lock_of(text: &str) -> Result<String, String> {
    read_key(text).map(|id| id.to_public().to_string())
}

/// The key as the slip prints it: the fixed start, then the rest in groups of five, four
/// groups a line, so it can be read and typed back.
pub fn key_lines(secret: &str) -> Vec<String> {
    let start = "AGE-SECRET-KEY-PQ-1";
    let rest: Vec<char> = secret.strip_prefix(start).unwrap_or(secret).chars().collect();
    let groups: Vec<String> = rest.chunks(5).map(|c| c.iter().collect()).collect();
    let mut lines = vec![start.to_string()];
    lines.extend(groups.chunks(4).map(|g| g.join(" ")));
    lines
}

/// The cloud copy's name for a backup file: its name with `.gz.age` added.
pub fn copy_name(backup: &Path) -> String {
    let name = backup.file_name().and_then(|n| n.to_str()).unwrap_or("LocalRetail.sqlite3");
    format!("{name}.gz.age")
}

/// What making one cloud copy came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudCopy {
    pub path: PathBuf,
    pub size_bytes: u64,
    /// Empty when the copy was written and read back whole.
    pub error: String,
}

/// Counts and checksums what passes through, to compare the file read back with what was
/// written.
struct Counting<W> {
    inner: W,
    crc: Crc,
}

impl<W: Write> Write for Counting<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.crc.update(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn file_crc(path: &Path) -> io::Result<(u64, u32)> {
    let mut f = BufReader::new(std::fs::File::open(path)?);
    let mut crc = Crc::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        crc.update(&buf[..n]);
    }
    Ok((crc.amount() as u64, crc.sum()))
}

fn write_copy(src: &Path, part: &Path, lock: &age::pq::Recipient) -> Result<(u64, u32), String> {
    let mut input = BufReader::new(std::fs::File::open(src).map_err(|e| format!("cannot read the backup: {e}"))?);
    let out = std::fs::File::create(part).map_err(|e| format!("cannot write in the cloud folder: {e}"))?;
    let counting = Counting { inner: BufWriter::new(out), crc: Crc::new() };
    let encryptor = age::Encryptor::with_recipients(std::iter::once(lock as &dyn age::Recipient)).map_err(|e| format!("cannot lock the copy: {e}"))?;
    let locked = encryptor.wrap_output(counting).map_err(|e| format!("cannot write in the cloud folder: {e}"))?;
    let mut gz = flate2::write::GzEncoder::new(locked, flate2::Compression::new(6));
    io::copy(&mut input, &mut gz).map_err(|e| format!("cannot write in the cloud folder: {e}"))?;
    let locked = gz.finish().map_err(|e| format!("cannot write in the cloud folder: {e}"))?;
    let counting = locked.finish().map_err(|e| format!("cannot write in the cloud folder: {e}"))?;
    let (amount, sum) = (counting.crc.amount() as u64, counting.crc.sum());
    let file = counting.inner.into_inner().map_err(|e| format!("cannot write in the cloud folder: {}", e.error()))?;
    file.sync_all().map_err(|e| format!("cannot write in the cloud folder: {e}"))?;
    Ok((amount, sum))
}

/// Compresses and locks the checked backup `src` into `dir` for the key's public half `lock`,
/// then reads the file back and compares it with what was written. It is written under a
/// `.part` name first and renamed only when whole, so the cloud never uploads half a copy.
pub fn make_copy(src: &Path, dir: &Path, lock: &str) -> CloudCopy {
    let path = dir.join(copy_name(src));
    let result = (|| {
        let lock = age::pq::Recipient::from_str(lock).map_err(|_| "the cloud backup key on this computer is damaged: make a new recovery key".to_string())?;
        if !dir.exists() {
            return Err("the cloud folder is not there (is OneDrive or Google Drive still on this computer?)".to_string());
        }
        // Half copies left by a computer that lost power while writing one go first.
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if name.starts_with("LocalRetail-") && name.ends_with(".gz.age.part") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        let part = dir.join(format!("{}.part", copy_name(src)));
        let written = write_copy(src, &part, &lock);
        let written = match written {
            Ok(w) => w,
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                return Err(e);
            }
        };
        let read = file_crc(&part).map_err(|e| format!("cannot read the copy back: {e}"));
        if read.as_ref().ok() != Some(&written) {
            let _ = std::fs::remove_file(&part);
            return Err(read.err().unwrap_or_else(|| "the copy read back differs from what was written".into()));
        }
        std::fs::rename(&part, &path).map_err(|e| format!("cannot finish the copy: {e}"))
    })();
    let size_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    CloudCopy { path, size_bytes, error: result.err().unwrap_or_default() }
}

fn unlock(src: &Path, key: &age::pq::Identity) -> Result<flate2::read::GzDecoder<age::stream::StreamReader<BufReader<std::fs::File>>>, String> {
    let file = std::fs::File::open(src).map_err(|e| format!("cannot open the copy: {e}"))?;
    let decryptor = age::Decryptor::new_buffered(BufReader::new(file)).map_err(|_| "this is not a cloud backup copy".to_string())?;
    let reader = decryptor.decrypt(std::iter::once(key as &dyn age::Identity)).map_err(|e| match e {
        age::DecryptError::NoMatchingKeys => "this key does not open this copy: it was locked with another recovery key".to_string(),
        e => format!("the copy could not be opened: {e}"),
    })?;
    Ok(flate2::read::GzDecoder::new(reader))
}

/// Opens a cloud copy with the key into `dest`, a plain backup file the usual restore then
/// checks.
pub fn open_copy(src: &Path, key: &age::pq::Identity, dest: &Path) -> Result<(), String> {
    let mut reader = unlock(src, key)?;
    let mut out = BufWriter::new(std::fs::File::create(dest).map_err(|e| format!("cannot write the opened copy: {e}"))?);
    let copied = io::copy(&mut reader, &mut out).map_err(|e| format!("the copy is damaged and could not be opened whole: {e}"));
    let flushed = out.flush().map_err(|e| format!("cannot write the opened copy: {e}"));
    if let Err(e) = copied.and(flushed) {
        let _ = std::fs::remove_file(dest);
        return Err(e);
    }
    Ok(())
}

/// Shows the key opens the copy `src`, reading it to the end without writing anything.
pub fn check_key(src: &Path, key: &age::pq::Identity) -> Result<(), String> {
    let mut reader = unlock(src, key)?;
    io::copy(&mut reader, &mut io::sink()).map_err(|e| format!("the copy is damaged and could not be read whole: {e}"))?;
    Ok(())
}

/// Whether two folders are the same one.
fn same_dir(a: &Path, b: &Path) -> bool {
    a == b || (a.canonicalize().ok().is_some() && a.canonicalize().ok() == b.canonicalize().ok())
}

impl Store {
    /// The cloud backup, if it is on.
    pub fn cloud_backup(&self) -> StoreResult<Option<CloudBackup>> {
        let dir = self.setting(DIR)?.filter(|d| !d.trim().is_empty());
        let lock = self.setting(LOCK)?.filter(|l| !l.trim().is_empty());
        let (Some(dir), Some(lock)) = (dir, lock) else { return Ok(None) };
        let keep = self.setting(KEEP)?.and_then(|k| k.parse().ok()).filter(|k| *k > 0).unwrap_or(DEFAULT_KEEP);
        Ok(Some(CloudBackup {
            dir: PathBuf::from(dir),
            lock,
            keep,
            key_made: self.setting(KEY_MADE)?.unwrap_or_default(),
            key_checked: self.setting(KEY_CHECKED)?.unwrap_or_default(),
        }))
    }

    fn check_cloud_dir(&self, dir: &Path) -> StoreResult<()> {
        let main = self.company()?.backup_dir;
        if !main.trim().is_empty() && same_dir(dir, Path::new(main.trim())) {
            return invalid("That is the main backup folder. Choose the OneDrive or Google Drive folder");
        }
        if self.second_backup_dir()?.is_some_and(|s| same_dir(dir, &s)) {
            return invalid("That is the second backup folder. Choose another folder for the locked copies");
        }
        Ok(())
    }

    /// Turns cloud backup on, or gives it a new key, with the folder and the key typed or
    /// scanned back from the slip just printed: it must be the key just made (`lock` is its
    /// public half), which proves the slip can be read before the computer forgets it.
    pub fn turn_on_cloud_backup(&mut self, owner: &User, dir: &Path, typed_key: &str, lock: &str) -> StoreResult<()> {
        require_owner(owner)?;
        self.check_cloud_dir(dir)?;
        let typed = match lock_of(typed_key) {
            Ok(l) => l,
            Err(e) => return invalid(e),
        };
        if typed != lock {
            return invalid("That is not the key just made. Scan or type the slip that was just printed");
        }
        let had = self.cloud_backup()?.is_some();
        let day = fmt_date(today());
        let dir_text = dir.display().to_string();
        self.tx(|tx| {
            for (k, v) in [(DIR, dir_text.as_str()), (LOCK, lock), (KEY_MADE, day.as_str()), (KEY_CHECKED, day.as_str())] {
                tx.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", (k, v))?;
            }
            audit(tx, Some(owner.id), if had { "backup.cloud_new_key" } else { "backup.cloud_on" }, "settings", None, &dir_text)
        })
    }

    /// Moves the cloud copies to another folder; the key stays.
    pub fn set_cloud_backup_dir(&mut self, owner: &User, dir: &Path) -> StoreResult<()> {
        require_owner(owner)?;
        if self.cloud_backup()?.is_none() {
            return invalid("Cloud backup is off");
        }
        self.check_cloud_dir(dir)?;
        let dir_text = dir.display().to_string();
        self.tx(|tx| {
            tx.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", (DIR, &dir_text))?;
            audit(tx, Some(owner.id), "backup.cloud_folder", "settings", None, &dir_text)
        })
    }

    /// How many copies the cloud folder keeps (1 to 60).
    pub fn set_cloud_keep(&mut self, owner: &User, keep: usize) -> StoreResult<()> {
        require_owner(owner)?;
        if !(1..=60).contains(&keep) {
            return invalid("Keep between 1 and 60 copies");
        }
        self.tx(|tx| {
            tx.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", (KEEP, keep.to_string()))?;
            audit(tx, Some(owner.id), "backup.cloud_keep", "settings", None, &keep.to_string())
        })
    }

    /// Turns cloud backup off. The copies already in the folder stay, and open with the
    /// printed key.
    pub fn turn_off_cloud_backup(&mut self, owner: &User) -> StoreResult<()> {
        require_owner(owner)?;
        self.tx(|tx| {
            tx.execute("DELETE FROM settings WHERE key IN (?1, ?2)", (DIR, LOCK))?;
            audit(tx, Some(owner.id), "backup.cloud_off", "settings", None, "")
        })
    }

    /// Records a cloud copy made by [`make_copy`] of the backup `of`.
    pub fn record_cloud_copy(&mut self, of: &BackupRecord, copy: &CloudCopy) -> StoreResult<BackupRecord> {
        let rec = BackupRecord {
            at: now_string(),
            kind: of.kind.clone(),
            path: copy.path.display().to_string(),
            size_bytes: copy.size_bytes as i64,
            verified: copy.error.is_empty(),
            error: copy.error.clone(),
            second: false,
            cloud: true,
        };
        self.record_backup(&rec)?;
        Ok(rec)
    }

    /// Keeps the newest `keep` copies the app made in the cloud folder, of any kind, and
    /// deletes older ones, so the free cloud space does not fill.
    pub fn prune_cloud_backups(&self, keep: usize) -> StoreResult<usize> {
        let mut st = self.conn().prepare("SELECT path FROM backups WHERE verified = 1 AND place = 'cloud' ORDER BY id DESC")?;
        let paths: Vec<String> = st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        let mut removed = 0;
        for path in paths.into_iter().skip(keep.max(1)) {
            let p = Path::new(&path);
            let ours = p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("LocalRetail-") && n.ends_with(COPY_END));
            if ours && p.exists() && std::fs::remove_file(p).is_ok() {
                removed += 1;
            }
        }
        Ok(removed)
    }

    /// Records that the owner showed the printed key opens the newest copy ([`check_key`]).
    pub fn note_cloud_key_checked(&mut self, owner: &User) -> StoreResult<()> {
        require_owner(owner)?;
        let day = fmt_date(today());
        self.tx(|tx| {
            tx.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", (KEY_CHECKED, &day))?;
            audit(tx, Some(owner.id), "backup.cloud_key_checked", "settings", None, "")
        })
    }
}
