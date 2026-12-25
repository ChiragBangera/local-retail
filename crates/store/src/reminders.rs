//! Reminders (Customers PRD §5): the app works out who to remind today about dues,
//! stitching, birthdays, and offers, and fills in the message. A person sends it from the
//! shop's own WhatsApp or calls, then records Sent, Called, or Skip. Nothing is sent by the
//! app itself.

use retail_domain::Paise;
use rusqlite::{OptionalExtension, Transaction, params};
use time::{Date, Duration};

use crate::clock::{display_date, fmt_date, now_string, parse_date, today};
use crate::customers::{next_occurrence, short_date};
use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

/// Reminder kinds, most urgent first.
pub const KINDS: [&str; 7] = ["dues", "ready", "uncollected", "tomorrow", "birthday", "anniversary", "offer"];

/// Kinds that need the customer's agreement to receive offers, and are the owner's to send.
pub fn needs_consent(kind: &str) -> bool {
    matches!(kind, "birthday" | "anniversary" | "offer")
}

/// The kind in words, as in "WhatsApp sent: dues reminder".
pub fn kind_name(kind: &str) -> &'static str {
    match kind {
        "dues" => "dues reminder",
        "ready" => "stitching ready",
        "uncollected" => "stitching not collected",
        "tomorrow" => "stitching trial or delivery tomorrow",
        "birthday" => "birthday wishes",
        "anniversary" => "anniversary wishes",
        "offer" => "offer",
        _ => "reminder",
    }
}

/// The heading a kind's reminders sit under.
pub fn kind_title(kind: &str) -> &'static str {
    match kind {
        "dues" => "Dues",
        "ready" => "Stitching ready",
        "uncollected" => "Stitching not collected",
        "tomorrow" => "Trial or delivery tomorrow",
        "birthday" => "Birthdays",
        "anniversary" => "Anniversaries",
        "offer" => "Offers",
        _ => "Reminders",
    }
}

/// When reminders show (Customers PRD §5.1), set by the owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReminderDays {
    /// Days after the oldest unpaid bill before the first dues reminder.
    pub dues_after: i64,
    /// Days between dues reminders.
    pub dues_every: i64,
    /// Dues reminders at most, for the same unpaid bills.
    pub dues_max: i64,
    /// Days after a stitching order is ready before "not collected".
    pub uncollected_after: i64,
}

impl Default for ReminderDays {
    fn default() -> Self {
        ReminderDays { dues_after: 15, dues_every: 15, dues_max: 3, uncollected_after: 7 }
    }
}

/// Whether a message carries the shop's UPI ID (`{upi_id}`, or the older `{pay_link}`).
pub fn has_upi_field(text: &str) -> bool {
    text.contains("{upi_id}") || text.contains("{pay_link}")
}

/// The message a kind starts with in English. Kannada and Hindi start from the same text
/// until the owner writes them (they need a native speaker's review, PRD §28).
pub fn default_message(kind: &str) -> &'static str {
    match kind {
        "dues" => "Namaste {name}, a gentle reminder from {shop}: {amount} is pending from your bill {bill}. You can pay by UPI to {upi_id}. Thank you.",
        "ready" => "Namaste {name}, your stitching order {order} is ready at {shop}. Balance to pay: {amount}. Please collect it when convenient. Thank you.",
        "uncollected" => "Namaste {name}, your stitching order {order} has been ready at {shop} since {date}. Balance to pay: {amount}. Please collect it when you can. Thank you.",
        "tomorrow" => "Namaste {name}, a reminder from {shop}: your stitching order {order} is due for {what} on {date}. Thank you.",
        "birthday" => "Happy birthday, {name}! Warm wishes from all of us at {shop}.",
        "anniversary" => "Happy anniversary, {name}! Warm wishes from all of us at {shop}.",
        _ => "Namaste {name}, {shop} has something new for you. Thank you.",
    }
}

/// The values a message is filled with. Empty ones drop the sentence they are in, so a
/// dues message without a UPI ID simply leaves out the UPI sentence.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MessageFields {
    pub name: String,
    pub shop: String,
    pub amount: String,
    pub bill: String,
    pub order: String,
    pub date: String,
    pub what: String,
    /// The shop's UPI ID as text, like demosilks@sbi. A raw `upi://pay` link looks like
    /// gibberish in WhatsApp and most phones cannot tap it, so messages carry the ID.
    pub upi_id: String,
}

/// Fills `{name}`, `{shop}`, `{amount}`, `{bill}`, `{order}`, `{date}`, `{what}`, and
/// `{upi_id}` (`{pay_link}`, from messages saved before 2026-11-23, gets the UPI ID too).
/// A sentence whose field is empty is left out.
pub fn fill_message(template: &str, f: &MessageFields) -> String {
    let fields = [
        ("{name}", &f.name),
        ("{shop}", &f.shop),
        ("{amount}", &f.amount),
        ("{bill}", &f.bill),
        ("{order}", &f.order),
        ("{date}", &f.date),
        ("{what}", &f.what),
        ("{upi_id}", &f.upi_id),
        ("{pay_link}", &f.upi_id),
    ];
    // Split into sentences after ". ", "! ", "? ", or Hindi's "। ", keeping the ending.
    let mut sentences = Vec::new();
    let mut start = 0;
    for (i, end) in template.char_indices().filter(|(_, c)| matches!(c, '.' | '!' | '?' | '।')) {
        let next = i + end.len_utf8();
        if template[next..].starts_with(' ') {
            sentences.push(&template[start..next]);
            start = next + 1;
        }
    }
    if start < template.len() {
        sentences.push(&template[start..]);
    }
    let kept: Vec<String> = sentences
        .into_iter()
        .filter(|s| !fields.iter().any(|(k, v)| s.contains(k) && v.trim().is_empty()))
        .map(|s| {
            let mut out = s.to_string();
            for (k, v) in &fields {
                out = out.replace(k, v.trim());
            }
            out
        })
        .collect();
    kept.join(" ").trim().to_string()
}

/// A dues message. It names a bill only when all the money is on that one; `bill` is empty
/// for several bills or old dues, and the words then ask for the whole amount.
pub(crate) fn dues_words(template: &str, f: &MessageFields) -> String {
    if !f.bill.is_empty() {
        return fill_message(template, f);
    }
    let plain = |t: &str| fill_message(&t.replace(" from your bill {bill}", ""), f);
    let words = plain(template);
    // The owner's own words asked for the money in the sentence about the bill: without that
    // sentence nobody would know what to pay.
    let asks = template.contains("{amount}") || template.contains("{bill}");
    if words.is_empty() || (asks && !words.contains(&f.amount)) { plain(default_message("dues")) } else { words }
}

/// One customer to remind today.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reminder {
    pub customer_id: i64,
    pub name: String,
    pub phone: String,
    pub language: String,
    pub kind: String,
    /// The stitching order or offer list it is about, or 0.
    pub ref_id: i64,
    /// Why, in words: "Owes ₹2,450.00, oldest bill 03 Oct 2026, reminded once on 18 Oct".
    pub reason: String,
    /// Other reminders due for the same customer today, which wait for another day.
    pub also: Vec<String>,
    /// The money it is about (dues owed, or the balance on a stitching order).
    pub amount: Paise,
    /// Has a mobile number and has not asked for no messages; otherwise call only.
    pub can_message: bool,
    pub fields: MessageFields,
    pub message: String,
}

fn setting_i64(store: &Store, key: &str, default: i64) -> i64 {
    store.setting(key).ok().flatten().and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// The name a message greets a customer by.
fn first_name(name: &str) -> String {
    name.split_whitespace().next().unwrap_or(name).to_string()
}

impl Store {
    /// What a dues message to this customer says, from what is left on each of their charges.
    pub(crate) fn dues_fields(&self, customer_id: i64, name: &str, shop: &str, unpaid: &[crate::dues::Charge]) -> StoreResult<MessageFields> {
        let owed = Paise(unpaid.iter().map(|u| u.left).sum());
        Ok(MessageFields {
            name: first_name(name),
            shop: shop.to_string(),
            amount: owed.format_inr(),
            bill: if let [one] = unpaid { one.number.clone() } else { String::new() },
            upi_id: self.upi_request_for(None, owed, &format!("Dues at {shop}"), &format!("DUES{customer_id}"))?.map(|r| r.upi_id).unwrap_or_default(),
            ..Default::default()
        })
    }

    pub fn reminder_days(&self) -> ReminderDays {
        let d = ReminderDays::default();
        ReminderDays {
            dues_after: setting_i64(self, "reminders.dues_after", d.dues_after),
            dues_every: setting_i64(self, "reminders.dues_every", d.dues_every),
            dues_max: setting_i64(self, "reminders.dues_max", d.dues_max),
            uncollected_after: setting_i64(self, "reminders.uncollected_after", d.uncollected_after),
        }
    }

    pub fn set_reminder_days(&mut self, owner: &User, d: ReminderDays) -> StoreResult<()> {
        require_owner(owner)?;
        if !(1..=365).contains(&d.dues_after) || !(1..=365).contains(&d.dues_every) || !(1..=20).contains(&d.dues_max) || !(1..=365).contains(&d.uncollected_after) {
            return invalid("Days are 1 to 365, and dues reminders at most 1 to 20 times");
        }
        for (k, v) in [("reminders.dues_after", d.dues_after), ("reminders.dues_every", d.dues_every), ("reminders.dues_max", d.dues_max), ("reminders.uncollected_after", d.uncollected_after)] {
            self.set_setting(k, &v.to_string())?;
        }
        self.tx(|tx| audit(tx, Some(owner.id), "reminders.days", "settings", None, &format!("{d:?}")))
    }

    /// The message for a kind in a language: the owner's own, else the English default.
    pub fn reminder_message(&self, kind: &str, language: &str) -> String {
        self.setting(&format!("reminders.msg.{kind}.{language}"))
            .ok()
            .flatten()
            .or_else(|| self.setting(&format!("reminders.msg.{kind}.en")).ok().flatten())
            .unwrap_or_else(|| default_message(kind).to_string())
    }

    /// Whether the owner has written this kind's message in this language.
    pub fn reminder_message_written(&self, kind: &str, language: &str) -> bool {
        self.setting(&format!("reminders.msg.{kind}.{language}")).ok().flatten().is_some()
    }

    /// Saves the owner's message for a kind in a language; empty goes back to the default.
    pub fn set_reminder_message(&mut self, owner: &User, kind: &str, language: &str, text: &str) -> StoreResult<()> {
        require_owner(owner)?;
        if !KINDS.contains(&kind) || kind == "offer" {
            return invalid("Unknown reminder");
        }
        let key = format!("reminders.msg.{kind}.{language}");
        if text.trim().is_empty() {
            self.conn().execute("DELETE FROM settings WHERE key = ?1", [&key])?;
        } else {
            if has_upi_field(text) && kind != "dues" {
                return invalid("Only the dues message can carry the UPI ID");
            }
            self.set_setting(&key, text.trim())?;
        }
        self.tx(|tx| audit(tx, Some(owner.id), "reminders.message", "settings", None, &format!("{kind} {language}")))
    }

    /// Who to remind today, one row per customer (the most urgent kind; the rest wait for
    /// another day), most urgent kind first. Cashiers get dues and stitching only; birthdays,
    /// anniversaries, and offers are the owner's and only for customers who agreed to offers.
    /// Customers already reminded or called today are not listed again.
    pub fn reminders_today(&self, user: &User) -> StoreResult<Vec<Reminder>> {
        let c = self.conn();
        let t = today();
        let td = fmt_date(t);
        let days = self.reminder_days();
        let shop = self.company().map(|x| x.name).unwrap_or_default();
        let done_today: std::collections::HashSet<i64> =
            c.prepare("SELECT DISTINCT customer_id FROM reminders WHERE date = ?1 AND action IN ('sent', 'called')")?.query_map([&td], |r| r.get(0))?.collect::<Result<_, _>>()?;
        let skipped = |cid: i64, kind: &str, rid: i64| -> StoreResult<bool> {
            Ok(c.query_row(
                "SELECT EXISTS(SELECT 1 FROM reminders WHERE customer_id = ?1 AND kind = ?2 AND ref = ?3 AND action = 'skipped' AND skip_until > ?4)",
                params![cid, kind, rid, td],
                |r| r.get(0),
            )?)
        };
        // Who can have a reminder of each kind, found once instead of customer by customer
        // (2026-11-28: with 800 customers this took 38 ms on every Home, most owing nothing):
        // dues need a bill or old dues with money left, stitching an open order, an offer a list.
        let ids = |sql: &str| -> StoreResult<std::collections::HashSet<i64>> { Ok(c.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?) };
        let owing = crate::dues::owing(c, crate::dues::Of::Everyone)?;
        let stitching = ids("SELECT DISTINCT customer_id FROM tailoring_orders WHERE customer_id IS NOT NULL AND own_use = 0 AND status NOT IN ('delivered', 'cancelled')")?;
        let on_lists = ids("SELECT DISTINCT customer_id FROM offer_list_customers")?;
        let mut all: Vec<Reminder> = Vec::new();
        let people: Vec<(i64, String, String, String, String, bool, String, String)> = c
            .prepare("SELECT id, name, COALESCE(phone, ''), language, offers, no_messages, birthday, anniversary FROM customers WHERE removed_at IS NULL")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))?
            .collect::<Result<_, _>>()?;
        let base = |cid: i64, name: &str, phone: &str, lang: &str, no_msg: bool, kind: &str, rid: i64| Reminder {
            customer_id: cid,
            name: name.to_string(),
            phone: phone.to_string(),
            language: lang.to_string(),
            kind: kind.to_string(),
            ref_id: rid,
            can_message: phone.len() == 10 && !no_msg,
            fields: MessageFields { name: first_name(name), shop: shop.clone(), ..Default::default() },
            ..Default::default()
        };
        for (cid, name, phone, lang, offers, no_msg, birthday, anniversary) in &people {
            if done_today.contains(cid) {
                continue;
            }
            // Dues.
            if let Some(unpaid) = owing.get(cid) {
                let oldest = &unpaid[0].date;
                let owed = Paise(unpaid.iter().map(|u| u.left).sum());
                let since = parse_date(oldest)?;
                if (t - since).whole_days() >= days.dues_after && !skipped(*cid, "dues", 0)? {
                    let (count, last): (i64, Option<String>) = c.query_row(
                        "SELECT COUNT(*), MAX(date) FROM reminders WHERE customer_id = ?1 AND kind = 'dues' AND action IN ('sent', 'called') AND date >= ?2",
                        params![cid, oldest],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                    let due_again = match last.as_deref().map(parse_date).transpose()? {
                        Some(l) => (t - l).whole_days() >= days.dues_every,
                        None => true,
                    };
                    if count < days.dues_max && due_again {
                        let mut r = base(*cid, name, phone, lang, *no_msg, "dues", 0);
                        let reminded = match (count, last.as_deref().and_then(|l| parse_date(l).ok())) {
                            (0, _) | (_, None) => String::new(),
                            (1, Some(l)) => format!(", reminded once on {}", display_date(l)),
                            (n, Some(l)) => format!(", reminded {n} times, last on {}", display_date(l)),
                        };
                        r.reason = format!("Owes {}, oldest bill {}{reminded}", owed.format_inr(), display_date(since));
                        r.amount = owed;
                        r.fields = self.dues_fields(*cid, name, &shop, unpaid)?;
                        all.push(r);
                    }
                }
            }
            // Stitching.
            let orders: Vec<(i64, String, String, String, Option<String>, i64, i64, String)> = if !stitching.contains(cid) {
                Vec::new()
            } else {
                c.prepare_cached(
                    "SELECT o.id, o.number, o.status, o.due_on, o.trial_on, o.total, o.advance,
                            COALESCE((SELECT MAX(at) FROM tailoring_events e WHERE e.order_id = o.id AND e.status = 'ready'), '')
                     FROM tailoring_orders o WHERE o.customer_id = ?1 AND o.own_use = 0 AND o.status NOT IN ('delivered', 'cancelled')",
                )?
                .query_map([cid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))?
                .collect::<Result<_, _>>()?
            };
            for (oid, number, status, due, trial, total, advance, ready_at) in orders {
                let balance = Paise(total - advance).max(Paise::ZERO);
                let mut r = base(*cid, name, phone, lang, *no_msg, "", oid);
                r.fields.order = number.clone();
                r.amount = balance;
                r.fields.amount = if balance.0 > 0 { balance.format_inr() } else { String::new() };
                if status == "ready" {
                    let ready = ready_at.get(..10).and_then(|d| parse_date(d).ok()).unwrap_or(t);
                    let late = (t - ready).whole_days() >= days.uncollected_after;
                    let kind = if late { "uncollected" } else { "ready" };
                    let recent: bool = c.query_row(
                        "SELECT EXISTS(SELECT 1 FROM reminders WHERE customer_id = ?1 AND kind = ?2 AND ref = ?3 AND action IN ('sent', 'called') AND date > ?4)",
                        params![cid, kind, oid, if late { fmt_date(t - Duration::days(days.uncollected_after)) } else { String::new() }],
                        |r| r.get(0),
                    )?;
                    if recent || skipped(*cid, kind, oid)? {
                        continue;
                    }
                    r.kind = kind.into();
                    r.fields.date = display_date(ready);
                    let left = if balance.0 > 0 { format!(", {} to pay", balance.format_inr()) } else { String::new() };
                    r.reason = if late { format!("{number} ready since {}, not collected{left}", short_date(ready)) } else { format!("{number} ready since {}{left}", short_date(ready)) };
                    all.push(r);
                } else {
                    let tomorrow = t + Duration::days(1);
                    let what = if trial.as_deref().and_then(|d| parse_date(d).ok()) == Some(tomorrow) {
                        "trial"
                    } else if parse_date(&due).ok() == Some(tomorrow) {
                        "delivery"
                    } else {
                        continue;
                    };
                    if skipped(*cid, "tomorrow", oid)? {
                        continue;
                    }
                    r.kind = "tomorrow".into();
                    r.fields.date = short_date(tomorrow);
                    r.fields.what = what.into();
                    r.fields.amount = String::new();
                    r.reason = format!("{number}: {what} tomorrow, {}", short_date(tomorrow));
                    all.push(r);
                }
            }
            // Birthdays, anniversaries, and offers: the owner's, with consent only.
            if !user.is_owner() || offers != "yes" || *no_msg {
                continue;
            }
            for (kind, stored) in [("birthday", birthday), ("anniversary", anniversary)] {
                if next_occurrence(stored, t) != Some(t) || skipped(*cid, kind, 0)? {
                    continue;
                }
                let this_year: bool = c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM reminders WHERE customer_id = ?1 AND kind = ?2 AND action IN ('sent', 'called') AND date > ?3)",
                    params![cid, kind, fmt_date(t - Duration::days(300))],
                    |r| r.get(0),
                )?;
                if this_year {
                    continue;
                }
                let mut r = base(*cid, name, phone, lang, *no_msg, kind, 0);
                r.reason = format!("{} today", if kind == "birthday" { "Birthday" } else { "Anniversary" });
                all.push(r);
            }
            let lists: Vec<(i64, String, String)> = if !on_lists.contains(cid) {
                Vec::new()
            } else {
                c.prepare_cached(
                    "SELECT l.id, l.name, l.message FROM offer_lists l JOIN offer_list_customers m ON m.list_id = l.id
                     WHERE m.customer_id = ?1 AND NOT EXISTS (SELECT 1 FROM reminders r WHERE r.customer_id = m.customer_id AND r.kind = 'offer' AND r.ref = l.id AND r.action IN ('sent', 'called'))
                     ORDER BY l.id",
                )?
                .query_map([cid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<_, _>>()?
            };
            for (lid, lname, message) in lists {
                if skipped(*cid, "offer", lid)? {
                    continue;
                }
                let mut r = base(*cid, name, phone, lang, *no_msg, "offer", lid);
                r.reason = format!("On the list {lname}");
                r.message = message;
                all.push(r);
            }
        }
        // One reminder per customer a day: the most urgent kind; the rest are named.
        let rank = |k: &str| KINDS.iter().position(|x| *x == k).unwrap_or(KINDS.len());
        all.sort_by(|a, b| rank(&a.kind).cmp(&rank(&b.kind)).then(b.amount.cmp(&a.amount)).then(a.name.cmp(&b.name)));
        let mut out: Vec<Reminder> = Vec::new();
        let mut first_of: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
        for r in all {
            match first_of.get(&r.customer_id) {
                Some(&i) => out[i].also.push(match r.kind.as_str() {
                    "offer" => r.reason.clone(),
                    _ => format!("{}: {}", kind_title(&r.kind), r.reason),
                }),
                None => {
                    first_of.insert(r.customer_id, out.len());
                    out.push(r);
                }
            }
        }
        for r in &mut out {
            let template = if r.kind == "offer" { r.message.clone() } else { self.reminder_message(&r.kind, &r.language) };
            r.message = if r.kind == "dues" { dues_words(&template, &r.fields) } else { fill_message(&template, &r.fields) };
        }
        Ok(out)
    }

    /// Records that a reminder was sent on WhatsApp ("sent") or that the customer was
    /// called ("called"), today, by `user`, with an optional note ("Will pay Saturday").
    pub fn record_reminder(&mut self, user: &User, customer_id: i64, kind: &str, ref_id: i64, action: &str, note: &str, amount: Paise) -> StoreResult<()> {
        self.tx(|tx| record(tx, user, customer_id, kind, ref_id, action, note, amount))
    }

    /// Hides a reminder until `until` (not shown before that day), with an optional reason.
    pub fn skip_reminder(&mut self, user: &User, customer_id: i64, kind: &str, ref_id: i64, until: Date, reason: &str) -> StoreResult<()> {
        if !KINDS.contains(&kind) {
            return invalid("Unknown reminder");
        }
        if until <= today() {
            return invalid("Choose a day after today");
        }
        self.tx(|tx| {
            tx.execute(
                "INSERT INTO reminders(customer_id, kind, ref, action, date, skip_until, note, created_at, created_by) VALUES (?1, ?2, ?3, 'skipped', ?4, ?5, ?6, ?7, ?8)",
                params![customer_id, kind, ref_id, fmt_date(today()), fmt_date(until), reason.trim(), now_string(), user.id],
            )?;
            audit(tx, Some(user.id), "reminder.skip", "customer", Some(customer_id), &format!("{} until {}", kind_name(kind), fmt_date(until)))
        })
    }
}

/// [`Store::record_reminder`] inside a transaction. A dues message is kept once a day: a retry,
/// or the phone and the computer both saying Sent, is one reminder; a new note goes on it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn record(tx: &Transaction, user: &User, customer_id: i64, kind: &str, ref_id: i64, action: &str, note: &str, amount: Paise) -> StoreResult<()> {
    if !KINDS.contains(&kind) {
        return invalid("Unknown reminder");
    }
    if !matches!(action, "sent" | "called") {
        return invalid("Unknown action");
    }
    if needs_consent(kind) && !user.is_owner() {
        return Err(StoreError::NeedsApproval("birthday wishes and offers are the owner's to send".into()));
    }
    let (phone, no_msg, offers): (String, bool, String) =
        tx.query_row("SELECT COALESCE(phone, ''), no_messages, offers FROM customers WHERE id = ?1 AND removed_at IS NULL", [customer_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?.ok_or_else(|| StoreError::NotFound("Customer".into()))?;
    if action == "sent" && (no_msg || phone.len() != 10) {
        return invalid(if no_msg { "This customer asked for no messages. Call instead" } else { "This customer has no mobile number" });
    }
    if needs_consent(kind) && action == "sent" && offers != "yes" {
        return invalid("This customer has not agreed to offers and wishes");
    }
    let day = fmt_date(today());
    if kind == "dues" && action == "sent" {
        let already: Option<(i64, String)> = tx
            .query_row("SELECT id, note FROM reminders WHERE customer_id = ?1 AND kind = 'dues' AND action = 'sent' AND date = ?2", params![customer_id, day], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        if let Some((id, kept)) = already {
            let note = note.trim();
            if !note.is_empty() && !kept.contains(note) {
                let both = if kept.is_empty() { note.to_string() } else { format!("{kept}; {note}") };
                tx.execute("UPDATE reminders SET note = ?1 WHERE id = ?2", params![both, id])?;
            }
            return Ok(());
        }
    }
    tx.execute(
        "INSERT INTO reminders(customer_id, kind, ref, action, date, note, amount, created_at, created_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![customer_id, kind, ref_id, action, day, note.trim(), amount.0, now_string(), user.id],
    )?;
    audit(tx, Some(user.id), &format!("reminder.{action}"), "customer", Some(customer_id), &format!("{} {}", kind_name(kind), note.trim()).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_fill_and_drop_empty_sentences() {
        let f = MessageFields { name: "Asha".into(), shop: "Demo Silks".into(), amount: "₹2,450.00".into(), bill: "INV/2026-27/0007".into(), upi_id: "x@sbi".into(), ..Default::default() };
        assert_eq!(
            fill_message(default_message("dues"), &f),
            "Namaste Asha, a gentle reminder from Demo Silks: ₹2,450.00 is pending from your bill INV/2026-27/0007. You can pay by UPI to x@sbi. Thank you."
        );
        let no_link = MessageFields { upi_id: String::new(), ..f.clone() };
        assert_eq!(fill_message("Pay here: {pay_link}. Thanks.", &f), "Pay here: x@sbi. Thanks.", "messages saved with the old field");
        assert_eq!(fill_message(default_message("dues"), &no_link), "Namaste Asha, a gentle reminder from Demo Silks: ₹2,450.00 is pending from your bill INV/2026-27/0007. Thank you.");
        let ready = MessageFields { order: "TO/2026-27/0003".into(), amount: String::new(), ..f };
        assert_eq!(fill_message(default_message("ready"), &ready), "Namaste Asha, your stitching order TO/2026-27/0003 is ready at Demo Silks. Please collect it when convenient. Thank you.");
        assert_eq!(fill_message("Hello {name}!", &MessageFields::default()), "");
    }
}
