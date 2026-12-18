//! Create My Company (PRD §5), users and PINs, settings, and tax rules.

use argon2::Argon2;
use retail_domain::Paise;
use retail_domain::accounting::preset_accounts;
use retail_domain::gst::{RateSlab, TaxRule, default_rules, validate_gstin};
use retail_domain::tags::TagLayout;
use rusqlite::{Connection, OptionalExtension, params};

use crate::clock::{fmt_date, now_string, parse_date};
use crate::posting::{audit, required};
use crate::{Store, StoreError, StoreResult, invalid};

const TAG_LAYOUT: &str = "tag.layout";

#[derive(Debug, Clone, Default)]
pub struct CompanySetup {
    pub name: String,
    pub legal_name: String,
    pub gst_registered: bool,
    /// With a GSTIN: the Composition Scheme (no GST on bills) instead of Regular.
    pub composition: bool,
    pub gstin: String,
    /// Two-digit GST state code, e.g. `29` for Karnataka.
    pub state_code: String,
    pub address: String,
    pub phone: String,
    pub email: String,
    pub owner_name: String,
    pub owner_pin: String,
    pub invoice_prefix: String,
    pub backup_dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Company {
    pub name: String,
    pub legal_name: String,
    /// The shop has a GSTIN (Regular or Composition).
    pub gst_registered: bool,
    pub scheme: retail_domain::gst::GstScheme,
    pub gstin: String,
    pub state_code: String,
    pub address: String,
    pub phone: String,
    pub email: String,
    pub fy_start_month: u8,
    pub invoice_prefix: String,
    pub invoice_footer: String,
    pub backup_dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    pub id: i64,
    pub name: String,
    pub role: String,
}

impl User {
    pub fn is_owner(&self) -> bool {
        self.role == "owner"
    }

    /// Reads the books, reports, and exports; changes nothing (PRD §3.3).
    pub fn is_accountant(&self) -> bool {
        self.role == "accountant"
    }
}

/// Indian states and union territories with their GST state codes, in name order: every state
/// menu lists them so, to be found by name (the user, 2026-11-30: they were in code order).
pub const STATES: &[(&str, &str)] = &[
    ("35", "Andaman and Nicobar Islands"), ("37", "Andhra Pradesh"), ("12", "Arunachal Pradesh"),
    ("18", "Assam"), ("10", "Bihar"), ("04", "Chandigarh"), ("22", "Chhattisgarh"),
    ("26", "Dadra and Nagar Haveli and Daman and Diu"), ("07", "Delhi"), ("30", "Goa"),
    ("24", "Gujarat"), ("06", "Haryana"), ("02", "Himachal Pradesh"), ("01", "Jammu and Kashmir"),
    ("20", "Jharkhand"), ("29", "Karnataka"), ("32", "Kerala"), ("38", "Ladakh"),
    ("31", "Lakshadweep"), ("23", "Madhya Pradesh"), ("27", "Maharashtra"), ("14", "Manipur"),
    ("17", "Meghalaya"), ("15", "Mizoram"), ("13", "Nagaland"), ("21", "Odisha"),
    ("34", "Puducherry"), ("03", "Punjab"), ("08", "Rajasthan"), ("11", "Sikkim"),
    ("33", "Tamil Nadu"), ("36", "Telangana"), ("16", "Tripura"), ("09", "Uttar Pradesh"),
    ("05", "Uttarakhand"), ("19", "West Bengal"),
];

pub fn state_name(code: &str) -> &'static str {
    STATES.iter().find(|(c, _)| *c == code).map(|(_, n)| *n).unwrap_or("")
}

/// Starter tailoring job types with measurement fields (owner-editable).
const JOB_TYPES: &[(&str, i64, &str)] = &[
    ("Blouse", 600, "Bust,Waist,Shoulder,Sleeve length,Sleeve round,Armhole,Front neck,Back neck,Blouse length"),
    ("Salwar / churidar", 700, "Length,Waist,Hip,Thigh,Knee,Bottom"),
    ("Kurti / top", 650, "Length,Bust,Waist,Hip,Shoulder,Sleeve length,Front neck,Back neck"),
    ("Lehenga / skirt", 1200, "Length,Waist,Hip"),
    ("Saree fall and pico", 150, ""),
    ("Alteration", 100, ""),
    ("Shirt", 500, "Length,Chest,Waist,Shoulder,Sleeve length,Collar"),
    ("Pant / trouser", 500, "Length,Waist,Hip,Thigh,Knee,Bottom"),
    ("Other", 0, ""),
];

impl Store {
    pub fn is_setup(&self) -> StoreResult<bool> {
        Ok(self.conn().query_row("SELECT EXISTS(SELECT 1 FROM company)", [], |r| r.get(0))?)
    }

    pub fn create_company(&mut self, s: &CompanySetup) -> StoreResult<User> {
        if self.is_setup()? {
            return invalid("A company is already set up in this file");
        }
        let name = required(&s.name, "shop name")?;
        let owner = retail_domain::casing::proper(&required(&s.owner_name, "owner's name")?);
        check_pin(&s.owner_pin)?;
        let mut state = s.state_code.trim().to_string();
        let mut gstin = s.gstin.trim().to_ascii_uppercase();
        if s.gst_registered {
            let from_gstin = validate_gstin(&gstin).map_err(|e| StoreError::Invalid(e.to_string()))?;
            if !state.is_empty() && state != from_gstin {
                return invalid(format!(
                    "The GSTIN starts with {from_gstin} ({}), but the state chosen is {} ({}). They must match",
                    state_name(&from_gstin),
                    state,
                    state_name(&state)
                ));
            }
            state = from_gstin;
        } else {
            gstin.clear();
        }
        if state_name(&state).is_empty() {
            return invalid("Choose the shop's state");
        }
        let prefix = if s.invoice_prefix.trim().is_empty() { "INV".to_string() } else { s.invoice_prefix.trim().to_ascii_uppercase() };
        let hash = hash_pin(&s.owner_pin)?;
        self.tx(|tx| {
            tx.execute(
                "INSERT INTO company(id, name, legal_name, gst_registered, gstin, state_code, address, phone, email, invoice_prefix, backup_dir, created_at, gst_scheme)
                 VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![name, s.legal_name.trim(), s.gst_registered, gstin, state, s.address.trim(), s.phone.trim(), s.email.trim(), prefix, s.backup_dir.trim(), now_string(),
                        if !s.gst_registered { "none" } else if s.composition { "composition" } else { "regular" }],
            )?;
            tx.execute(
                "INSERT INTO users(name, role, pin_hash, created_at) VALUES (?1, 'owner', ?2, ?3)",
                (&owner, &hash, now_string()),
            )?;
            let uid = tx.last_insert_rowid();
            for a in preset_accounts() {
                tx.execute(
                    "INSERT INTO accounts(code, name, kind, is_system) VALUES (?1, ?2, ?3, 1)",
                    (a.code, a.name, a.kind.as_str()),
                )?;
            }
            crate::bank::seed_first_account(tx)?;
            for r in default_rules() {
                save_rule(tx, &r)?;
            }
            for (i, (n, charge, fields)) in JOB_TYPES.iter().enumerate() {
                tx.execute(
                    "INSERT INTO job_types(name, default_charge, measurement_fields, sort) VALUES (?1, ?2, ?3, ?4)",
                    params![n, Paise::from_rupees(*charge).0, fields, i as i64],
                )?;
            }
            audit(tx, Some(uid), "company.create", "company", Some(1), &name)?;
            Ok(User { id: uid, name: owner.clone(), role: "owner".into() })
        })
    }

    pub fn company(&self) -> StoreResult<Company> {
        load_company(self.conn())
    }

    pub fn update_company_details(&mut self, user: &User, address: &str, phone: &str, email: &str, footer: &str, backup_dir: &str) -> StoreResult<()> {
        require_owner(user)?;
        self.tx(|tx| {
            tx.execute(
                "UPDATE company SET address = ?1, phone = ?2, email = ?3, invoice_footer = ?4, backup_dir = ?5 WHERE id = 1",
                params![address.trim(), phone.trim(), email.trim(), footer.trim(), backup_dir.trim()],
            )?;
            audit(tx, Some(user.id), "company.update", "company", Some(1), "")
        })
    }

    pub fn users(&self) -> StoreResult<Vec<User>> {
        let mut st = self.conn().prepare("SELECT id, name, role FROM users WHERE active = 1 ORDER BY role DESC, name")?;
        let rows = st.query_map([], |r| Ok(User { id: r.get(0)?, name: r.get(1)?, role: r.get(2)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn owner(&self) -> StoreResult<User> {
        self.conn()
            .query_row("SELECT id, name, role FROM users WHERE role = 'owner' AND active = 1 ORDER BY id LIMIT 1", [], |r| {
                Ok(User { id: r.get(0)?, name: r.get(1)?, role: r.get(2)? })
            })
            .optional()?
            .ok_or_else(|| StoreError::NotFound("Owner account".into()))
    }

    /// Checks the PIN of the person picked at the sign-in screen. A PIN opens only its own
    /// person (Users and Access PRD §8a): people pick their name first, so PINs need not
    /// differ between people, and nobody learns another person's PIN by choosing their own.
    pub fn sign_in(&self, user_id: i64, pin: &str) -> StoreResult<User> {
        let row: Option<(User, String)> = self
            .conn()
            .query_row("SELECT id, name, role, pin_hash FROM users WHERE id = ?1 AND active = 1", [user_id], |r| {
                Ok((User { id: r.get(0)?, name: r.get(1)?, role: r.get(2)? }, r.get(3)?))
            })
            .optional()?;
        match row {
            Some((u, h)) if verify_pin(pin, &h) => Ok(u),
            _ => Err(StoreError::WrongPin),
        }
    }

    /// Owner approval at the counter: the PIN must be an owner's. The signed-in person's own
    /// PIN never approves for them, even when an owner happens to have the same one, so
    /// choosing a PIN and trying it here cannot find out an owner's. A right one after wrong
    /// ones starts the counter's wrong-PIN count again (Users and Access PRD §8a).
    pub fn verify_owner_pin(&self, pin: &str, asking: Option<&User>) -> StoreResult<User> {
        if let Some(a) = asking.filter(|a| !a.is_owner())
            && self.sign_in(a.id, pin).is_ok()
        {
            return Err(StoreError::WrongPin);
        }
        let owners: Vec<i64> = {
            let mut st = self.conn().prepare("SELECT id FROM users WHERE role = 'owner' AND active = 1 ORDER BY id")?;
            st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?
        };
        let owner = owners.into_iter().find_map(|id| self.sign_in(id, pin).ok()).ok_or(StoreError::WrongPin)?;
        self.note_owner_pin_right(&owner)?;
        Ok(owner)
    }

    pub fn add_cashier(&mut self, owner: &User, name: &str, pin: &str) -> StoreResult<i64> {
        self.add_user(owner, name, pin, "cashier")
    }

    /// Adds the shop's accountant or CA, who signs in with their own PIN to read the books,
    /// reports, and exports, and can change nothing (PRD §3.3).
    pub fn add_accountant(&mut self, owner: &User, name: &str, pin: &str) -> StoreResult<i64> {
        self.add_user(owner, name, pin, "accountant")
    }

    fn add_user(&mut self, owner: &User, name: &str, pin: &str, role: &str) -> StoreResult<i64> {
        require_owner(owner)?;
        let name = retail_domain::casing::proper(&required(name, match role { "accountant" => "accountant's name", "owner" => "second owner's name", _ => "cashier's name" })?);
        // The owner gives a temporary PIN; the person chooses their own at the next sign-in
        // (Users and Access PRD §8).
        self.check_new_pin(pin)?;
        let hash = hash_pin(pin)?;
        self.tx(|tx| {
            tx.execute("INSERT INTO users(name, role, pin_hash, created_at, must_change_pin) VALUES (?1, ?2, ?3, ?4, 1)", (&name, role, &hash, now_string()))?;
            let id = tx.last_insert_rowid();
            audit(tx, Some(owner.id), "user.create", "user", Some(id), &format!("{name} ({role})"))?;
            Ok(id)
        })
    }

    pub fn setting(&self, key: &str) -> StoreResult<Option<String>> {
        Ok(self.conn().query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn set_setting(&mut self, key: &str, value: &str) -> StoreResult<()> {
        if matches!(key, "phones.remote" | "phones.relay") || key.starts_with("phones.alerts.") {
            return crate::invalid("Use the owner phone settings");
        }
        if self.is_read_only() {
            return Err(StoreError::NeedsApproval(crate::READ_ONLY.into()));
        }
        self.conn().execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            (key, value),
        )?;
        Ok(())
    }

    /// The price tag design (PRD §7.3). Before one is saved, a size picked in the old
    /// Tag size choice is kept, with a QR code.
    pub fn tag_layout(&self) -> StoreResult<TagLayout> {
        if let Some(saved) = self.setting(TAG_LAYOUT)? {
            return Ok(TagLayout::from_setting(&saved));
        }
        Ok(match self.setting("printer.tag_size")? {
            Some(old) => TagLayout::from_old_size(&old),
            None => TagLayout::default(),
        })
    }

    /// Saves the price tag design for every tag printed from now on. Owner only.
    pub fn save_tag_layout(&mut self, owner: &User, layout: &TagLayout) -> StoreResult<()> {
        require_owner(owner)?;
        if let Err(msg) = layout.validate() {
            return invalid(msg);
        }
        let value = layout.to_setting();
        self.tx(|tx| {
            tx.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", (TAG_LAYOUT, &value))?;
            audit(tx, Some(owner.id), "tag_layout.save", "settings", None, &layout.summary())
        })
    }

    pub fn tax_rules(&self) -> StoreResult<Vec<TaxRule>> {
        load_rules(self.conn())
    }

}

pub fn require_owner(user: &User) -> StoreResult<()> {
    if !user.is_owner() {
        return Err(StoreError::NeedsApproval("only the owner can do this".into()));
    }
    Ok(())
}

pub fn load_company(conn: &Connection) -> StoreResult<Company> {
    conn.query_row(
        "SELECT name, legal_name, gst_registered, gstin, state_code, address, phone, email, fy_start_month, invoice_prefix, invoice_footer, backup_dir, gst_scheme FROM company WHERE id = 1",
        [],
        |r| {
            Ok(Company {
                name: r.get(0)?,
                legal_name: r.get(1)?,
                gst_registered: r.get(2)?,
                gstin: r.get(3)?,
                state_code: r.get(4)?,
                address: r.get(5)?,
                phone: r.get(6)?,
                email: r.get(7)?,
                fy_start_month: r.get(8)?,
                invoice_prefix: r.get(9)?,
                invoice_footer: r.get(10)?,
                backup_dir: r.get(11)?,
                scheme: retail_domain::gst::GstScheme::parse(&r.get::<_, String>(12)?),
            })
        },
    )
    .optional()?
    .ok_or_else(|| StoreError::NotFound("Company".into()))
}

fn save_rule(conn: &Connection, r: &TaxRule) -> StoreResult<()> {
    let (slab, rate, threshold, above) = match r.slab {
        RateSlab::Flat { rate_bps } => ("flat", rate_bps, 0, 0),
        RateSlab::PerPieceThreshold { threshold, rate_at_or_below_bps, rate_above_bps } => ("threshold", rate_at_or_below_bps, threshold.0, rate_above_bps),
    };
    conn.execute(
        "INSERT INTO tax_rules(code, name, hsn_prefixes, effective_from, effective_to, slab, rate_bps, threshold, rate_above_bps, note)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(code) DO UPDATE SET name = excluded.name, hsn_prefixes = excluded.hsn_prefixes,
           effective_from = excluded.effective_from, effective_to = excluded.effective_to, slab = excluded.slab,
           rate_bps = excluded.rate_bps, threshold = excluded.threshold, rate_above_bps = excluded.rate_above_bps, note = excluded.note",
        params![r.code, r.name, r.hsn_prefixes.join(","), fmt_date(r.effective_from), r.effective_to.map(fmt_date), slab, rate, threshold, above, r.note],
    )?;
    Ok(())
}

pub fn load_rules(conn: &Connection) -> StoreResult<Vec<TaxRule>> {
    let mut st = conn.prepare(
        "SELECT code, name, hsn_prefixes, effective_from, effective_to, slab, rate_bps, threshold, rate_above_bps, note FROM tax_rules ORDER BY code",
    )?;
    let raw: Vec<(String, String, String, String, Option<String>, String, i64, i64, i64, String)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?)))?
        .collect::<Result<_, _>>()?;
    let mut out = Vec::with_capacity(raw.len());
    for (code, name, prefixes, from, to, slab, rate, threshold, above, note) in raw {
        out.push(TaxRule {
            code,
            name,
            hsn_prefixes: prefixes.split(',').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect(),
            effective_from: parse_date(&from)?,
            effective_to: to.as_deref().map(parse_date).transpose()?,
            slab: if slab == "flat" {
                RateSlab::Flat { rate_bps: rate }
            } else {
                RateSlab::PerPieceThreshold { threshold: Paise(threshold), rate_at_or_below_bps: rate, rate_above_bps: above }
            },
            note,
        });
    }
    Ok(out)
}

fn check_pin(pin: &str) -> StoreResult<()> {
    if pin.len() < 4 || pin.len() > 8 || !pin.chars().all(|c| c.is_ascii_digit()) {
        return invalid("The PIN must be 4 to 8 digits");
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// `argon2id$<salt hex>$<hash hex>`. Plain PINs are never stored or logged.
pub fn hash_pin(pin: &str) -> StoreResult<String> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|e| StoreError::Invalid(format!("Could not create a secure PIN: {e}")))?;
    let mut out = [0u8; 32];
    Argon2::default()
        .hash_password_into(pin.as_bytes(), &salt, &mut out)
        .map_err(|e| StoreError::Invalid(format!("Could not secure the PIN: {e}")))?;
    Ok(format!("argon2id${}${}", hex(&salt), hex(&out)))
}

pub fn verify_pin(pin: &str, stored: &str) -> bool {
    let mut parts = stored.split('$');
    let (Some("argon2id"), Some(salt), Some(hash)) = (parts.next(), parts.next(), parts.next()) else { return false };
    let (Some(salt), Some(expected)) = (unhex(salt), unhex(hash)) else { return false };
    let mut out = vec![0u8; expected.len()];
    if Argon2::default().hash_password_into(pin.as_bytes(), &salt, &mut out).is_err() {
        return false;
    }
    // Constant-time comparison.
    out.iter().zip(expected.iter()).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0 && out.len() == expected.len()
}

#[cfg(test)]
mod tests {
    use super::STATES;

    #[test]
    fn states_in_name_order_with_one_code_each() {
        assert_eq!(STATES.len(), 36);
        assert!(STATES.windows(2).all(|w| w[0].1 < w[1].1), "STATES must stay in name order");
        let mut codes: Vec<&str> = STATES.iter().map(|(c, _)| *c).collect();
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), STATES.len());
    }
}
