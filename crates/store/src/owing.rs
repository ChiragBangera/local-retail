//! Money still to come from customers, for Dues on the computer (UI/UX foundation §5.4) and
//! on the owner's phone (§18.23): everyone who owes, however often they were reminded, the
//! longest unpaid first, and who is due a reminder today. Shop bills and old dues only;
//! stitching money is the tailoring business's own.

use std::collections::{BTreeSet, HashMap};

use retail_domain::Paise;
use rusqlite::{OptionalExtension, params};
use time::Date;

use crate::clock::{fmt_date, parse_date, today};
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
    /// Due a reminder today by the owner's days: late, not reminded within them or too often
    /// already, not skipped until later, and not messaged or called today about anything.
    pub remind: bool,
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

/// What the reminders say about one customer.
#[derive(Default)]
struct Asked {
    /// The days they were messaged or called about dues. Both on one day are one reminder.
    days: BTreeSet<String>,
    /// Messaged or called today, about anything: nobody is asked twice in a day.
    today: bool,
    /// Dues put off until a later day.
    put_off: bool,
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
        let rule = self.reminder_days();
        let now = today();
        let mut asked: HashMap<i64, Asked> = HashMap::new();
        let mut st = c.prepare_cached(
            "SELECT customer_id, kind = 'dues', action = 'skipped', date, date = ?1 FROM reminders
             WHERE (action IN ('sent', 'called') AND (kind = 'dues' OR date = ?1)) OR (action = 'skipped' AND kind = 'dues' AND skip_until > ?1)",
        )?;
        let mut rows = st.query([fmt_date(now)])?;
        while let Some(r) = rows.next()? {
            let (dues, skipped, day, on_today): (bool, bool, String, bool) = (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?);
            let a = asked.entry(r.get(0)?).or_default();
            if skipped {
                a.put_off = true;
                continue;
            }
            a.today |= on_today;
            if dues {
                a.days.insert(day);
            }
        }
        let mut who = c.prepare_cached("SELECT name, length(COALESCE(phone, '')) = 10, no_messages FROM customers WHERE id = ?1")?;
        owing(c, of)?
            .into_iter()
            .map(|(id, unpaid)| {
                let since = parse_date(&unpaid[0].date)?;
                let days = (now - since).whole_days();
                let (name, has_mobile, no_messages) = who.query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                let late = days >= rule.dues_after;
                // A reminder about bills paid since is not about these.
                let none = Asked::default();
                let a = asked.get(&id).unwrap_or(&none);
                let times = a.days.range(unpaid[0].date.clone()..);
                let reminded = times.clone().next_back().map(|d| parse_date(d)).transpose()?;
                let again = reminded.is_none_or(|d| (now - d).whole_days() >= rule.dues_every);
                let remind = late && again && !a.today && !a.put_off && (times.count() as i64) < rule.dues_max;
                Ok(Owing { customer_id: id, name, amount: Paise(unpaid.iter().map(|u| u.left).sum()), since, days, late, remind, reminded, has_mobile, no_messages })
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
