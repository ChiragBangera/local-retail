//! Money still to come from customers, for the owner's phone (UI/UX foundation §18.23):
//! everyone who owes, however often they were reminded, the longest unpaid first. The
//! computer's Reminders is a list of what to do today; this one is of who owes. Shop bills
//! and old dues only; stitching money is the tailoring business's own.

use std::collections::HashMap;

use retail_domain::Paise;
use rusqlite::{OptionalExtension, params};
use time::Date;

use crate::clock::{parse_date, today};
use crate::dues::{Of, owing};
use crate::phones::PairedPhone;
use crate::{Store, StoreResult};

/// One customer who owes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Owing {
    pub customer_id: i64,
    pub name: String,
    pub amount: Paise,
    /// The day of their oldest bill or old dues with money left, and how long ago it was.
    pub since: Date,
    pub days: i64,
    /// As long as the owner lets a bill wait before the first reminder.
    pub late: bool,
    /// The last time they were messaged or called about what they owe now.
    pub reminded: Option<Date>,
    pub has_mobile: bool,
    pub no_messages: bool,
}

/// A dues reminder ready to send. Its mobile number and words are for the moment of sending
/// only, so neither shows in a log.
#[derive(Clone, PartialEq, Eq)]
pub struct DuesMessage {
    /// Ten digits.
    pub phone: String,
    pub words: String,
}

impl std::fmt::Debug for DuesMessage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DuesMessage(redacted)")
    }
}

impl Store {
    /// Everyone who owes, the longest unpaid first.
    pub fn customers_owing(&self) -> StoreResult<Vec<Owing>> {
        let mut list = self.owing_of(Of::Everyone)?;
        list.sort_by(|a, b| a.since.cmp(&b.since).then(b.amount.cmp(&a.amount)).then(a.name.cmp(&b.name)).then(a.customer_id.cmp(&b.customer_id)));
        Ok(list)
    }

    /// One customer, or `None` when they owe nothing.
    pub fn customer_owing(&self, customer_id: i64) -> StoreResult<Option<Owing>> {
        Ok(self.owing_of(Of::Customers(&[customer_id]))?.pop())
    }

    fn owing_of(&self, of: Of) -> StoreResult<Vec<Owing>> {
        let c = self.conn();
        let after = self.reminder_days().dues_after;
        let now = today();
        let last: HashMap<i64, String> = c
            .prepare_cached("SELECT customer_id, MAX(date) FROM reminders WHERE kind = 'dues' AND action IN ('sent', 'called') GROUP BY customer_id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        let mut who = c.prepare_cached("SELECT name, length(COALESCE(phone, '')) = 10, no_messages FROM customers WHERE id = ?1")?;
        owing(c, of)?
            .into_iter()
            .map(|(id, unpaid)| {
                let since = parse_date(&unpaid[0].date)?;
                let days = (now - since).whole_days();
                let (name, has_mobile, no_messages) = who.query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                // A reminder about bills paid since is not about these.
                let reminded = last.get(&id).map(|d| parse_date(d)).transpose()?.filter(|d| *d >= since);
                Ok(Owing { customer_id: id, name, amount: Paise(unpaid.iter().map(|u| u.left).sum()), since, days, late: days >= after, reminded, has_mobile, no_messages })
            })
            .collect()
    }

    /// The reminder to send this customer, in their language, the same words the computer
    /// uses. `None` when nothing is left to pay, they have no mobile, or they asked for no
    /// messages.
    pub fn dues_message(&self, customer_id: i64) -> StoreResult<Option<DuesMessage>> {
        let c = self.conn();
        let who: Option<(String, String, String)> = c
            .query_row(
                "SELECT name, phone, language FROM customers WHERE id = ?1 AND length(COALESCE(phone, '')) = 10 AND NOT no_messages AND removed_at IS NULL",
                params![customer_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((name, phone, language)) = who else { return Ok(None) };
        let Some(unpaid) = owing(c, Of::Customers(&[customer_id]))?.remove(&customer_id) else { return Ok(None) };
        let shop = self.company().map(|x| x.name).unwrap_or_default();
        let fields = self.dues_fields(customer_id, &name, &shop, &unpaid)?;
        Ok(Some(DuesMessage { phone, words: crate::reminders::dues_words(&self.reminder_message("dues", &language), &fields) }))
    }

    /// The paired owner sent this customer a dues reminder from the phone. Who that is and how
    /// much is owed are worked out here, never taken from the phone.
    pub fn phone_reminded(&mut self, phone: &PairedPhone, customer_id: i64) -> StoreResult<()> {
        self.tx(|tx| {
            let owner = phone.active_owner(tx)?;
            let left = owing(tx, Of::Customers(&[customer_id]))?.remove(&customer_id).unwrap_or_default();
            let amount = Paise(left.iter().map(|u| u.left).sum());
            crate::reminders::record(tx, &owner, customer_id, "dues", 0, "sent", "", amount)
        })
    }
}
