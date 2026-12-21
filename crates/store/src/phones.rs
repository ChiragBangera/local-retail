//! Phone grants belong to an active owner. The local key material is deliberately
//! outside the shop database and its backups so restoring an old backup cannot
//! restore a revoked phone. A missing or mismatched file requires a new pairing.
use std::io::Write;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, Transaction, params};

use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

#[derive(Clone)]
pub struct PairedPhone {
    pub owner_id: i64,
    pub owner: String,
    pub device: String,
    pub port: u16,
    key_id: String,
}

impl PairedPhone {
    pub(crate) fn active_owner(&self, conn: &rusqlite::Connection) -> StoreResult<User> {
        conn.query_row(
            "SELECT u.id,u.name,u.role FROM paired_phones p JOIN users u ON u.id=p.owner_id
             WHERE p.owner_id=?1 AND p.key_id=?2 AND u.active AND NOT u.removed AND u.role='owner' AND NOT u.must_change_pin",
            params![self.owner_id, self.key_id],
            |r| Ok(User { id: r.get(0)?, name: r.get(1)?, role: r.get(2)? }),
        ).optional()?.ok_or_else(|| crate::StoreError::NotFound("Paired owner".into()))
    }

    /// One read transaction on a separate connection. Recheck the exact grant in the
    /// same snapshot as the receipts, even if this owner has since paired another phone.
    pub fn read_snapshot<T>(&self, path: &Path, read: impl FnOnce(&Store) -> StoreResult<T>) -> StoreResult<T> {
        let conn = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        let store = Store { conn, path: None, read_only: true, counter_only: true };
        let _snapshot = store.conn().unchecked_transaction()?;
        self.active_owner(store.conn())?;
        // The shop's own words for Brand and Item are kept for each thread.
        crate::names::load(store.conn())?;
        read(&store)
    }
}

fn key_path(db: &Path, id: &str) -> StoreResult<PathBuf> {
    if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return invalid("Invalid pairing");
    }
    Ok(db.with_extension(format!("phone-{id}.key")))
}

fn active(tx: &Transaction, owner: &User) -> StoreResult<()> {
    require_owner(owner)?;
    if !tx.query_row("SELECT EXISTS(SELECT 1 FROM users WHERE id=?1 AND active AND NOT removed AND role='owner' AND NOT must_change_pin)", [owner.id], |r| r.get::<_, bool>(0))? {
        return invalid("Sign in as the owner first");
    }
    Ok(())
}

/// A relay is an HTTPS origin, never a URL containing credentials, paths
/// or query parameters. Keep the entire address within the QR length byte.
pub fn relay_address(input: &str) -> StoreResult<String> {
    let address = input.trim().to_ascii_lowercase();
    let authority = address.strip_prefix("https://").unwrap_or(&address);
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    let (host, port) = match authority.split_once(':') {
        None => (authority, 443),
        Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => {
            (host, port.parse::<u16>().unwrap_or(0))
        }
        _ => ("", 0),
    };
    let host = host.strip_suffix('.').unwrap_or(host);
    let label_ok = |s: &str| {
        (1..=63).contains(&s.len()) && !s.starts_with('-') && !s.ends_with('-')
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    if port == 0 || host.len() > 240 || !host.split('.').all(label_ok)
        || !host.rsplit_once('.').is_some_and(|(_, tld)| tld.len() >= 2
            && tld.bytes().all(|b| b.is_ascii_alphabetic())
            && !matches!(tld, "localhost" | "local" | "internal"))
    {
        return invalid("Enter an HTTPS relay host, like relay.example.org");
    }
    Ok(if port == 443 { format!("https://{host}") } else { format!("https://{host}:{port}") })
}

impl Store {
    pub fn phone_relay(&self) -> StoreResult<Option<String>> {
        self.setting("phones.relay")?.as_deref().map(relay_address).transpose()
    }

    pub fn set_phone_relay(&mut self, owner: &User, relay: Option<&str>) -> StoreResult<()> {
        self.tx(|tx| {
            active(tx, owner)?;
            if !tx.query_row("SELECT EXISTS(SELECT 1 FROM settings WHERE key='phones.remote' AND value='1')", [], |r| r.get::<_, bool>(0))? {
                return invalid("Enable remote connection first");
            }
            if let Some(address) = relay {
                tx.execute(
                    "INSERT INTO settings(key,value) VALUES ('phones.relay',?1)
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                    [relay_address(address)?],
                )?;
            } else {
                tx.execute("DELETE FROM settings WHERE key='phones.relay'", [])?;
            }
            audit(tx, Some(owner.id), "settings.phone_relay", "settings", None,
                if relay.is_some() { "Custom" } else { "Automatic" })
        })
    }

    /// Internet routing is an explicit shop-wide choice. Older databases
    /// and unrecognised values start with local phone access only.
    pub fn remote_connection(&self) -> StoreResult<bool> {
        Ok(self.setting("phones.remote")?.as_deref() == Some("1"))
    }

    pub fn set_remote_connection(&mut self, owner: &User, enabled: bool) -> StoreResult<()> {
        self.tx(|tx| {
            active(tx, owner)?;
            tx.execute(
                "INSERT INTO settings(key,value) VALUES ('phones.remote',?1)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [if enabled { "1" } else { "0" }],
            )?;
            audit(tx, Some(owner.id), "settings.phone_remote", "settings", None,
                if enabled { "Enabled" } else { "Disabled" })
        })
    }

    /// The opaque subscription is encrypted with a key derived from the
    /// pairing's local key file, which is excluded from backups.
    pub fn phone_alerts(&self, phone: &PairedPhone) -> StoreResult<Option<String>> {
        phone.active_owner(self.conn())?;
        self.setting(&format!("phones.alerts.{}", phone.key_id))
    }

    pub fn set_phone_alerts(&mut self, phone: &PairedPhone, sealed: Option<&str>) -> StoreResult<()> {
        self.tx(|tx| {
            let owner = phone.active_owner(tx)?;
            let key = format!("phones.alerts.{}", phone.key_id);
            if let Some(value) = sealed {
                if value.is_empty() || value.len() > 1024 ||
                    !tx.query_row("SELECT EXISTS(SELECT 1 FROM settings WHERE key='phones.remote' AND value='1')", [], |r| r.get::<_, bool>(0))? {
                    return invalid("Enable remote connection first");
                }
                tx.execute("INSERT INTO settings(key,value) VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value", params![key,value])?;
            } else {
                tx.execute("DELETE FROM settings WHERE key=?1", [key])?;
            }
            audit(tx, Some(owner.id), "user.phone_alerts", "user", Some(owner.id),
                if sealed.is_some() { "Enabled" } else { "Disabled" })
        })
    }

    pub fn paired_phones(&self) -> StoreResult<Vec<PairedPhone>> {
        let mut q = self.conn().prepare(
            "SELECT p.owner_id,u.name,p.device,p.port,p.key_id FROM paired_phones p JOIN users u ON u.id=p.owner_id
             WHERE u.active AND NOT u.removed AND u.role='owner' AND NOT u.must_change_pin ORDER BY u.id",
        )?;
        let rows = q.query_map([], |r| {
            Ok(PairedPhone {
                owner_id: r.get(0)?,
                owner: r.get(1)?,
                device: r.get(2)?,
                port: r.get(3)?,
                key_id: r.get(4)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn phone_keys(&self, phone: &PairedPhone) -> Option<[u8; 64]> {
        let path = key_path(self.path()?, &phone.key_id).ok()?;
        let keys: [u8; 64] = std::fs::read(path).ok()?.try_into().ok()?;
        (blake3::hash(&keys).to_hex().as_str() == phone.key_id).then_some(keys)
    }

    /// Session-only demos use the same owner checks and never create a key file.
    pub fn pair_phone(
        &mut self,
        owner: &User,
        device: &str,
        port: u16,
        keys: &[u8; 64],
        persistent: bool,
    ) -> StoreResult<()> {
        let key_id = blake3::hash(keys).to_hex().to_string();
        let path = if persistent {
            let Some(db) = self.path() else {
                return invalid("No local shop folder");
            };
            Some(key_path(db, &key_id)?)
        } else {
            None
        };
        if device.trim().is_empty()
            || device.chars().count() > 48
            || device.chars().any(char::is_control)
            || port == 0
        {
            return invalid("Invalid phone details");
        }
        let mut created = false;
        let result = self.tx(|tx| {
            active(tx, owner)?;
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM paired_phones WHERE owner_id=?1)",
                [owner.id],
                |r| r.get::<_, bool>(0),
            )? {
                return invalid("Remove the old phone first");
            }
            tx.execute(
                "INSERT INTO paired_phones(owner_id,device,key_id,port) VALUES (?1,?2,?3,?4)",
                params![owner.id, device, key_id, port],
            )?;
            audit(
                tx,
                Some(owner.id),
                "user.phone_paired",
                "user",
                Some(owner.id),
                device,
            )?;
            if let Some(path) = &path {
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
                let mut file = options.open(path)?;
                created = true;
                file.write_all(keys)?;
                file.sync_all()?;
            }
            Ok(())
        });
        if result.is_err()
            && created
            && let Some(path) = path
        {
            let _ = std::fs::remove_file(path);
        }
        result
    }

    pub fn remove_phone(&mut self, owner: &User, owner_id: i64) -> StoreResult<()> {
        let db = self.path().map(Path::to_owned);
        self.tx(|tx| {
            active(tx, owner)?;
            revoke(tx, db.as_deref(), owner, owner_id)
        })
    }
}

pub(crate) fn revoke(
    tx: &Transaction,
    db: Option<&Path>,
    owner: &User,
    id: i64,
) -> StoreResult<()> {
    let row = tx
        .query_row(
            "SELECT device,key_id FROM paired_phones WHERE owner_id=?1",
            [id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?;
    let Some((device, key_id)) = row else {
        return Ok(());
    };
    tx.execute("DELETE FROM settings WHERE key=?1", [format!("phones.alerts.{key_id}")])?;
    tx.execute("DELETE FROM paired_phones WHERE owner_id=?1", [id])?;
    audit(
        tx,
        Some(owner.id),
        "user.phone_removed",
        "user",
        Some(id),
        &device,
    )?;
    if let Some(db) = db {
        match std::fs::remove_file(key_path(db, &key_id)?) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}
