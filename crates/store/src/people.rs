//! People who use the app, 4a (Users and Access PRD §8, §10; built 2026-11-21): PINs that are
//! each person's own and not easy to guess, a temporary PIN from the owner replaced at the
//! next sign-in, changing one's own PIN, the owner resetting a forgotten one, switching a
//! person off (never deleting them), and sign-ins and wrong PINs in the activity log.
//!
//! PINs set from here are 4 to 6 digits (older ones up to 8 keep working). Refused as too easy:
//! one digit repeated (1111), a straight run either way (1234, 9876), and the last four
//! digits of the shop's phone number.

use rusqlite::{OptionalExtension, params};

use crate::clock::now_string;
use crate::posting::audit;
use crate::setup::{User, hash_pin, require_owner, verify_pin};
use crate::{Store, StoreError, StoreResult, invalid};

const UPDATE_FROM: &str = "updates.pending_from";
const UPDATE_TO: &str = "updates.pending_to";
const UPDATE_NOTES: &str = "updates.pending_notes";

/// What became of an update the owner began, seen on the next start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateResult {
    pub from: String,
    pub to: String,
    /// What is new in it, as published.
    pub notes: String,
    /// The app now running is that version (or newer); false when the install did not finish.
    pub installed: bool,
}

/// `running` is `wanted` or newer, comparing dotted numbers ("1.0.14" is newer than "1.0.9").
pub fn version_at_least(running: &str, wanted: &str) -> bool {
    let parts = |v: &str| v.trim().trim_start_matches('v').split(['.', '-', '+']).take(3).map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    parts(running) >= parts(wanted)
}

/// A person as the owner manages them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub user: User,
    pub active: bool,
    /// "2026-11-21T10:15:00…", or None before the first sign-in.
    pub last_sign_in: Option<String>,
    /// Signing in with a temporary PIN from the owner; they choose their own next.
    pub must_change_pin: bool,
}

/// After how many minutes without use the app locks itself (Users and Access PRD §8, §15 Q4):
/// the owner's session (and the accountant's, which reads the same numbers) and counter staff.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockTimes {
    pub owner: u32,
    pub counter: u32,
}

impl Default for LockTimes {
    fn default() -> Self {
        LockTimes { owner: 5, counter: 30 }
    }
}

impl LockTimes {
    /// The minutes the owner may choose from.
    pub const CHOICES: [u32; 7] = [2, 5, 10, 15, 30, 45, 60];

    /// The minutes for `user`'s session.
    pub fn for_user(&self, user: &User) -> u32 {
        if user.is_owner() || user.is_accountant() { self.owner } else { self.counter }
    }
}

/// What the owner lets an employee do beyond billing (Users and Access PRD §6). The owner has
/// everything; the accountant changes nothing whatever this says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Allowances {
    /// Line and bill discounts up to this share without the owner (basis points; 0: every
    /// discount needs the owner). Never below the safe price either way.
    pub discount_bps: i64,
    /// Take a payment against a customer's dues at the counter.
    pub collect_dues: bool,
    /// Book stitching orders, take advances, mark ready, and hand over.
    pub stitching: bool,
    /// Add a product from an unknown barcode, without its cost.
    pub add_products: bool,
    /// Print price tags for items in stock.
    pub print_tags: bool,
    /// See everyone's bills today, not only their own.
    pub all_bills_today: bool,
    /// See the count and total of their own bills today on Home.
    pub own_total: bool,
    /// Count the drawer at day end without seeing what the app expects (a blind count).
    pub count_drawer: bool,
    /// Small expenses paid from the drawer, up to this much a day (zero: none).
    pub expense_limit: retail_domain::Paise,
}

/// One thing an allowance opens, checked by the commands that do it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Allow {
    CollectDues,
    Stitching,
    AddProducts,
    PrintTags,
    AllBillsToday,
    OwnTotal,
    CountDrawer,
    SmallExpenses,
}

impl Allow {
    /// What it opens, for a refusal ("Ask the owner: … is not switched on for you").
    pub fn words(self) -> &'static str {
        match self {
            Allow::CollectDues => "collecting dues",
            Allow::Stitching => "stitching orders",
            Allow::AddProducts => "adding products",
            Allow::PrintTags => "printing price tags",
            Allow::AllBillsToday => "everyone's bills today",
            Allow::OwnTotal => "their own sales total",
            Allow::CountDrawer => "counting the drawer",
            Allow::SmallExpenses => "small expenses from the drawer",
        }
    }
}

impl Allowances {
    /// Counter staff: no discount without the owner, collect dues, see their own sales total.
    pub const COUNTER_STAFF: Allowances = Allowances {
        discount_bps: 0,
        collect_dues: true,
        stitching: false,
        add_products: false,
        print_tags: false,
        all_bills_today: false,
        own_total: true,
        count_drawer: false,
        expense_limit: retail_domain::Paise::ZERO,
    };
    /// Senior staff: up to 5% off, and every counter allowance but small expenses.
    pub const SENIOR_STAFF: Allowances = Allowances {
        discount_bps: 500,
        collect_dues: true,
        stitching: true,
        add_products: true,
        print_tags: true,
        all_bills_today: true,
        own_total: true,
        count_drawer: true,
        expense_limit: retail_domain::Paise::ZERO,
    };
    /// The owner: everything (their expenses go through Money, without a daily limit).
    pub const ALL: Allowances = Allowances { discount_bps: 10_000, expense_limit: retail_domain::Paise(i64::MAX / 4), ..Allowances::SENIOR_STAFF };
    /// The discount shares the owner may choose from.
    pub const DISCOUNT_CHOICES: [i64; 6] = [0, 200, 500, 1_000, 1_500, 2_000];

    /// "Counter staff", "Senior staff", or "Own choice".
    pub fn preset_name(&self) -> &'static str {
        if *self == Allowances::COUNTER_STAFF {
            "Counter staff"
        } else if *self == Allowances::SENIOR_STAFF {
            "Senior staff"
        } else {
            "Own choice"
        }
    }

    pub fn has(&self, a: Allow) -> bool {
        match a {
            Allow::CollectDues => self.collect_dues,
            Allow::Stitching => self.stitching,
            Allow::AddProducts => self.add_products,
            Allow::PrintTags => self.print_tags,
            Allow::AllBillsToday => self.all_bills_today,
            Allow::OwnTotal => self.own_total,
            Allow::CountDrawer => self.count_drawer,
            Allow::SmallExpenses => self.expense_limit.0 > 0,
        }
    }

    /// For the activity log: "discount 5%, dues, stitching, …".
    pub fn summary(&self) -> String {
        let mut parts = vec![format!("discount {}%", share_words(self.discount_bps))];
        for a in [Allow::CollectDues, Allow::Stitching, Allow::AddProducts, Allow::PrintTags, Allow::AllBillsToday, Allow::OwnTotal, Allow::CountDrawer] {
            if self.has(a) {
                parts.push(a.words().to_string());
            }
        }
        if self.expense_limit.0 > 0 {
            parts.push(format!("small expenses up to {} a day", self.expense_limit.format_inr()));
        }
        parts.join(", ")
    }
}

/// A share in basis points as words: 500 → "5", 1250 → "12.5".
pub fn share_words(bps: i64) -> String {
    if bps % 100 == 0 { (bps / 100).to_string() } else { format!("{}", bps as f64 / 100.0) }
}

/// A person's allowances: everything for the owner, their own row or the Counter staff starting
/// point for an employee.
pub(crate) fn allowances_of(conn: &rusqlite::Connection, user: &User) -> StoreResult<Allowances> {
    if user.is_owner() {
        return Ok(Allowances::ALL);
    }
    Ok(conn
        .query_row(
            "SELECT discount_bps, collect_dues, stitching, add_products, print_tags, all_bills_today, own_total, count_drawer, expense_limit FROM user_allowances WHERE user_id = ?1",
            [user.id],
            |r| {
                Ok(Allowances {
                    discount_bps: r.get(0)?,
                    collect_dues: r.get(1)?,
                    stitching: r.get(2)?,
                    add_products: r.get(3)?,
                    print_tags: r.get(4)?,
                    all_bills_today: r.get(5)?,
                    own_total: r.get(6)?,
                    count_drawer: r.get(7)?,
                    expense_limit: retail_domain::Paise(r.get(8)?),
                })
            },
        )
        .optional()?
        .unwrap_or(Allowances::COUNTER_STAFF))
}

/// Refuses `user` work their allowances do not open.
pub(crate) fn require_allowed(conn: &rusqlite::Connection, user: &User, a: Allow) -> StoreResult<()> {
    if allowances_of(conn, user)?.has(a) {
        return Ok(());
    }
    Err(StoreError::NeedsApproval(format!("{} is not switched on for {}; the owner can switch it on in Settings", capitalise(a.words()), user.name)))
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

const LOCK_OWNER: &str = "lock.owner_minutes";
const LOCK_COUNTER: &str = "lock.counter_minutes";

/// Why a PIN is too easy to guess, or None.
pub fn weak_pin(pin: &str, shop_phone: &str) -> Option<&'static str> {
    let d: Vec<u8> = pin.bytes().collect();
    if d.windows(2).all(|w| w[0] == w[1]) {
        return Some("one digit repeated is easy to guess");
    }
    if d.windows(2).all(|w| w[1] == w[0] + 1) || d.windows(2).all(|w| w[0] == w[1] + 1) {
        return Some("digits in a row are easy to guess");
    }
    let phone: String = shop_phone.chars().filter(|c| c.is_ascii_digit()).collect();
    if phone.len() >= 4 && pin == &phone[phone.len() - 4..] {
        return Some("the end of the shop's phone number is easy to guess");
    }
    None
}

impl Store {
    /// Checks a PIN being set for `for_user` (None for a new person): 4 to 6 digits, not too
    /// easy, and nobody else's.
    /// A new PIN's own rules. Nothing about other people's PINs: they may be the same, and
    /// saying so would tell the person choosing someone else's PIN (Users and Access PRD §8a).
    pub(crate) fn check_new_pin(&self, pin: &str) -> StoreResult<()> {
        if !(4..=6).contains(&pin.len()) || !pin.chars().all(|c| c.is_ascii_digit()) {
            return invalid("A PIN is 4 to 6 digits");
        }
        let phone: String = self.conn().query_row("SELECT phone FROM company WHERE id = 1", [], |r| r.get(0)).optional()?.unwrap_or_default();
        if let Some(why) = weak_pin(pin, &phone) {
            return invalid(format!("Choose another PIN: {why}"));
        }
        Ok(())
    }

    /// What `user` may do beyond billing.
    pub fn allowances(&self, user: &User) -> StoreResult<Allowances> {
        allowances_of(self.conn(), user)
    }

    /// Whether `user` may do `a`.
    pub fn allowed(&self, user: &User, a: Allow) -> bool {
        allowances_of(self.conn(), user).is_ok_and(|x| x.has(a))
    }

    /// Sets an employee's allowances (owner only), in the activity log; applies from their
    /// next action.
    pub fn set_allowances(&mut self, owner: &User, user_id: i64, a: Allowances) -> StoreResult<()> {
        require_owner(owner)?;
        if !(0..=10_000).contains(&a.discount_bps) {
            return invalid("A discount share is 0% to 100%");
        }
        if a.expense_limit.is_negative() || a.expense_limit > retail_domain::Paise::from_rupees(10_000) {
            return invalid("Small expenses from the drawer can be up to ₹10,000 a day");
        }
        let role: String = self.conn().query_row("SELECT role FROM users WHERE id = ?1", [user_id], |r| r.get(0)).optional()?.ok_or_else(|| StoreError::NotFound("Person".into()))?;
        if role != "cashier" {
            return invalid("Allowances are for counter staff");
        }
        self.tx(|tx| {
            tx.execute(
                "INSERT INTO user_allowances(user_id, discount_bps, collect_dues, stitching, add_products, print_tags, all_bills_today, own_total, count_drawer, expense_limit)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(user_id) DO UPDATE SET discount_bps = excluded.discount_bps, collect_dues = excluded.collect_dues, stitching = excluded.stitching,
                   add_products = excluded.add_products, print_tags = excluded.print_tags, all_bills_today = excluded.all_bills_today, own_total = excluded.own_total,
                   count_drawer = excluded.count_drawer, expense_limit = excluded.expense_limit",
                params![user_id, a.discount_bps, a.collect_dues, a.stitching, a.add_products, a.print_tags, a.all_bills_today, a.own_total, a.count_drawer, a.expense_limit.0],
            )?;
            audit(tx, Some(owner.id), "user.allowances", "user", Some(user_id), &format!("{}: {}", a.preset_name(), a.summary()))
        })
    }

    /// The auto-lock times, 5 and 30 minutes until the owner changes them.
    pub fn lock_times(&self) -> StoreResult<LockTimes> {
        let get = |key: &str| -> StoreResult<Option<u32>> {
            let v: Option<String> = self.conn().query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?;
            Ok(v.and_then(|v| v.parse().ok()).filter(|m| LockTimes::CHOICES.contains(m)))
        };
        let d = LockTimes::default();
        Ok(LockTimes { owner: get(LOCK_OWNER)?.unwrap_or(d.owner), counter: get(LOCK_COUNTER)?.unwrap_or(d.counter) })
    }

    /// Whether the app looks for a new version by itself (PRD §24 Updates): on until the
    /// owner switches it off.
    pub fn update_checks_on(&self) -> bool {
        let v: Option<String> = self.conn().query_row("SELECT value FROM settings WHERE key = 'updates.auto'", [], |r| r.get(0)).optional().ok().flatten();
        v.as_deref() != Some("0")
    }

    /// Switches looking for new versions by itself on or off (owner only), in the activity log.
    pub fn set_update_checks(&mut self, owner: &User, on: bool) -> StoreResult<()> {
        require_owner(owner)?;
        self.tx(|tx| {
            tx.execute("INSERT INTO settings(key, value) VALUES ('updates.auto', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value", [if on { "1" } else { "0" }])?;
            audit(tx, Some(owner.id), "settings.update_checks", "settings", None, if on { "on" } else { "off" })
        })
    }

    /// Records that the owner started an update from one version to another (owner only), and
    /// keeps it waiting so the next start can say whether it went in
    /// ([`Store::take_update_result`]).
    pub fn record_update(&mut self, owner: &User, from: &str, to: &str, notes: &str) -> StoreResult<()> {
        require_owner(owner)?;
        self.tx(|tx| {
            for (key, value) in [(UPDATE_FROM, from), (UPDATE_TO, to), (UPDATE_NOTES, notes.trim())] {
                tx.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, value])?;
            }
            audit(tx, Some(owner.id), "app.update", "settings", None, &format!("{from} to {to}"))
        })
    }

    /// On the first start after an update was begun: whether the app now `running` is the
    /// version it went to. Asked once; the note is cleared.
    pub fn take_update_result(&mut self, running: &str) -> StoreResult<Option<UpdateResult>> {
        let Some(to) = self.setting(UPDATE_TO)? else { return Ok(None) };
        let from = self.setting(UPDATE_FROM)?.unwrap_or_default();
        let notes = self.setting(UPDATE_NOTES)?.unwrap_or_default();
        self.tx(|tx| {
            tx.execute("DELETE FROM settings WHERE key IN (?1, ?2, ?3)", params![UPDATE_FROM, UPDATE_TO, UPDATE_NOTES])?;
            Ok(())
        })?;
        let installed = version_at_least(running, &to);
        if installed {
            audit(self.conn(), None, "app.updated", "settings", None, &format!("{from} to {running}"))?;
        } else {
            audit(self.conn(), None, "app.update_not_installed", "settings", None, &format!("{from} to {to}, still {running}"))?;
        }
        Ok(Some(UpdateResult { from, to, notes, installed }))
    }

    /// Sets the auto-lock times (owner only), in the activity log.
    pub fn set_lock_times(&mut self, owner: &User, times: LockTimes) -> StoreResult<()> {
        require_owner(owner)?;
        if !LockTimes::CHOICES.contains(&times.owner) || !LockTimes::CHOICES.contains(&times.counter) {
            return invalid("Choose a time from the list");
        }
        self.tx(|tx| {
            for (key, m) in [(LOCK_OWNER, times.owner), (LOCK_COUNTER, times.counter)] {
                tx.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![key, m.to_string()])?;
            }
            audit(tx, Some(owner.id), "settings.auto_lock", "settings", None, &format!("owner {} min, counter {} min", times.owner, times.counter))
        })
    }

    /// Everyone, switched on first, then by role and name.
    pub fn people(&self) -> StoreResult<Vec<Person>> {
        let mut st = self.conn().prepare("SELECT id, name, role, active, last_sign_in, must_change_pin FROM users WHERE removed = 0 ORDER BY active DESC, role DESC, name")?;
        let rows = st.query_map([], |r| Ok(Person { user: User { id: r.get(0)?, name: r.get(1)?, role: r.get(2)? }, active: r.get(3)?, last_sign_in: r.get(4)?, must_change_pin: r.get(5)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Whether `user` signed in with a temporary PIN and must choose their own.
    pub fn must_change_pin(&self, user_id: i64) -> StoreResult<bool> {
        Ok(self.conn().query_row("SELECT must_change_pin = 1 FROM users WHERE id = ?1", [user_id], |r| r.get(0)).optional()?.unwrap_or(false))
    }

    /// Records a sign-in in the activity log and on the person (allowed in the accountant's
    /// read-only session: it records who looked).
    /// Records a sign-in; one outside the shop's hours, when the owner has set them, is marked
    /// (Users and Access PRD §15 Q8).
    pub fn note_sign_in(&self, user: &User) -> StoreResult<()> {
        let now = now_string();
        self.conn().execute("UPDATE users SET last_sign_in = ?1 WHERE id = ?2", params![now, user.id])?;
        let minute = now.get(11..13).and_then(|h| h.parse::<u32>().ok()).unwrap_or(0) * 60 + now.get(14..16).and_then(|m| m.parse::<u32>().ok()).unwrap_or(0);
        match self.shop_hours()? {
            Some(h) if !h.contains(minute) => audit(self.conn(), Some(user.id), "user.sign_in_outside_hours", "user", Some(user.id), &format!("{}, outside shop hours ({})", user.name, h.words())),
            _ => audit(self.conn(), Some(user.id), "user.sign_in", "user", Some(user.id), &user.name),
        }
    }

    /// Records a wrong PIN, or a wrong recovery code, at the sign-in screen, against the person
    /// picked: it counts toward that name's pause only.
    pub fn note_wrong_pin(&self, user_id: i64) -> StoreResult<()> {
        let name: String = self.conn().query_row("SELECT name FROM users WHERE id = ?1", [user_id], |r| r.get(0)).optional()?.unwrap_or_default();
        audit(self.conn(), None, "user.wrong_pin", "user", Some(user_id), &name)
    }

    /// Records a wrong owner's PIN typed to approve something at the counter, by `by`.
    pub fn note_wrong_owner_pin(&self, by: Option<&User>) -> StoreResult<()> {
        audit(self.conn(), by.map(|u| u.id), "user.wrong_owner_pin", "user", None, by.map(|u| u.name.as_str()).unwrap_or_default())
    }

    /// How much longer PIN entry for one person is paused, if it is (Users and Access PRD §8a;
    /// the user, 2026-12-14: counted for each person). Every fifth wrong PIN or recovery code
    /// in a row typed for that name pauses it for longer: 30 seconds, then 2, 10, and 30
    /// minutes. Only that person's own right PIN or recovery code starts the count again, so
    /// signing in as somebody else clears nothing, and other names are not held up. Kept in
    /// the activity log, so closing the app does not end a pause.
    pub fn pin_pause(&self, user_id: i64) -> StoreResult<Option<u64>> {
        let since: i64 = self.conn().query_row(
            "SELECT COALESCE(MAX(id), 0) FROM audit_events WHERE action IN ('user.sign_in', 'user.sign_in_outside_hours', 'user.recovered_pin') AND entity_id = ?1",
            [user_id],
            |r| r.get(0),
        )?;
        let (n, last): (i64, Option<String>) = self.conn().query_row(
            "SELECT COUNT(*), MAX(at) FROM audit_events WHERE action = 'user.wrong_pin' AND entity_id = ?1 AND id > ?2",
            params![user_id, since],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(pause_left(n, last))
    }

    /// The same for the owner's PIN box at the counter: wrong owner's PINs typed to approve
    /// count together, whoever typed them, until an owner's PIN is right again (an owner signs
    /// in, or approves). Signing in as an employee clears nothing.
    pub fn owner_pin_pause(&self) -> StoreResult<Option<u64>> {
        let (n, last) = self.wrong_owner_pins()?;
        Ok(pause_left(n, last))
    }

    /// Wrong owner's PINs at the counter since an owner's PIN was last right, and the time of
    /// the latest.
    fn wrong_owner_pins(&self) -> StoreResult<(i64, Option<String>)> {
        let since: i64 = self.conn().query_row(
            "SELECT COALESCE(MAX(id), 0) FROM audit_events WHERE action = 'user.owner_pin_right'
             OR (action IN ('user.sign_in', 'user.sign_in_outside_hours', 'user.recovered_pin') AND entity_id IN (SELECT id FROM users WHERE role = 'owner'))",
            [],
            |r| r.get(0),
        )?;
        Ok(self.conn().query_row("SELECT COUNT(*), MAX(at) FROM audit_events WHERE action = 'user.wrong_owner_pin' AND id > ?1", [since], |r| Ok((r.get(0)?, r.get(1)?)))?)
    }

    /// An owner's PIN was right at the counter: after wrong ones, the activity log says so,
    /// which starts the counter's count again. Nothing is written when there were none.
    pub(crate) fn note_owner_pin_right(&self, owner: &User) -> StoreResult<()> {
        if self.wrong_owner_pins()?.0 > 0 {
            audit(self.conn(), None, "user.owner_pin_right", "user", Some(owner.id), &owner.name)?;
        }
        Ok(())
    }

    /// Wrong PINs typed at the sign-in screen since `since` (an activity-log time).
    pub fn wrong_pins_since(&self, since: &str) -> StoreResult<i64> {
        Ok(self.conn().query_row("SELECT COUNT(*) FROM audit_events WHERE action = 'user.wrong_pin' AND at > ?1", [since], |r| r.get(0))?)
    }

    /// One person's own bills today: how many and their total (Users and Access PRD §6.1, an
    /// employee sees only their own).
    pub fn my_bills_today(&self, user_id: i64) -> StoreResult<(i64, retail_domain::Paise)> {
        let (n, total): (i64, i64) = self.conn().query_row(
            "SELECT COUNT(*), COALESCE(SUM(total), 0) FROM sales_invoices WHERE status = 'final' AND tailoring_order_id IS NULL AND cashier_id = ?1 AND date = ?2",
            params![user_id, crate::clock::fmt_date(crate::clock::today())],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        // Less what came back today from their bills, and the bills returned in full today
        // (a returned item is not a sale).
        let (back, full): (i64, i64) = self.conn().query_row(
            &format!(
                "SELECT COALESCE(SUM(r.total), 0), COALESCE(SUM(CASE WHEN {} THEN 1 ELSE 0 END), 0) FROM sales_returns r JOIN sales_invoices i ON i.id = r.invoice_id
                 WHERE i.cashier_id = ?1 AND i.tailoring_order_id IS NULL AND r.date = ?2",
                crate::sales::full_return_event("r", "i")
            ),
            params![user_id, crate::clock::fmt_date(crate::clock::today())],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((n - full, retail_domain::Paise(total - back)))
    }

    /// Changes one's own PIN, the current one first. Clears a temporary PIN.
    pub fn change_own_pin(&mut self, user: &User, current: &str, new: &str) -> StoreResult<()> {
        let hash: String = self.conn().query_row("SELECT pin_hash FROM users WHERE id = ?1 AND active = 1", [user.id], |r| r.get(0)).optional()?.ok_or(StoreError::WrongPin)?;
        if !verify_pin(current, &hash) {
            return invalid("The current PIN is not right");
        }
        if current == new {
            return invalid("Choose a PIN different from the one you have");
        }
        self.check_new_pin(new)?;
        let hash = hash_pin(new)?;
        // Allowed in a read-only session too: the accountant changes their own PIN.
        self.conn().execute("UPDATE users SET pin_hash = ?1, must_change_pin = 0 WHERE id = ?2", params![hash, user.id])?;
        audit(self.conn(), Some(user.id), "user.change_pin", "user", Some(user.id), "")
    }

    /// Gives a person a temporary PIN (owner only, for someone else): they choose their own at
    /// the next sign-in.
    pub fn reset_pin(&mut self, owner: &User, user_id: i64, temporary: &str) -> StoreResult<()> {
        require_owner(owner)?;
        if user_id == owner.id {
            return invalid("Change your own PIN with Change my PIN");
        }
        // Each owner gets back in with their own recovery code (Users and Access PRD §15 Q7).
        let role: String = self.conn().query_row("SELECT role FROM users WHERE id = ?1", [user_id], |r| r.get(0)).optional()?.ok_or_else(|| StoreError::NotFound("Person".into()))?;
        if role == "owner" {
            return invalid("An owner's PIN is not changed by anyone else. A forgotten one is replaced with their recovery code on the sign-in screen");
        }
        self.check_new_pin(temporary)?;
        let hash = hash_pin(temporary)?;
        self.tx(|tx| {
            let n = tx.execute("UPDATE users SET pin_hash = ?1, must_change_pin = 1 WHERE id = ?2", params![hash, user_id])?;
            if n == 0 {
                return Err(StoreError::NotFound("Person".into()));
            }
            audit(tx, Some(owner.id), "user.reset_pin", "user", Some(user_id), "")
        })
    }

    /// Takes a person off the list (owner only; the user, 2026-11-26). Someone who never did
    /// anything in the app (added by mistake) is deleted; anyone whose name is on a bill, a
    /// stock change, or the activity log is kept only for that history: switched off, never
    /// shown in Settings, and never able to sign in. Returns true when deleted outright. The
    /// rules are those of switching off: never yourself or the owner who set up the shop.
    pub fn remove_person(&mut self, owner: &User, user_id: i64) -> StoreResult<bool> {
        require_owner(owner)?;
        let found: Option<i64> = self.conn().query_row("SELECT removed FROM users WHERE id = ?1", [user_id], |r| r.get(0)).optional()?;
        match found {
            None | Some(1) => return Err(StoreError::NotFound("Person".into())),
            _ => {}
        }
        if user_id == owner.id {
            return invalid("You cannot remove yourself");
        }
        if self.owner()?.id == user_id {
            return invalid("The owner who set up the shop cannot be removed");
        }
        let path = self.path().map(std::path::Path::to_owned);
        self.tx(|tx| {
            crate::phones::revoke(tx, path.as_deref(), owner, user_id)?;
            // Their held bills move to the owner, as when switched off.
            tx.execute("UPDATE held_bills SET user_id = ?1, at_lock = 0 WHERE user_id = ?2", params![owner.id, user_id])?;
            let history = crate::remove::pointing_at(tx, "users", user_id, &["user_allowances"])?;
            let deleted = history.is_empty();
            if deleted {
                tx.execute("DELETE FROM user_allowances WHERE user_id = ?1", [user_id])?;
                tx.execute("DELETE FROM users WHERE id = ?1", [user_id])?;
            } else {
                tx.execute("UPDATE users SET active = 0, removed = 1 WHERE id = ?1", [user_id])?;
            }
            audit(tx, Some(owner.id), "user.remove", "user", Some(user_id), if deleted { "deleted: never used" } else { "kept for the history" })?;
            Ok(deleted)
        })
    }

    /// Switches a person off or back on (owner only). Off, their PIN stops working; their
    /// name stays on everything they did. The owner is never switched off.
    pub fn set_person_active(&mut self, owner: &User, user_id: i64, active: bool) -> StoreResult<()> {
        require_owner(owner)?;
        let role: String = self.conn().query_row("SELECT role FROM users WHERE id = ?1", [user_id], |r| r.get(0)).optional()?.ok_or_else(|| StoreError::NotFound("Person".into()))?;
        // A second owner can be switched off by another owner; the owner who set up the shop
        // never, and nobody switches themselves off.
        if user_id == owner.id {
            return invalid("You cannot switch yourself off");
        }
        if role == "owner" && self.owner()?.id == user_id {
            return invalid("The owner who set up the shop cannot be switched off");
        }
        let path = self.path().map(std::path::Path::to_owned);
        self.tx(|tx| {
            if !active { crate::phones::revoke(tx, path.as_deref(), owner, user_id)?; }
            tx.execute("UPDATE users SET active = ?1 WHERE id = ?2", params![active, user_id])?;
            // Their held bills move to the owner (Users and Access PRD §10).
            if !active {
                tx.execute("UPDATE held_bills SET user_id = ?1, at_lock = 0 WHERE user_id = ?2", params![owner.id, user_id])?;
            }
            audit(tx, Some(owner.id), if active { "user.switch_on" } else { "user.switch_off" }, "user", Some(user_id), "")
        })
    }
}

/// Seconds left of a pause after `n` wrong PINs in a row, the latest at `last`: every fifth
/// pauses, for 30 seconds, then 2, 10, and 30 minutes.
fn pause_left(n: i64, last: Option<String>) -> Option<u64> {
    let last = last.filter(|_| n >= 5 && n % 5 == 0)?;
    let pause: i64 = match n / 5 {
        1 => 30,
        2 => 120,
        3 => 600,
        _ => 1800,
    };
    let then = crate::clock::seconds_of(&last)?;
    let now = crate::clock::seconds_of(&crate::clock::now_string())?;
    // A clock set back since then counts as no time passed.
    let left = pause - (now - then).max(0);
    (left > 0).then_some(left as u64)
}
