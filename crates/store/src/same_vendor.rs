//! The same vendor twice (the user, 2026-12-06: two vendors in the shop each had another record
//! with the same GSTIN, one of them misspelt). A vendor added or edited may not repeat one
//! already in the shop: the same GSTIN, or the same name whatever its capitals, spaces, and dots
//! (two businesses with one name stay apart only when each has its own GSTIN). A name a letter
//! or two from another vendor's is asked about before it is added. Two records already made
//! for one vendor are joined: everything of the other record moves to the kept one, and the
//! other record goes. A vendor added by mistake, with nothing recorded with it, is deleted.

use retail_domain::Paise;
use rusqlite::params;

use crate::details::{letters, looks_alike};
use crate::parties::Vendor;
use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// Why two vendors are probably one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The same GSTIN: one business, whatever the names say.
    Gstin,
    /// The same name, as letters and digits ("A.B. Traders" is A B TRADERS).
    Name,
    /// Names a letter or two apart, probably one misspelt. Only asked about.
    LooksAlike,
}

impl Why {
    /// "same GSTIN", for the rows that suggest a vendor to join.
    pub fn words(self) -> &'static str {
        match self {
            Why::Gstin => "same GSTIN",
            Why::Name => "same name",
            Why::LooksAlike => "name a letter or two apart",
        }
    }
}

/// A vendor's name as letters and digits only, in lower case.
pub(crate) fn name_key(name: &str) -> String {
    letters(&name.to_lowercase()).into_iter().collect()
}

/// Whether a vendor named `name` with `gstin` is surely `v` again: the same GSTIN, or the same
/// name unless each has its own GSTIN.
fn surely_same(name: &str, gstin: &str, v: &Vendor) -> Option<Why> {
    let (g, vg) = (gstin.trim(), v.gstin.trim());
    if !g.is_empty() && g.eq_ignore_ascii_case(vg) {
        return Some(Why::Gstin);
    }
    let key = name_key(name);
    let apart = !g.is_empty() && !vg.is_empty();
    (!key.is_empty() && key == name_key(&v.name) && !apart).then_some(Why::Name)
}

/// What joining a vendor's record into another would move.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VendorRecords {
    /// Vendor bills added to stock.
    pub bills: i64,
    /// Vendor bills still being entered.
    pub drafts: i64,
    /// Goods sent back.
    pub returns: i64,
    /// Payments to them, and money they refunded.
    pub payments: i64,
    /// What the shop owes them now.
    pub payable: Paise,
}

/// Every table and column that points at a vendor, so a table added later is not missed.
fn vendor_links(conn: &rusqlite::Connection) -> StoreResult<Vec<(String, String)>> {
    let mut st = conn.prepare(
        "SELECT m.name, f.\"from\" FROM sqlite_master m JOIN pragma_foreign_key_list(m.name) f
         WHERE m.type = 'table' AND f.\"table\" = 'vendors' ORDER BY m.name",
    )?;
    let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// "a, b and c".
fn and_list(xs: &[String]) -> String {
    match xs {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

impl Store {
    /// The vendor already in the shop that a vendor named `name` with `gstin` would repeat,
    /// and why; `except` is the vendor being edited.
    pub fn vendor_already(&self, name: &str, gstin: &str, except: Option<i64>) -> StoreResult<Option<(Vendor, Why)>> {
        let mut by_name = None;
        for v in self.vendors("")?.into_iter().filter(|v| Some(v.id) != except) {
            match surely_same(name, gstin, &v) {
                Some(Why::Gstin) => return Ok(Some((v, Why::Gstin))),
                Some(why) if by_name.is_none() => by_name = Some((v, why)),
                _ => {}
            }
        }
        Ok(by_name)
    }

    /// Vendors whose name is a letter or two from `name`, probably the same one misspelt, to
    /// ask about before it is added.
    pub fn vendor_look_alikes(&self, name: &str, except: Option<i64>) -> StoreResult<Vec<Vendor>> {
        let key = name_key(name);
        if key.is_empty() {
            return Ok(vec![]);
        }
        Ok(self.vendors("")?.into_iter().filter(|v| Some(v.id) != except && name_key(&v.name) != key && looks_alike(&name_key(&v.name), &key)).collect())
    }

    /// Other vendors that may be this one twice, likeliest first: the same GSTIN, the same
    /// name, then a name a letter or two apart.
    pub fn same_vendor_suggestions(&self, id: i64) -> StoreResult<Vec<(Vendor, Why)>> {
        let me = self.vendor(id)?;
        let mut out: Vec<(Vendor, Why)> = self
            .vendors("")?
            .into_iter()
            .filter(|v| v.id != id)
            .filter_map(|v| {
                let why = surely_same(&me.name, &me.gstin, &v).or_else(|| looks_alike(&name_key(&me.name), &name_key(&v.name)).then_some(Why::LooksAlike))?;
                Some((v, why))
            })
            .collect();
        out.sort_by_key(|(v, why)| (*why as u8, v.name.clone()));
        Ok(out)
    }

    /// The vendors in the shop that are surely one vendor twice (the same GSTIN, or the same
    /// name), each group in name order, for the notice on Vendors.
    pub fn same_vendor_groups(&self) -> StoreResult<Vec<(Vec<Vendor>, Why)>> {
        let all = self.vendors("")?;
        let mut group: Vec<usize> = (0..all.len()).collect();
        let mut why: Vec<Option<Why>> = vec![None; all.len()];
        fn root(g: &mut [usize], mut i: usize) -> usize {
            while g[i] != i {
                g[i] = g[g[i]];
                i = g[i];
            }
            i
        }
        for i in 0..all.len() {
            for j in i + 1..all.len() {
                if let Some(w) = surely_same(&all[i].name, &all[i].gstin, &all[j]) {
                    let (a, b) = (root(&mut group, i), root(&mut group, j));
                    group[b] = a;
                    let r = root(&mut group, a);
                    why[r] = Some(match (why[a], why[b], w) {
                        (Some(Why::Gstin), ..) | (_, Some(Why::Gstin), _) | (.., Why::Gstin) => Why::Gstin,
                        _ => Why::Name,
                    });
                }
            }
        }
        let mut out: Vec<(Vec<Vendor>, Why)> = vec![];
        let mut seen: Vec<usize> = vec![];
        for i in 0..all.len() {
            let r = root(&mut group, i);
            if let Some(w) = why[r] {
                match seen.iter().position(|&x| x == r) {
                    Some(k) => out[k].0.push(all[i].clone()),
                    None => {
                        seen.push(r);
                        out.push((vec![all[i].clone()], w));
                    }
                }
            }
        }
        Ok(out)
    }

    /// What a vendor's record holds, for the question before joining it into another.
    pub fn vendor_records(&self, id: i64) -> StoreResult<VendorRecords> {
        let n = |sql: &str| -> StoreResult<i64> { Ok(self.conn().query_row(sql, [id], |r| r.get(0))?) };
        Ok(VendorRecords {
            bills: n("SELECT COUNT(*) FROM purchase_bills WHERE vendor_id = ?1 AND status = 'posted'")?,
            drafts: n("SELECT COUNT(*) FROM purchase_bills WHERE vendor_id = ?1 AND status = 'draft'")?,
            returns: n("SELECT COUNT(*) FROM purchase_returns WHERE vendor_id = ?1")?,
            payments: n("SELECT COUNT(*) FROM payments WHERE party_type = 'vendor' AND party_id = ?1")?,
            payable: self.vendor(id)?.payable,
        })
    }

    /// What is recorded with a vendor, in words ("2 vendor bills", "1 payment"); empty when
    /// nothing is, and the vendor can be deleted. Their item codes do not count: they go with
    /// the vendor.
    pub fn vendor_in_use(&self, id: i64) -> StoreResult<Vec<String>> {
        let rec = self.vendor_records(id)?;
        let n = |sql: &str| -> StoreResult<i64> { Ok(self.conn().query_row(sql, [id], |r| r.get(0))?) };
        let old_dues = n("SELECT COUNT(*) FROM opening_balances WHERE party_type = 'vendor' AND party_id = ?1")?;
        let mut others = 0;
        for (table, column) in vendor_links(self.conn())? {
            if !matches!(table.as_str(), "purchase_bills" | "purchase_returns" | "vendor_item_codes") {
                others += n(&format!("SELECT COUNT(*) FROM {table} WHERE {column} = ?1"))?;
            }
        }
        let mut has = Vec::new();
        let mut say = |count: i64, one: &str, many: &str| {
            if count > 0 {
                has.push(format!("{count} {}", if count == 1 { one } else { many }));
            }
        };
        say(rec.bills, "vendor bill", "vendor bills");
        say(rec.drafts, "vendor bill being entered", "vendor bills being entered");
        say(rec.returns, "return of goods", "returns of goods");
        say(rec.payments, "payment", "payments");
        say(old_dues, "old due", "old dues");
        say(others, "sale they fund", "sales they fund");
        Ok(has)
    }

    /// Deletes a vendor added by mistake (the user, 2026-12-06: a vendor could not be
    /// deleted), with its item codes. Only one with nothing recorded with it: a vendor's bills,
    /// payments, and dues stay for the books and the GST returns, and a record made twice is
    /// joined into the other instead. Owner only, and recorded.
    pub fn delete_vendor(&mut self, owner: &User, id: i64) -> StoreResult<()> {
        require_owner(owner)?;
        let v = self.vendor(id)?;
        let has = self.vendor_in_use(id)?;
        if !has.is_empty() {
            return invalid(format!(
                "{} has {}, kept for your books and GST, so it cannot be deleted. If it is another vendor's record twice, join the two with Same vendor twice?",
                v.name,
                and_list(&has)
            ));
        }
        self.tx(|tx| {
            tx.execute("DELETE FROM vendor_item_codes WHERE vendor_id = ?1", [id])?;
            tx.execute("DELETE FROM vendors WHERE id = ?1", [id])?;
            let gst = if v.gstin.is_empty() { String::new() } else { format!(" ({})", v.gstin) };
            audit(tx, Some(owner.id), "vendor.delete", "vendor", Some(id), &format!("{}{gst}", v.name))
        })
    }

    /// The vendor's bill numbers that both records have: probably one bill entered twice.
    pub fn bill_numbers_on_both(&self, a: i64, b: i64) -> StoreResult<Vec<String>> {
        let mut st = self.conn().prepare(
            "SELECT DISTINCT x.supplier_bill_no FROM purchase_bills x JOIN purchase_bills y ON lower(trim(x.supplier_bill_no)) = lower(trim(y.supplier_bill_no))
             WHERE x.vendor_id = ?1 AND y.vendor_id = ?2 AND x.status = 'posted' AND y.status = 'posted' AND trim(x.supplier_bill_no) != '' ORDER BY 1",
        )?;
        let rows = st.query_map(params![a, b], |r| r.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Joins `other` into `keep`: its vendor bills, goods sent back, payments, old dues, claims,
    /// sales they fund, and item codes become `keep`'s (where both have a code for one size and
    /// colour, `keep`'s stays); `keep` takes the details it lacks; `other`'s record goes. What
    /// the shop owes adds up the same and no journal changes. Two vendors with different
    /// GSTINs or states are two businesses and are not joined. Owner only, and recorded.
    pub fn join_vendors(&mut self, owner: &User, keep: i64, other: i64) -> StoreResult<()> {
        require_owner(owner)?;
        if keep == other {
            return invalid("Choose the other record of this vendor");
        }
        let a = self.vendor(keep)?;
        let b = self.vendor(other)?;
        if !a.gstin.is_empty() && !b.gstin.is_empty() && !a.gstin.eq_ignore_ascii_case(&b.gstin) {
            return invalid(format!("{} and {} have different GSTINs, so they are two businesses", a.name, b.name));
        }
        if !a.state_code.is_empty() && !b.state_code.is_empty() && a.state_code != b.state_code {
            return invalid(format!("{} and {} are in different states, so they are two businesses", a.name, b.name));
        }
        let (a_terms, b_terms) = (self.vendor_terms(keep)?, self.vendor_terms(other)?);
        self.tx(|tx| {
            for (table, column) in &vendor_links(tx)? {
                if table == "vendor_item_codes" {
                    tx.execute(&format!("UPDATE OR IGNORE {table} SET {column} = ?1 WHERE {column} = ?2"), params![keep, other])?;
                    tx.execute(&format!("DELETE FROM {table} WHERE {column} = ?1"), [other])?;
                } else {
                    tx.execute(&format!("UPDATE {table} SET {column} = ?1 WHERE {column} = ?2"), params![keep, other])?;
                }
            }
            tx.execute("UPDATE payments SET party_id = ?1 WHERE party_type = 'vendor' AND party_id = ?2", params![keep, other])?;
            tx.execute("UPDATE opening_balances SET party_id = ?1 WHERE party_type = 'vendor' AND party_id = ?2", params![keep, other])?;
            let fill = |x: &str, y: &str| if x.trim().is_empty() { y.trim().to_string() } else { x.to_string() };
            let notes = match (a.notes.trim(), b.notes.trim()) {
                (x, "") => x.to_string(),
                ("", y) => y.to_string(),
                (x, y) if x == y => x.to_string(),
                (x, y) => format!("{x} · {y}"),
            };
            let more = |x: i64, y: i64| if x > 0 { x } else { y };
            tx.execute(
                "UPDATE vendors SET phone = ?1, gstin = ?2, state_code = ?3, notes = ?4, payment_terms_days = ?5, lead_days = ?6, min_order = ?7 WHERE id = ?8",
                params![
                    fill(&a.phone, &b.phone),
                    fill(&a.gstin, &b.gstin).to_ascii_uppercase(),
                    fill(&a.state_code, &b.state_code),
                    notes,
                    more(a_terms.credit_days, b_terms.credit_days),
                    more(a_terms.lead_days, b_terms.lead_days),
                    more(a_terms.min_order.0, b_terms.min_order.0),
                    keep
                ],
            )?;
            tx.execute("DELETE FROM vendors WHERE id = ?1", [other])?;
            let gst = |g: &str| if g.is_empty() { String::new() } else { format!(" ({g})") };
            audit(tx, Some(owner.id), "vendor.join", "vendor", Some(keep), &format!("{}{} joined into {}{}", b.name, gst(&b.gstin), a.name, gst(&a.gstin)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(name: &str, gstin: &str) -> Vendor {
        Vendor { name: name.into(), gstin: gstin.into(), ..Default::default() }
    }

    #[test]
    fn the_same_gstin_or_the_same_letters_is_the_same_vendor() {
        assert_eq!(surely_same("Anything", "29aaaaa0000a1zy", &v("R R TEXTILES", "29AAAAA0000A1ZY")), Some(Why::Gstin));
        assert_eq!(surely_same("r.r. textiles", "", &v("R R TEXTILES", "")), Some(Why::Name));
        assert_eq!(surely_same("RR Textiles", "29AAAAA0000A1ZY", &v("R R TEXTILES", "")), Some(Why::Name), "one GSTIN only: still one vendor");
        assert_eq!(surely_same("R R TEXTILES", "29AAAAA0000A1ZY", &v("R R TEXTILES", "33BBBBB0000B1ZP")), None, "two GSTINs: two businesses");
        assert_eq!(surely_same("R R TEXTILE", "", &v("R R TEXTILES", "")), None, "a letter apart is only asked about");
    }
}
