//! Tailoring from the owner's phone: measuring a customer, correcting an order's measurements,
//! and the owner's own list of what is measured. Every rule is the computer's; what is added is
//! that a message can arrive twice (its answer was lost on the way), and that the same thing may
//! have been changed on the computer since the phone showed it. The first changes nothing, the
//! second is refused, so nothing is ever put over by someone who has not seen it.

use rusqlite::params;

use crate::clock::{fmt_date, today};
use crate::phones::PairedPhone;
use crate::posting::audit;
use crate::sales::CartCustomer;
use crate::tailoring::{JobField, JobInput, JobType, OrderChange, OrderDetail, same_name};
use crate::{Store, StoreResult, invalid};

pub const CHANGED_ON_PC: &str = "Changed on the PC";

/// The longest measurement: a few words such as "42 loose", never a page.
const LONGEST: usize = 60;

/// A garment as the phone showed it; no id for a new one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Garment {
    pub id: Option<i64>,
    pub name: String,
    pub points: Vec<String>,
}

/// Someone to measure. Their mobile stays on the computer: its last four digits tell two of one
/// name apart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToMeasure {
    pub id: i64,
    pub name: String,
    pub ending: String,
}

fn measured(taken: &[(String, String)]) -> StoreResult<Vec<(String, String)>> {
    let taken: Vec<(String, String)> = taken.iter().map(|(n, v)| (n.clone(), v.trim().to_string())).filter(|(_, v)| !v.is_empty()).collect();
    if taken.is_empty() {
        return invalid("Enter a measurement");
    }
    if let Some((n, _)) = taken.iter().find(|(_, v)| v.chars().count() > LONGEST) {
        return invalid(format!("{n} is too long"));
    }
    Ok(taken)
}

impl Store {
    fn garment(&self, id: i64) -> StoreResult<Option<JobType>> {
        Ok(self.job_types()?.into_iter().find(|j| j.id == id))
    }

    /// Customers found by name or mobile; with nothing typed, whoever ordered stitching or was
    /// measured last.
    pub fn people_to_measure(&self, search: &str) -> StoreResult<Vec<ToMeasure>> {
        let words = search.trim().to_lowercase();
        let number = words.chars().all(|c| c.is_ascii_digit() || " +-".contains(c));
        let typed = if number { crate::parties::normalize_phone(&words) } else { words };
        let mut st = self.conn().prepare(
            "SELECT c.id, c.name, substr(COALESCE(c.phone, ''), -4) FROM customers c
             WHERE c.removed_at IS NULL AND
                CASE WHEN ?1 = '' THEN EXISTS(SELECT 1 FROM tailoring_orders o WHERE o.customer_id = c.id) OR EXISTS(SELECT 1 FROM customer_measurements m WHERE m.customer_id = c.id)
                     ELSE instr(lower(c.name), ?1) > 0 OR instr(COALESCE(c.phone, ''), ?1) > 0 OR instr(c.phone2, ?1) > 0 END
             ORDER BY max(COALESCE((SELECT MAX(o.booked_on) FROM tailoring_orders o WHERE o.customer_id = c.id), ''),
                          COALESCE((SELECT MAX(m.taken_on) FROM customer_measurements m WHERE m.customer_id = c.id), '')) DESC,
                      CASE WHEN ?1 = '' THEN c.id END DESC, c.name
             LIMIT 30",
        )?;
        let rows = st.query_map([typed], |r| Ok(ToMeasure { id: r.get(0)?, name: r.get(1)?, ending: r.get(2)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Keeps what was measured for a customer, a saved one or a new one, to fill in on their
    /// next order. `shown` is what the phone had of them for this garment before.
    pub fn phone_measure(&mut self, phone: &PairedPhone, who: &CartCustomer, garment: i64, shown: &[(String, String)], taken: &[(String, String)]) -> StoreResult<i64> {
        phone.active_owner(self.conn())?;
        let taken = measured(taken)?;
        let Some(g) = self.garment(garment)? else { return invalid(CHANGED_ON_PC) };
        if taken.iter().any(|(n, _)| !g.fields.contains(n)) {
            return invalid(CHANGED_ON_PC);
        }
        let day = fmt_date(today());
        self.tx(|tx| {
            let owner = phone.active_owner(tx)?;
            let person = crate::change_customer::find_or_add(tx, who)?;
            let Some(customer) = person.id else { return invalid("Choose a customer") };
            let last = crate::tailoring::last_measured(tx, customer, &g.name)?;
            if last.as_ref().is_some_and(|(on, was)| *on == day && *was == taken) {
                return Ok(customer);
            }
            if last.map(|(_, was)| was).unwrap_or_default() != shown {
                return invalid(CHANGED_ON_PC);
            }
            tx.execute(
                "INSERT INTO customer_measurements(customer_id, job_type, measurements, taken_on) VALUES (?1, ?2, ?3, ?4)",
                params![customer, g.name, serde_json::to_string(&taken)?, day],
            )?;
            audit(tx, Some(owner.id), "tailoring.measure", "customer", Some(customer), &format!("{} | {}", person.name, g.name))?;
            Ok(customer)
        })
    }

    /// Corrects what was measured for one garment on an order, as Edit order does.
    pub fn phone_measure_job(&mut self, phone: &PairedPhone, order: i64, job: i64, shown: &[(String, String)], taken: &[(String, String)]) -> StoreResult<()> {
        let owner = phone.active_owner(self.conn())?;
        let taken = measured(taken)?;
        let o = self.tailoring_order(order)?;
        let Some(j) = o.jobs.iter().find(|j| j.id == job) else { return invalid(CHANGED_ON_PC) };
        if j.measurements == taken {
            return Ok(());
        }
        let points = self.job_types()?.into_iter().find(|k| same_name(&k.name, &j.job_type)).map(|k| k.fields).unwrap_or_default();
        let known = |n: &String| points.contains(n) || j.measurements.iter().any(|(m, _)| m == n);
        if j.measurements != shown || !taken.iter().all(|(n, _)| known(n)) {
            return invalid(CHANGED_ON_PC);
        }
        let day = |d: &str| if d.is_empty() { Ok(None) } else { crate::clock::parse_date(d).map(Some) };
        let change = OrderChange {
            due_on: day(&o.summary.due_on)?,
            trial_on: day(&o.summary.trial_on)?,
            notes: o.notes.clone(),
            jobs: o
                .jobs
                .iter()
                .map(|x| {
                    let input = JobInput {
                        job_type: x.job_type.clone(),
                        description: x.description.clone(),
                        fabric_source: x.fabric_source.clone(),
                        measurements: if x.id == job { taken.clone() } else { x.measurements.clone() },
                        instructions: x.instructions.clone(),
                        charge: x.charge,
                        pieces: x.pieces,
                    };
                    (Some(x.id), input)
                })
                .collect(),
        };
        self.update_tailoring_order(&owner, order, &change)
    }

    /// Edits an order as it was `shown`: refused when its measurements were corrected on the
    /// owner's phone while the form was open.
    pub fn update_tailoring_order_seen(&mut self, user: &crate::setup::User, shown: &OrderDetail, change: &OrderChange) -> StoreResult<()> {
        let taken = |o: &OrderDetail| o.jobs.iter().map(|j| (j.id, j.measurements.clone())).collect::<Vec<_>>();
        if taken(&self.tailoring_order(shown.summary.id)?) != taken(shown) {
            return invalid("Its measurements were changed on the phone. Close this and open the order again");
        }
        self.update_tailoring_order(user, shown.summary.id, change)
    }

    /// Saves a garment's name and what is measured for it; its charge stays the computer's.
    pub fn phone_save_garment(&mut self, phone: &PairedPhone, shown: &Garment, name: &str, points: &[JobField]) -> StoreResult<i64> {
        let owner = phone.active_owner(self.conn())?;
        let kinds = self.job_types()?;
        let after: Vec<String> = points.iter().map(|p| crate::tailoring::point_name(&p.name)).filter(|p| !p.is_empty()).collect();
        let named = retail_domain::casing::proper(name);
        let now = match shown.id {
            Some(id) => kinds.iter().find(|k| k.id == id),
            None => kinds.iter().find(|k| k.name == named),
        };
        match now {
            Some(k) if k.name == named && k.fields == after => return Ok(k.id),
            Some(k) if shown.id.is_some() && (k.name != shown.name || k.fields != shown.points) => return invalid(CHANGED_ON_PC),
            None if shown.id.is_some() => return invalid(CHANGED_ON_PC),
            _ => {}
        }
        let charge = now.filter(|_| shown.id.is_some()).map(|k| k.default_charge).unwrap_or_default();
        self.save_job_type(&owner, shown.id, name, charge, points)
    }

    /// Takes a garment off the list; one already gone stays gone.
    pub fn phone_remove_garment(&mut self, phone: &PairedPhone, shown: &Garment) -> StoreResult<()> {
        let owner = phone.active_owner(self.conn())?;
        let Some(k) = shown.id.map(|id| self.garment(id)).transpose()?.flatten() else { return Ok(()) };
        // A number is used again for the next garment.
        if k.name != shown.name {
            return if self.job_types()?.iter().any(|j| j.name == shown.name) { invalid(CHANGED_ON_PC) } else { Ok(()) };
        }
        self.remove_job_type(&owner, k.id)
    }
}
