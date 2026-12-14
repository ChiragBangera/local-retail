//! Users and access 4c (Users and Access PRD §15 Q3, Q7, Q8; built 2026-11-22): a second
//! owner with their own PIN and everything the owner has; each owner's recovery code, kept at
//! home, that lets them choose a new PIN from the sign-in screen when they forget theirs; and
//! the shop's hours, so a sign-in outside them is marked in the activity log (nobody is kept
//! out).

use rusqlite::{OptionalExtension, params};

use crate::clock::now_string;
use crate::posting::audit;
use crate::setup::{User, hash_pin, require_owner, verify_pin};
use crate::{Store, StoreError, StoreResult, invalid};

const SHOP_HOURS: &str = "shop.hours";

/// Letters and digits that cannot be mistaken for one another when read off paper (no 0/O,
/// 1/I).
const CODE_LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// The code as typed, whatever its spaces, dashes, or small letters.
fn code_key(code: &str) -> String {
    code.chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_uppercase()).collect()
}

/// The shop's opening hours, in minutes from midnight. A close before the open runs past
/// midnight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShopHours {
    pub open: u32,
    pub close: u32,
}

impl ShopHours {
    /// Half-hour times the owner chooses from, 5:00 am to 11:30 pm.
    pub fn choices() -> Vec<u32> {
        (10..48).map(|h| h * 30).collect()
    }

    pub fn contains(&self, minute: u32) -> bool {
        if self.open <= self.close { minute >= self.open && minute < self.close } else { minute >= self.open || minute < self.close }
    }

    /// `9:30 am to 9:00 pm`.
    pub fn words(&self) -> String {
        format!("{} to {}", time_words(self.open), time_words(self.close))
    }
}

/// `9:30 am`, `12:00 noon`, `9:00 pm`.
pub fn time_words(minute: u32) -> String {
    let (h, m) = (minute / 60 % 24, minute % 60);
    match h {
        12 if m == 0 => "12:00 noon".into(),
        0 => format!("12:{m:02} am"),
        1..=11 => format!("{h}:{m:02} am"),
        12 => format!("12:{m:02} pm"),
        _ => format!("{}:{m:02} pm", h - 12),
    }
}

impl Store {
    /// Adds a second owner (owner only): their own PIN, chosen at their first sign-in, and
    /// everything the owner has. The activity log shows which owner did what.
    pub fn add_second_owner(&mut self, owner: &User, name: &str, pin: &str) -> StoreResult<i64> {
        require_owner(owner)?;
        let owners: i64 = self.conn().query_row("SELECT COUNT(*) FROM users WHERE role = 'owner' AND active = 1", [], |r| r.get(0))?;
        if owners >= 2 {
            return invalid("The shop already has two owners");
        }
        let name = retail_domain::casing::proper(&crate::posting::required(name, "second owner's name")?);
        self.check_new_pin(pin)?;
        let hash = hash_pin(pin)?;
        self.tx(|tx| {
            tx.execute("INSERT INTO users(name, role, pin_hash, created_at, must_change_pin) VALUES (?1, 'owner', ?2, ?3, 1)", params![name, hash, now_string()])?;
            let id = tx.last_insert_rowid();
            audit(tx, Some(owner.id), "user.create", "user", Some(id), &format!("{name} (second owner)"))?;
            Ok(id)
        })
    }

    /// Makes a new recovery code for the signed-in owner, replacing any earlier one. The code
    /// is shown once and kept only as a hash.
    pub fn make_recovery_code(&mut self, owner: &User) -> StoreResult<String> {
        require_owner(owner)?;
        let mut bytes = [0u8; 12];
        getrandom::fill(&mut bytes).map_err(|e| StoreError::Invalid(format!("Could not make a recovery code: {e}")))?;
        let letters: String = bytes.iter().map(|b| CODE_LETTERS[(*b & 31) as usize] as char).collect();
        let code = format!("{}-{}-{}", &letters[0..4], &letters[4..8], &letters[8..12]);
        let hash = hash_pin(&code_key(&code))?;
        self.tx(|tx| {
            tx.execute("UPDATE users SET recovery_hash = ?1, recovery_at = ?2 WHERE id = ?3", params![hash, now_string(), owner.id])?;
            audit(tx, Some(owner.id), "user.recovery_code", "user", Some(owner.id), "a new recovery code was made")
        })?;
        Ok(code)
    }

    /// When the owner's recovery code was made (`YYYY-MM-DD HH:MM:SS`), or `None` without one.
    pub fn recovery_code_made(&self, user_id: i64) -> StoreResult<Option<String>> {
        Ok(self
            .conn()
            .query_row("SELECT recovery_at FROM users WHERE id = ?1 AND recovery_hash != ''", [user_id], |r| r.get::<_, Option<String>>(0))
            .optional()?
            .flatten())
    }

    /// An owner who forgot their PIN picks their name, then types their recovery code and a
    /// new PIN on the sign-in screen. Only that owner's own code works, once; the owner is
    /// signed in and must make a new one. A wrong code counts against that owner's name like a
    /// wrong PIN (Users and Access PRD §8a), so codes cannot be tried quickly one after another;
    /// a right code with a new PIN that is too easy is no wrong try.
    pub fn recover_owner_pin(&mut self, owner_id: i64, code: &str, new_pin: &str) -> StoreResult<User> {
        let key = code_key(code);
        if key.len() != 12 {
            return invalid("A recovery code has 12 letters and digits, like K7QM-4PXR-9TWD");
        }
        let owner: Option<(User, String)> = self
            .conn()
            .query_row("SELECT id, name, role, recovery_hash FROM users WHERE id = ?1 AND role = 'owner' AND active = 1 AND recovery_hash != ''", [owner_id], |r| {
                Ok((User { id: r.get(0)?, name: r.get(1)?, role: r.get(2)? }, r.get(3)?))
            })
            .optional()?;
        let Some((user, _)) = owner.filter(|(_, h)| verify_pin(&key, h)) else {
            self.note_wrong_pin(owner_id)?;
            return Err(StoreError::Invalid("That recovery code is not right, or it was used already".into()));
        };
        self.check_new_pin(new_pin)?;
        let hash = hash_pin(new_pin)?;
        self.tx(|tx| {
            tx.execute("UPDATE users SET pin_hash = ?1, must_change_pin = 0, recovery_hash = '', recovery_at = NULL WHERE id = ?2", params![hash, user.id])?;
            audit(tx, Some(user.id), "user.recovered_pin", "user", Some(user.id), &format!("{} chose a new PIN with their recovery code", user.name))
        })?;
        Ok(user)
    }

    /// The shop's hours, when the owner has set them.
    pub fn shop_hours(&self) -> StoreResult<Option<ShopHours>> {
        let v = self.setting(SHOP_HOURS)?;
        Ok(v.and_then(|v| {
            let (a, b) = v.split_once('-')?;
            Some(ShopHours { open: a.parse().ok()?, close: b.parse().ok()? })
        }))
    }

    /// Sets or clears the shop's hours (owner only), in the activity log.
    pub fn set_shop_hours(&mut self, owner: &User, hours: Option<ShopHours>) -> StoreResult<()> {
        require_owner(owner)?;
        if let Some(h) = hours
            && (h.open == h.close || h.open >= 24 * 60 || h.close >= 24 * 60)
        {
            return invalid("Choose a closing time different from the opening time");
        }
        self.tx(|tx| {
            match hours {
                Some(h) => {
                    tx.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![SHOP_HOURS, format!("{}-{}", h.open, h.close)])?;
                }
                None => {
                    tx.execute("DELETE FROM settings WHERE key = ?1", [SHOP_HOURS])?;
                }
            }
            audit(tx, Some(owner.id), "settings.shop_hours", "settings", None, &hours.map(|h| h.words()).unwrap_or_else(|| "not set".into()))
        })
    }
}
