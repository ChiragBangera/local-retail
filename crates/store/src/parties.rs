//! Customers, vendors, and outside workers (cutters and stitching tailors).

use retail_domain::Paise;
use retail_domain::gst::validate_gstin;
use rusqlite::{Connection, OptionalExtension, params};

use crate::clock::now_string;
use crate::posting::{audit, required};
use crate::setup::{User, state_name};
use crate::{Store, StoreError, StoreResult, invalid};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Customer {
    pub id: i64,
    pub name: String,
    pub phone: String,
    pub state_code: String,
    pub gstin: String,
    pub address: String,
    pub notes: String,
    /// Money the customer still owes on bills.
    pub dues: Paise,
    /// Advance paid on stitching orders not yet handed over.
    pub advance: Paise,
}

#[derive(Debug, Clone, Default)]
pub struct CustomerInput {
    pub name: String,
    pub phone: String,
    pub state_code: String,
    pub gstin: String,
    pub address: String,
    pub notes: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Vendor {
    pub id: i64,
    pub name: String,
    pub phone: String,
    pub state_code: String,
    pub gstin: String,
    pub payment_terms_days: i64,
    pub notes: String,
    /// Money the shop owes this vendor.
    pub payable: Paise,
}

#[derive(Debug, Clone, Default)]
pub struct VendorInput {
    pub name: String,
    pub phone: String,
    pub state_code: String,
    pub gstin: String,
    pub payment_terms_days: i64,
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worker {
    pub id: i64,
    pub name: String,
    pub phone: String,
    pub role: String,
    /// Money the shop owes this worker for finished pieces.
    pub payable: Paise,
}

/// Keeps digits only and drops a leading +91 / 0, so the same phone always matches.
pub fn normalize_phone(phone: &str) -> String {
    let digits: String = phone.chars().filter(|c| c.is_ascii_digit()).collect();
    let d = digits.strip_prefix("91").filter(|r| r.len() == 10).unwrap_or(&digits);
    let d = d.strip_prefix('0').filter(|r| r.len() == 10).unwrap_or(d);
    d.to_string()
}

pub(crate) fn check_party_gst(gstin: &str, state: &str) -> StoreResult<(String, String)> {
    let gstin = gstin.trim().to_ascii_uppercase();
    let mut state = state.trim().to_string();
    if !gstin.is_empty() {
        let st = validate_gstin(&gstin).map_err(|e| StoreError::Invalid(e.to_string()))?;
        if !state.is_empty() && st != state {
            return invalid(format!("The GSTIN is for {} but the state chosen is {}", state_name(&st), state_name(&state)));
        }
        state = st;
    }
    if !state.is_empty() && state_name(&state).is_empty() {
        return invalid("Choose a valid state");
    }
    Ok((gstin, state))
}

/// Writes the names already saved the one way (run once by the upgrade): vendors in capitals;
/// customers, tailors, the people who sign in, stitching jobs and open stitching orders in
/// proper case. Bills already made keep the names they were printed with.
pub(crate) fn tidy_names(conn: &Connection) -> StoreResult<()> {
    use retail_domain::casing::{capitals, proper};
    let fix = |table: &str, how: fn(&str) -> String, skip: &[&str]| -> StoreResult<()> {
        let rows: Vec<(i64, String)> = {
            let mut st = conn.prepare(&format!("SELECT id, name FROM {table}"))?;
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
        };
        for (id, name) in rows {
            let spelled = how(&name);
            if spelled != name && !skip.contains(&name.as_str()) && !spelled.is_empty() {
                conn.execute(&format!("UPDATE {table} SET name = ?1 WHERE id = ?2"), params![spelled, id])?;
            }
        }
        Ok(())
    };
    fix("vendors", capitals, &[])?;
    fix("customers", proper, &["Customer removed", "Walk-in customer"])?;
    fix("workers", proper, &[])?;
    fix("users", proper, &[])?;
    fix("job_types", proper, &[])?;
    let open: Vec<(i64, String)> = {
        let mut st = conn.prepare("SELECT id, customer_name FROM tailoring_orders WHERE status NOT IN ('delivered', 'cancelled')")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    for (id, name) in open {
        let spelled = proper(&name);
        if spelled != name {
            conn.execute("UPDATE tailoring_orders SET customer_name = ?1 WHERE id = ?2", params![spelled, id])?;
        }
    }
    let tn: Option<String> = conn.query_row("SELECT value FROM settings WHERE key = 'tailoring.name'", [], |r| r.get(0)).optional()?;
    if let Some(n) = tn.filter(|n| proper(n) != *n) {
        conn.execute("UPDATE settings SET value = ?1 WHERE key = 'tailoring.name'", [proper(&n)])?;
    }
    Ok(())
}

/// Writes a customer's name and mobile, and puts them on their open stitching orders too, so
/// a slip and a message use what is right now. Finished bills keep what they were printed with.
pub(crate) fn rename_customer(tx: &Connection, id: i64, name: &str, phone: &str) -> StoreResult<()> {
    tx.execute("UPDATE customers SET name = ?1, phone = ?2 WHERE id = ?3", params![name, (!phone.is_empty()).then_some(phone), id])?;
    name_open_orders(tx, id)
}

/// A customer's open stitching orders carry their name and mobile as saved now.
pub(crate) fn name_open_orders(tx: &Connection, id: i64) -> StoreResult<()> {
    tx.execute(
        "UPDATE tailoring_orders SET customer_name = c.name, customer_phone = COALESCE(c.phone, '') FROM customers c
         WHERE c.id = ?1 AND customer_id = c.id AND status NOT IN ('delivered', 'cancelled')",
        [id],
    )?;
    Ok(())
}

pub(crate) const CUSTOMER_DUES: &str = "(COALESCE((SELECT SUM(due) FROM sales_invoices i WHERE i.customer_id = c.id AND i.status = 'final' AND i.tailoring_book = 0), 0)
  + COALESCE((SELECT SUM(amount) FROM opening_balances o WHERE o.party_type = 'customer' AND o.party_id = c.id), 0)
  - COALESCE((SELECT SUM(amount) FROM payments p WHERE p.party_type = 'customer' AND p.party_id = c.id AND p.doc_type = 'due_receipt'), 0))";
const CUSTOMER_ADVANCE: &str = "COALESCE((SELECT SUM(advance) FROM tailoring_orders t WHERE t.customer_id = c.id AND t.invoice_id IS NULL AND t.status != 'cancelled'), 0)";
const CUSTOMER_BALANCE: &str = "(COALESCE((SELECT SUM(due) FROM sales_invoices i WHERE i.customer_id = c.id AND i.status = 'final' AND i.tailoring_book = 0), 0)
  + COALESCE((SELECT SUM(amount) FROM opening_balances o WHERE o.party_type = 'customer' AND o.party_id = c.id), 0)
  - COALESCE((SELECT SUM(amount) FROM payments p WHERE p.party_type = 'customer' AND p.party_id = c.id AND p.doc_type = 'due_receipt'), 0)),
    COALESCE((SELECT SUM(advance) FROM tailoring_orders t WHERE t.customer_id = c.id AND t.invoice_id IS NULL AND t.status != 'cancelled'), 0)";

/// What a customer owes now: bills' dues and old dues, less dues paid.
pub(crate) fn customer_dues(conn: &rusqlite::Connection, id: i64) -> StoreResult<Paise> {
    Ok(Paise(conn.query_row(&format!("SELECT {CUSTOMER_BALANCE} FROM customers c WHERE c.id = ?1"), [id], |r| r.get(0))?))
}

/// Old dues from before the app (a customer's or a vendor's), dated today, against the
/// Opening balance account. Used by the party's page and by the spreadsheet import.
pub(crate) fn post_old_dues(tx: &rusqlite::Connection, owner_id: i64, party: &str, party_id: i64, amount: Paise, note: &str) -> StoreResult<()> {
    let day = crate::clock::today();
    tx.execute(
        "INSERT INTO opening_balances(party_type, party_id, amount, date, note, created_at, created_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![party, party_id, amount.0, crate::clock::fmt_date(day), note.trim(), now_string(), owner_id],
    )?;
    let id = tx.last_insert_rowid();
    let mut j = retail_domain::accounting::Journal::new();
    let memo = "Old dues from before the app";
    if party == "customer" {
        j.debit(retail_domain::accounting::acct::RECEIVABLES, amount, memo).credit(retail_domain::accounting::acct::OPENING_BALANCE, amount, memo);
    } else {
        j.debit(retail_domain::accounting::acct::OPENING_BALANCE, amount, memo).credit(retail_domain::accounting::acct::PAYABLES, amount, memo);
    }
    crate::posting::post_journal(tx, day, "opening_balance", id, memo, Some(owner_id), &j)?;
    audit(tx, Some(owner_id), "opening_balance.add", party, Some(party_id), &amount.to_plain())
}

impl Store {
    pub fn save_customer(&mut self, user: &User, id: Option<i64>, c: &CustomerInput) -> StoreResult<i64> {
        let name = retail_domain::casing::proper(&required(&c.name, "customer's name")?);
        let phone = normalize_phone(&c.phone);
        if !phone.is_empty() && phone.len() != 10 {
            return invalid("Enter a 10-digit mobile number, or leave it empty");
        }
        let (gstin, state) = check_party_gst(&c.gstin, &c.state_code)?;
        let phone_opt = (!phone.is_empty()).then_some(phone.clone());
        if let Some(p) = &phone_opt {
            let other: Option<i64> = self.conn().query_row("SELECT id FROM customers WHERE phone = ?1", [p], |r| r.get(0)).optional()?;
            if other.is_some() && other != id {
                return invalid("Another customer already has this mobile number");
            }
        }
        self.tx(|tx| {
            let cid = match id {
                Some(cid) => {
                    tx.execute(
                        "UPDATE customers SET state_code = ?1, gstin = ?2, address = ?3, notes = ?4 WHERE id = ?5",
                        params![state, gstin, c.address.trim(), c.notes.trim(), cid],
                    )?;
                    rename_customer(tx, cid, &name, &phone)?;
                    cid
                }
                None => {
                    tx.execute(
                        "INSERT INTO customers(name, phone, state_code, gstin, address, notes, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![name, phone_opt, state, gstin, c.address.trim(), c.notes.trim(), now_string()],
                    )?;
                    tx.last_insert_rowid()
                }
            };
            audit(tx, Some(user.id), "customer.save", "customer", Some(cid), &name)?;
            Ok(cid)
        })
    }

    pub fn customer(&self, id: i64) -> StoreResult<Customer> {
        self.conn()
            .query_row(
                &format!("SELECT c.id, c.name, COALESCE(c.phone, ''), c.state_code, c.gstin, c.address, c.notes, {CUSTOMER_BALANCE} FROM customers c WHERE c.id = ?1"),
                [id],
                map_customer,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound("Customer".into()))
    }

    pub fn customer_by_phone(&self, phone: &str) -> StoreResult<Option<Customer>> {
        let p = normalize_phone(phone);
        if p.is_empty() {
            return Ok(None);
        }
        Ok(self
            .conn()
            .query_row(
                &format!("SELECT c.id, c.name, COALESCE(c.phone, ''), c.state_code, c.gstin, c.address, c.notes, {CUSTOMER_BALANCE} FROM customers c WHERE c.phone = ?1"),
                [p],
                map_customer,
            )
            .optional()?)
    }

    /// The customers whose name or mobile has `search`, by name. All of them (2026-11-28: the
    /// list stopped at 300, so in a bigger shop names later in the alphabet were not on
    /// Customers unless searched for; it now makes only the rows on screen).
    pub fn customers(&self, search: &str, only_with_dues: bool) -> StoreResult<Vec<Customer>> {
        let like = format!("%{}%", search.trim().to_lowercase());
        let mut st = self.conn().prepare(&format!(
            "SELECT * FROM (SELECT c.id, c.name, COALESCE(c.phone, '') AS phone, c.state_code, c.gstin, c.address, c.notes, {CUSTOMER_DUES} AS dues, {CUSTOMER_ADVANCE} AS adv
             FROM customers c WHERE c.removed_at IS NULL AND lower(c.name || ' ' || COALESCE(c.phone, '') || ' ' || c.phone2) LIKE ?1)
             WHERE (?2 = 0 OR dues > 0) ORDER BY name"
        ))?;
        let rows = st.query_map(params![like, only_with_dues], map_customer)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Bills for one customer, newest first: (id, number, date, total, due).
    pub fn customer_bills(&self, customer_id: i64) -> StoreResult<Vec<(i64, String, String, Paise, Paise)>> {
        let mut st = self.conn().prepare("SELECT id, number, date, total, due FROM sales_invoices WHERE customer_id = ?1 AND status = 'final' AND tailoring_book = 0 ORDER BY id DESC LIMIT 200")?;
        let rows = st.query_map([customer_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, Paise(r.get(3)?), Paise(r.get(4)?))))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Latest saved measurements per job type: (job type, taken on, fields).
    pub fn customer_measurements(&self, customer_id: i64) -> StoreResult<Vec<(String, String, Vec<(String, String)>)>> {
        let mut st = self.conn().prepare(
            "SELECT m.job_type, m.taken_on, m.measurements FROM customer_measurements m
             WHERE m.customer_id = ?1 AND m.id = (SELECT x.id FROM customer_measurements x WHERE x.customer_id = m.customer_id AND lower(x.job_type) = lower(m.job_type) ORDER BY x.taken_on DESC, x.id DESC LIMIT 1)
             ORDER BY m.job_type",
        )?;
        let raw: Vec<(String, String, String)> = st.query_map([customer_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
        raw.into_iter().map(|(j, t, m)| Ok((j, t, serde_json::from_str(&m)?))).collect()
    }

    /// Money owed from before the shop started using the app (paper ledger):
    /// customer dues or vendor dues. Posted against the opening balance account.
    pub fn add_opening_balance(&mut self, owner: &User, party: &str, party_id: i64, amount: Paise, note: &str) -> StoreResult<()> {
        crate::setup::require_owner(owner)?;
        if amount.0 <= 0 {
            return invalid("Enter the amount owed");
        }
        if !matches!(party, "customer" | "vendor") {
            return invalid("Unknown party");
        }
        self.tx(|tx| post_old_dues(tx, owner.id, party, party_id, amount, note))
    }

    pub fn save_vendor(&mut self, user: &User, id: Option<i64>, v: &VendorInput) -> StoreResult<i64> {
        // Vendors in capitals, however typed (the user, 2026-11-26).
        let name = retail_domain::casing::capitals(&required(&v.name, "vendor's name")?);
        let (gstin, state) = check_party_gst(&v.gstin, &v.state_code)?;
        if state.is_empty() {
            return invalid("Choose the vendor's state so GST is split correctly");
        }
        // Never the same vendor twice (the user, 2026-12-06). A record that already repeats
        // another (made before this check) can still be edited, as long as the edit does not
        // make it repeat one more.
        if let Some((other, why)) = self.vendor_already(&name, &gstin, id)? {
            let was = match id {
                Some(vid) => {
                    let old = self.vendor(vid)?;
                    self.vendor_already(&old.name, &old.gstin, Some(vid))?.is_some_and(|(o, w)| o.id == other.id && w == why)
                }
                None => false,
            };
            if !was {
                let what = match why {
                    crate::same_vendor::Why::Gstin => format!("{} already has this GSTIN", other.name),
                    _ => format!("{} is already a vendor", other.name),
                };
                return invalid(match id {
                    None => format!("{what}. Choose it from the list instead"),
                    Some(_) => format!("{what}. If it is the same vendor, use Same vendor twice? to join the two"),
                });
            }
        }
        self.tx(|tx| {
            let vid = match id {
                Some(vid) => {
                    tx.execute(
                        "UPDATE vendors SET name = ?1, phone = ?2, state_code = ?3, gstin = ?4, payment_terms_days = ?5, notes = ?6 WHERE id = ?7",
                        params![name, v.phone.trim(), state, gstin, v.payment_terms_days.max(0), v.notes.trim(), vid],
                    )?;
                    vid
                }
                None => {
                    tx.execute(
                        "INSERT INTO vendors(name, phone, state_code, gstin, payment_terms_days, notes, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                        params![name, v.phone.trim(), state, gstin, v.payment_terms_days.max(0), v.notes.trim(), now_string()],
                    )?;
                    tx.last_insert_rowid()
                }
            };
            audit(tx, Some(user.id), "vendor.save", "vendor", Some(vid), &name)?;
            Ok(vid)
        })
    }

    pub fn vendors(&self, search: &str) -> StoreResult<Vec<Vendor>> {
        let like = format!("%{}%", search.trim().to_lowercase());
        let mut st = self.conn().prepare(
            "SELECT v.id, v.name, v.phone, v.state_code, v.gstin, v.payment_terms_days, v.notes,
                COALESCE((SELECT SUM(total) FROM purchase_bills b WHERE b.vendor_id = v.id AND b.status = 'posted'), 0)
              - COALESCE((SELECT SUM(amount) FROM payments p WHERE p.party_type = 'vendor' AND p.party_id = v.id), 0)
              - COALESCE((SELECT SUM(total) FROM purchase_returns r WHERE r.vendor_id = v.id AND r.settlement = 'reduce_payable'), 0)
              - COALESCE((SELECT SUM(amount) FROM sale_funding_claims f WHERE f.vendor_id = v.id), 0)
              + COALESCE((SELECT SUM(amount) FROM opening_balances o WHERE o.party_type = 'vendor' AND o.party_id = v.id), 0)
             FROM vendors v WHERE v.active = 1 AND lower(v.name) LIKE ?1 ORDER BY v.name",
        )?;
        let rows = st.query_map([like], |r| {
            Ok(Vendor {
                id: r.get(0)?,
                name: r.get(1)?,
                phone: r.get(2)?,
                state_code: r.get(3)?,
                gstin: r.get(4)?,
                payment_terms_days: r.get(5)?,
                notes: r.get(6)?,
                payable: Paise(r.get(7)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn vendor(&self, id: i64) -> StoreResult<Vendor> {
        self.vendors("")?.into_iter().find(|v| v.id == id).ok_or_else(|| StoreError::NotFound("Vendor".into()))
    }

    pub fn save_worker(&mut self, user: &User, id: Option<i64>, name: &str, phone: &str, role: &str) -> StoreResult<i64> {
        let name = retail_domain::casing::proper(&required(name, "name")?);
        if !matches!(role, "cutter" | "tailor" | "both") {
            return invalid("Choose whether this person cuts, stitches, or both");
        }
        self.tx(|tx| {
            let wid = match id {
                Some(wid) => {
                    tx.execute("UPDATE workers SET name = ?1, phone = ?2, role = ?3 WHERE id = ?4", params![name, phone.trim(), role, wid])?;
                    wid
                }
                None => {
                    tx.execute("INSERT INTO workers(name, phone, role, created_at) VALUES (?1, ?2, ?3, ?4)", params![name, phone.trim(), role, now_string()])?;
                    tx.last_insert_rowid()
                }
            };
            audit(tx, Some(user.id), "worker.save", "worker", Some(wid), &name)?;
            Ok(wid)
        })
    }

    pub fn workers(&self) -> StoreResult<Vec<Worker>> {
        let mut st = self.conn().prepare(
            "SELECT w.id, w.name, w.phone, w.role,
                COALESCE((SELECT SUM(CASE WHEN j.cutter_id = w.id THEN j.cutter_cost * j.pieces ELSE 0 END + CASE WHEN j.tailor_id = w.id THEN j.tailor_cost * j.pieces ELSE 0 END)
                          FROM tailoring_jobs j WHERE j.worker_cost_posted = 1), 0)
              - COALESCE((SELECT SUM(amount) FROM payments p WHERE p.party_type = 'worker' AND p.party_id = w.id), 0)
             FROM workers w WHERE w.active = 1 ORDER BY w.name",
        )?;
        let rows = st.query_map([], |r| Ok(Worker { id: r.get(0)?, name: r.get(1)?, phone: r.get(2)?, role: r.get(3)?, payable: Paise(r.get(4)?) }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

fn map_customer(r: &rusqlite::Row) -> rusqlite::Result<Customer> {
    Ok(Customer {
        id: r.get(0)?,
        name: r.get(1)?,
        phone: r.get(2)?,
        state_code: r.get(3)?,
        gstin: r.get(4)?,
        address: r.get(5)?,
        notes: r.get(6)?,
        dues: Paise(r.get(7)?),
        advance: Paise(r.get(8)?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phones_normalize() {
        assert_eq!(normalize_phone("+91 98450 12345"), "9845012345");
        assert_eq!(normalize_phone("09845012345"), "9845012345");
        assert_eq!(normalize_phone("98450-12345"), "9845012345");
    }
}
