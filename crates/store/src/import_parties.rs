//! Customers and vendors from a spreadsheet (PRD §20.1): a shop moving from a paper ledger
//! or another app brings its customers and vendors with their old dues. The file is checked
//! first and the owner sees what will happen (new, already in the shop, old dues, or the
//! rows to fix); nothing is saved until they confirm, and then everything is saved in one
//! transaction or nothing is.
//!
//! A row that is already in the shop (the same mobile for customers; the same GSTIN or name
//! for vendors) is left as it is, old dues included, so importing the same file twice never
//! counts dues twice.

use std::collections::BTreeMap;

use retail_domain::Paise;
use rusqlite::params;

use crate::clock::now_string;
use crate::customers::parse_day_month;
use crate::cuts::detail_key;
use crate::import::parse_csv;
use crate::parties::{check_party_gst, normalize_phone, post_old_dues};
use crate::posting::audit;
use crate::setup::{STATES, User, require_owner};
use crate::{Store, StoreResult};

pub const CUSTOMER_TEMPLATE: &str = "name,mobile,area,address,gstin,birthday,anniversary,old dues,note
Lakshmi Rao,9845012345,Kuvempunagar,\"14, 2nd Cross, Mysuru\",,12 Mar,5 Dec,1500,Khata page 4
Suma Hegde,9844400112,Saraswathipuram,,,,,,
";

pub const VENDOR_TEMPLATE: &str = "name,mobile,gstin,state,payment days,old dues,note
Metro Apparel,9880011122,,Karnataka,30,25000,Bills come monthly
Surat Sarees,9824012345,,Gujarat,45,,
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartyKind {
    Customers,
    Vendors,
}

impl PartyKind {
    fn party(self) -> &'static str {
        match self {
            PartyKind::Customers => "customer",
            PartyKind::Vendors => "vendor",
        }
    }
}

/// What a file holds, before or after importing it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartyImport {
    /// The rows that are new, by name ("Lakshmi Rao, owes ₹1,500.00").
    pub new_rows: Vec<String>,
    /// Rows already in the shop, left as they are: "Row 3: Suma Hegde (9844400112) is already a customer".
    pub skipped: Vec<String>,
    /// Rows to fix; when any, nothing is imported.
    pub errors: Vec<String>,
    /// Old dues on the new rows and how many rows have them.
    pub dues: Paise,
    pub with_dues: usize,
    /// True once saved.
    pub imported: bool,
}

struct Row {
    line: usize,
    name: String,
    phone: String,
    area: String,
    address: String,
    gstin: String,
    state: String,
    birthday: String,
    anniversary: String,
    terms: i64,
    dues: Paise,
    note: String,
}

fn col(header: &[String], names: &[&str]) -> Option<usize> {
    header.iter().position(|h| {
        let h = h.trim().to_ascii_lowercase().replace([' ', '_', '.', '-'], "");
        names.iter().any(|n| h == *n)
    })
}

/// A state written as its GST code ("29") or its name ("Karnataka").
fn state_code(text: &str) -> Option<String> {
    let t = text.trim();
    let code = if t.len() == 1 { format!("0{t}") } else { t.to_string() };
    STATES.iter().find(|(c, n)| *c == code || n.eq_ignore_ascii_case(t)).map(|(c, _)| c.to_string())
}

impl Store {
    fn read_parties(&self, kind: PartyKind, text: &str) -> StoreResult<(PartyImport, Vec<Row>)> {
        let mut rep = PartyImport::default();
        let rows = parse_csv(text);
        let Some((header, body)) = rows.split_first() else {
            rep.errors.push("The file is empty".into());
            return Ok((rep, vec![]));
        };
        let who = match kind {
            PartyKind::Customers => "customer",
            PartyKind::Vendors => "vendor",
        };
        let c = |names: &[&str]| col(header, names);
        let Some(c_name) = c(&["name", who, &format!("{who}name")]) else {
            rep.errors.push("The first row must have column names, including 'name'. Use the template.".into());
            return Ok((rep, vec![]));
        };
        let (c_phone, c_area, c_address, c_gstin, c_state, c_bday, c_anniv, c_terms, c_dues, c_note) = (
            c(&["mobile", "phone", "mobileno", "phoneno", "mobilenumber", "phonenumber", "contact"]),
            c(&["area", "locality"]),
            c(&["address"]),
            c(&["gstin", "gst", "gstno", "gstnumber"]),
            c(&["state", "statecode"]),
            c(&["birthday", "dob", "dateofbirth"]),
            c(&["anniversary"]),
            c(&["paymentdays", "paymentterms", "creditdays", "days"]),
            c(&["olddues", "dues", "due", "owes", "balance", "openingbalance", "amountdue"]),
            c(&["note", "notes", "remarks"]),
        );
        let get = |r: &Vec<String>, i: Option<usize>| i.and_then(|i| r.get(i)).map(|s| s.trim().to_string()).unwrap_or_default();
        let mut out = Vec::new();
        for (n, r) in body.iter().enumerate() {
            let line = n + 2;
            let mut errs = Vec::new();
            let name = get(r, Some(c_name)).split_whitespace().collect::<Vec<_>>().join(" ");
            if name.is_empty() {
                rep.errors.push(format!("Row {line}: the name is empty"));
                continue;
            }
            let raw_phone = get(r, c_phone);
            let phone = normalize_phone(&raw_phone);
            if !phone.is_empty() && phone.len() != 10 {
                errs.push(format!("mobile '{raw_phone}' is not a 10-digit number"));
            }
            let gstin_text = get(r, c_gstin);
            let state_text = get(r, c_state);
            let state_given = if state_text.is_empty() {
                String::new()
            } else {
                match state_code(&state_text) {
                    Some(code) => code,
                    None => {
                        errs.push(format!("state '{state_text}' is not an Indian state. Write its name or GST code, like Karnataka or 29"));
                        String::new()
                    }
                }
            };
            let (gstin, state) = match check_party_gst(&gstin_text, &state_given) {
                Ok(v) => v,
                Err(e) => {
                    errs.push(format!("GSTIN '{gstin_text}': {e}"));
                    (String::new(), String::new())
                }
            };
            if kind == PartyKind::Vendors && state.is_empty() && errs.is_empty() {
                errs.push("needs the vendor's state (or GSTIN) so GST on their bills is split correctly".into());
            }
            let day = |text: String, what: &str, errs: &mut Vec<String>| -> String {
                parse_day_month(&text).unwrap_or_else(|_| {
                    errs.push(format!("{what} '{text}' is not a day and month, like 12 Mar or 12-03-1985"));
                    String::new()
                })
            };
            let birthday = day(get(r, c_bday), "birthday", &mut errs);
            let anniversary = day(get(r, c_anniv), "anniversary", &mut errs);
            let dues_text = get(r, c_dues).replace(['₹', ','], "");
            let dues = if dues_text.trim().is_empty() {
                Paise::ZERO
            } else {
                match Paise::parse(dues_text.trim()) {
                    Ok(p) if p.is_negative() => {
                        errs.push(format!("old dues '{}' are below zero; only money owed can be imported", dues_text.trim()));
                        Paise::ZERO
                    }
                    Ok(p) => p,
                    Err(_) => {
                        errs.push(format!("old dues '{}' is not an amount", dues_text.trim()));
                        Paise::ZERO
                    }
                }
            };
            let terms_text = get(r, c_terms);
            let terms = if terms_text.is_empty() {
                0
            } else {
                terms_text.parse::<i64>().ok().filter(|d| (0..=365).contains(d)).unwrap_or_else(|| {
                    errs.push(format!("payment days '{terms_text}' is not a number of days"));
                    0
                })
            };
            if !errs.is_empty() {
                rep.errors.push(format!("Row {line}: {name} – {}", errs.join("; ")));
                continue;
            }
            out.push(Row {
                line,
                name,
                phone,
                area: get(r, c_area),
                address: get(r, c_address),
                gstin,
                state,
                birthday,
                anniversary,
                terms,
                dues,
                note: get(r, c_note),
            });
        }

        // The same customer or vendor twice in the file is a mistake to fix.
        let key = |r: &Row| match kind {
            PartyKind::Customers if !r.phone.is_empty() => format!("mobile {}", r.phone),
            PartyKind::Vendors if !r.gstin.is_empty() => format!("GSTIN {}", r.gstin),
            _ => format!("name {}", detail_key(&r.name)),
        };
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        for r in &out {
            let mut keys = vec![key(r)];
            if kind == PartyKind::Vendors {
                keys.push(format!("name {}", detail_key(&r.name)));
            }
            keys.dedup();
            for k in keys {
                if let Some(first) = seen.insert(k.clone(), r.line) {
                    rep.errors.push(match (k.starts_with("name"), kind) {
                        (true, PartyKind::Customers) => format!("Rows {first} and {}: {} is in the file twice. Keep one, or add each one's mobile", r.line, r.name),
                        (true, PartyKind::Vendors) => format!("Rows {first} and {}: {} is in the file twice. Keep one", r.line, r.name),
                        (false, _) => format!("Rows {first} and {}: the same {k} is in the file twice. Keep one", r.line),
                    });
                }
            }
        }

        // Already in the shop: left as it is.
        let mut keep = Vec::new();
        for r in out {
            let existing: Option<(String, String)> = match kind {
                PartyKind::Customers if !r.phone.is_empty() => self
                    .conn()
                    .query_row("SELECT name, COALESCE(phone, '') FROM customers WHERE phone = ?1 OR (phone2 = ?1 AND phone2 != '')", [&r.phone], |x| Ok((x.get(0)?, x.get(1)?)))
                    .ok(),
                PartyKind::Customers => {
                    let mut st = self.conn().prepare("SELECT name, COALESCE(phone, '') FROM customers")?;
                    let found = st.query_map([], |x| Ok((x.get::<_, String>(0)?, x.get::<_, String>(1)?)))?.filter_map(Result::ok).find(|(n, _)| detail_key(n) == detail_key(&r.name));
                    found
                }
                PartyKind::Vendors => {
                    let mut st = self.conn().prepare("SELECT name, gstin FROM vendors")?;
                    let found = st
                        .query_map([], |x| Ok((x.get::<_, String>(0)?, x.get::<_, String>(1)?)))?
                        .filter_map(Result::ok)
                        .find(|(n, g)| detail_key(n) == detail_key(&r.name) || (!r.gstin.is_empty() && g.eq_ignore_ascii_case(&r.gstin)));
                    found
                }
            };
            match existing {
                Some((name, _)) => {
                    let dues = if r.dues.0 > 0 { format!("; its old dues of {} were not added", r.dues.format_inr()) } else { String::new() };
                    // Spelled as the shop writes it (vendors in capitals), it may be the same.
                    let typed = match kind {
                        PartyKind::Vendors => retail_domain::casing::capitals(&r.name),
                        PartyKind::Customers => retail_domain::casing::proper(&r.name),
                    };
                    let same = if name == typed || name == r.name { String::new() } else { format!(" as {name}") };
                    let by = match kind {
                        PartyKind::Customers if !r.phone.is_empty() => format!(" ({})", r.phone),
                        _ => String::new(),
                    };
                    rep.skipped.push(format!("Row {}: {}{by} is already in the shop{same}{dues}", r.line, r.name));
                }
                None => keep.push(r),
            }
        }
        for r in &keep {
            if r.dues.0 > 0 {
                rep.dues += r.dues;
                rep.with_dues += 1;
                let owes = match kind {
                    PartyKind::Customers => "owes",
                    PartyKind::Vendors => "is owed",
                };
                rep.new_rows.push(format!("{}, {owes} {}", r.name, r.dues.format_inr()));
            } else {
                rep.new_rows.push(r.name.clone());
            }
        }
        Ok((rep, keep))
    }

    /// Reads a customers or vendors file and says what importing it would do. Changes nothing.
    pub fn check_party_import(&self, kind: PartyKind, text: &str) -> StoreResult<PartyImport> {
        Ok(self.read_parties(kind, text)?.0)
    }

    /// Imports the new customers or vendors in a file, with their old dues, in one
    /// transaction. Nothing is saved if any row is wrong. Owner only, as old dues go into
    /// the books.
    pub fn import_parties_csv(&mut self, owner: &User, kind: PartyKind, text: &str) -> StoreResult<PartyImport> {
        require_owner(owner)?;
        let (mut rep, rows) = self.read_parties(kind, text)?;
        if !rep.errors.is_empty() || rows.is_empty() {
            return Ok(rep);
        }
        self.tx(|tx| {
            for r in &rows {
                let id = match kind {
                    PartyKind::Customers => {
                        tx.execute(
                            "INSERT INTO customers(name, phone, state_code, gstin, address, notes, created_at, area, birthday, anniversary)
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                            params![retail_domain::casing::proper(&r.name), (!r.phone.is_empty()).then_some(&r.phone), r.state, r.gstin, r.address, r.note, now_string(), r.area, r.birthday, r.anniversary],
                        )?;
                        tx.last_insert_rowid()
                    }
                    PartyKind::Vendors => {
                        tx.execute(
                            "INSERT INTO vendors(name, phone, state_code, gstin, payment_terms_days, notes, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                            params![retail_domain::casing::capitals(&r.name), r.phone, r.state, r.gstin, r.terms, r.note, now_string()],
                        )?;
                        tx.last_insert_rowid()
                    }
                };
                if r.dues.0 > 0 {
                    post_old_dues(tx, owner.id, kind.party(), id, r.dues, &format!("Imported from a spreadsheet (row {})", r.line))?;
                }
            }
            audit(
                tx,
                Some(owner.id),
                &format!("import.{}s", kind.party()),
                kind.party(),
                None,
                &format!("{} added, {} already in the shop, old dues {}", rows.len(), rep.skipped.len(), rep.dues.to_plain()),
            )
        })?;
        rep.imported = true;
        Ok(rep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_by_code_or_name() {
        assert_eq!(state_code("29").as_deref(), Some("29"));
        assert_eq!(state_code("karnataka").as_deref(), Some("29"));
        assert_eq!(state_code("7").as_deref(), Some("07"));
        assert_eq!(state_code("Atlantis"), None);
    }
}
