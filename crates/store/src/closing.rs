//! End-of-day closing (PRD §19.1): the owner counts the cash drawer, the app compares it
//! with the cash in the books, books any difference to "Cash short or over", and records
//! the cash taken home (owner drawings) or put in the bank, leaving the rest in the drawer
//! for tomorrow. One closing per day, owner only, one transaction with a balanced journal.

use retail_domain::Paise;
use retail_domain::accounting::{Journal, acct};
use rusqlite::{OptionalExtension, params};
use time::Date;

use crate::clock::{display_date, fmt_date, now_string, today};
use crate::posting::{audit, post_journal};
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// Where the cash not kept in the drawer goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CashOut {
    /// The owner takes it home (owner drawings).
    Owner,
    /// It is deposited in the shop's bank account.
    Bank,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DayClosing {
    pub id: i64,
    pub date: String,
    /// Cash the books said should be in the drawer.
    pub expected: Paise,
    pub counted: Paise,
    /// Left in the drawer for tomorrow.
    pub kept: Paise,
    pub to_owner: Paise,
    pub to_bank: Paise,
    pub note: String,
    pub user: String,
    pub created_at: String,
}

impl DayClosing {
    /// Counted less expected: negative when cash is short, positive when there is extra.
    pub fn difference(&self) -> Paise {
        self.counted - self.expected
    }
}

/// A blind count of the drawer by someone at the counter (Users and Access PRD §6.1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DrawerCount {
    pub user: String,
    /// "2026-11-22T20:10:00…"
    pub at: String,
    pub counted: Paise,
    /// What the books said was in the drawer then; never shown to the person counting.
    pub expected: Paise,
    pub note: String,
}

impl DrawerCount {
    /// Counted less expected: negative when cash was short.
    pub fn difference(&self) -> Paise {
        self.counted - self.expected
    }
}

const SELECT: &str = "SELECT d.id, d.date, d.expected_cash, d.counted_cash, d.kept_cash, d.to_owner, d.to_bank, d.note, COALESCE(u.name, ''), d.created_at
    FROM day_closings d LEFT JOIN users u ON u.id = d.created_by";

fn map(r: &rusqlite::Row) -> rusqlite::Result<DayClosing> {
    Ok(DayClosing {
        id: r.get(0)?,
        date: r.get(1)?,
        expected: Paise(r.get(2)?),
        counted: Paise(r.get(3)?),
        kept: Paise(r.get(4)?),
        to_owner: Paise(r.get(5)?),
        to_bank: Paise(r.get(6)?),
        note: r.get(7)?,
        user: r.get(8)?,
        created_at: r.get(9)?,
    })
}

impl Store {
    /// Cash the books say is in the drawer right now.
    pub fn expected_cash(&self) -> StoreResult<Paise> {
        self.account_balance(acct::CASH)
    }

    /// The closing for one day, if the day has been closed.
    pub fn day_closing(&self, day: Date) -> StoreResult<Option<DayClosing>> {
        Ok(self.conn().query_row(&format!("{SELECT} WHERE d.date = ?1"), [fmt_date(day)], map).optional()?)
    }

    /// Records a blind count of the drawer: `user` types what is there without seeing what the
    /// app expects (Users and Access PRD §6.1). The owner sees the difference when closing the
    /// day. Counting again replaces nothing: each count is kept, the latest shown first.
    pub fn count_drawer(&mut self, user: &User, counted: Paise, note: &str) -> StoreResult<()> {
        crate::people::require_allowed(self.conn(), user, crate::people::Allow::CountDrawer)?;
        if counted.is_negative() {
            return invalid("Enter the cash counted in the drawer");
        }
        self.tx(|tx| {
            let expected: i64 = tx.query_row("SELECT COALESCE(SUM(debit) - SUM(credit), 0) FROM journal_lines WHERE book = 'shop' AND account_code = ?1", [acct::CASH], |r| r.get(0))?;
            tx.execute(
                "INSERT INTO drawer_counts(date, at, user_id, counted, expected, note) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![fmt_date(today()), now_string(), user.id, counted.0, expected, note.trim()],
            )?;
            audit(tx, Some(user.id), "drawer.count", "drawer", None, &format!("counted {}", counted.format_inr()))
        })
    }

    /// The drawer counts made on `day`, newest first (owner and accountant only: they carry what
    /// the app expected).
    pub fn drawer_counts(&self, day: Date) -> StoreResult<Vec<DrawerCount>> {
        self.books_open()?;
        let mut st = self.conn().prepare(
            "SELECT COALESCE(u.name, ''), d.at, d.counted, d.expected, d.note FROM drawer_counts d LEFT JOIN users u ON u.id = d.user_id WHERE d.date = ?1 ORDER BY d.id DESC",
        )?;
        let rows = st.query_map([fmt_date(day)], |r| Ok(DrawerCount { user: r.get(0)?, at: r.get(1)?, counted: Paise(r.get(2)?), expected: Paise(r.get(3)?), note: r.get(4)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Closings in `[from, to]`, newest first.
    pub fn day_closings(&self, from: Date, to: Date) -> StoreResult<Vec<DayClosing>> {
        let mut st = self.conn().prepare(&format!("{SELECT} WHERE d.date BETWEEN ?1 AND ?2 ORDER BY d.date DESC"))?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], map)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Closes today: `counted` is the cash in the drawer, `keep` stays for tomorrow, and the
    /// rest goes to `rest`. Afterwards the books show exactly `keep` as cash in the shop.
    pub fn close_day(&mut self, owner: &User, counted: Paise, keep: Paise, rest: CashOut, note: &str) -> StoreResult<DayClosing> {
        require_owner(owner)?;
        if counted.is_negative() {
            return invalid("Enter the cash counted in the drawer");
        }
        if keep.is_negative() {
            return invalid("Enter the cash kept in the drawer for tomorrow, or 0");
        }
        if keep > counted {
            return invalid(format!("You can keep at most the {} counted", counted.format_inr()));
        }
        let day = today();
        if let Some(done) = self.day_closing(day)? {
            return invalid(format!(
                "Today was already closed by {} at {}. Anything after that is counted in tomorrow's closing.",
                if done.user.is_empty() { "someone" } else { done.user.as_str() },
                done.created_at.get(11..16).unwrap_or("")
            ));
        }
        let waiting = crate::bank::waiting_numbers(self.conn())?;
        if !waiting.is_empty() {
            return invalid(format!(
                "{} still waiting for UPI ({}). Mark each received, paid another way, or dues before closing the day.",
                if waiting.len() == 1 { "1 bill is".to_string() } else { format!("{} bills are", waiting.len()) },
                waiting.join(", ")
            ));
        }
        let out = counted - keep;
        let (to_owner, to_bank) = match rest {
            CashOut::Owner => (out, Paise::ZERO),
            CashOut::Bank => (Paise::ZERO, out),
        };
        self.tx(|tx| {
            let expected = Paise(tx.query_row(
                "SELECT COALESCE(SUM(debit) - SUM(credit), 0) FROM journal_lines WHERE book = 'shop' AND account_code = ?1",
                [acct::CASH],
                |r| r.get(0),
            )?);
            tx.execute(
                "INSERT INTO day_closings(date, expected_cash, counted_cash, kept_cash, to_owner, to_bank, note, created_at, created_by)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![fmt_date(day), expected.0, counted.0, keep.0, to_owner.0, to_bank.0, note.trim(), now_string(), owner.id],
            )?;
            let id = tx.last_insert_rowid();
            let memo = format!("Day closed {}", display_date(day));
            let diff = counted - expected;
            let mut j = Journal::new();
            // Short: the missing cash is a cost. Over: the extra cash is booked the other way.
            j.debit(acct::CASH_SHORT_OVER, -diff, &format!("{memo}: cash short or over")).credit(acct::CASH, -diff, &format!("{memo}: cash short or over"));
            j.debit(acct::OWNER_DRAWINGS, to_owner, &format!("{memo}: taken home by the owner")).credit(acct::CASH, to_owner, &format!("{memo}: taken home by the owner"));
            j.debit(&crate::bank::default_bank_code(tx)?, to_bank, &format!("{memo}: put in the bank")).credit(acct::CASH, to_bank, &format!("{memo}: put in the bank"));
            if !j.lines.is_empty() {
                post_journal(tx, day, "day_closing", id, &memo, Some(owner.id), &j)?;
            }
            audit(
                tx,
                Some(owner.id),
                "day.close",
                "day_closing",
                Some(id),
                &format!("expected={} counted={} kept={} owner={} bank={}", expected.to_plain(), counted.to_plain(), keep.to_plain(), to_owner.to_plain(), to_bank.to_plain()),
            )?;
            Ok(())
        })?;
        Ok(self.day_closing(day)?.unwrap_or_default())
    }
}
