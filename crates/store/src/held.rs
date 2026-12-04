//! Held items (Returns PRD §11): returned goods that are not on sale. Each is still to be
//! checked, being cleaned or pressed, under repair or alteration, damaged, or waiting for
//! the vendor. The owner decides what happens to them, all of the pieces or some:
//!
//! - move them to another held state (no money moves; they stay in "Stock held");
//! - put them back on sale at their full value;
//! - put them back on sale as seconds at a lower value, the difference written down;
//! - write them off (thrown away, given away), the whole value a stock loss.
//!
//! Every decision is a recorded move with who, when, the value, and a note, so what
//! happened to a returned piece can always be traced (§11, §14 "separate event").

use retail_domain::accounting::{Journal, acct};
use retail_domain::{Paise, Qty};
use rusqlite::{Connection, OptionalExtension, params};

use crate::clock::{now_string, today};
use crate::posting::{MovementRef, audit, post_journal, stock_in};
use crate::setup::{User, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldState {
    Inspection,
    Cleaning,
    Repair,
    Damaged,
    Vendor,
}

impl HeldState {
    pub const ALL: [HeldState; 5] = [HeldState::Inspection, HeldState::Cleaning, HeldState::Repair, HeldState::Damaged, HeldState::Vendor];

    pub fn as_str(self) -> &'static str {
        match self {
            HeldState::Inspection => "inspection",
            HeldState::Cleaning => "cleaning",
            HeldState::Repair => "repair",
            HeldState::Damaged => "damaged",
            HeldState::Vendor => "vendor",
        }
    }

    pub fn parse(s: &str) -> Option<HeldState> {
        HeldState::ALL.into_iter().find(|h| h.as_str() == s)
    }

    pub fn label(self) -> &'static str {
        match self {
            HeldState::Inspection => "To check",
            HeldState::Cleaning => "Cleaning or pressing",
            HeldState::Repair => "Repair or alteration",
            HeldState::Damaged => "Damaged",
            HeldState::Vendor => "Waiting for the vendor",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldItem {
    pub id: i64,
    pub variant_id: i64,
    /// "Cotton kurti · M · Teal".
    pub name: String,
    pub state: HeldState,
    pub qty: Qty,
    /// What the pieces cost (their share of the returned line's cost).
    pub value: Paise,
    /// When the pieces came back (or were last split off).
    pub at: String,
    /// The credit note they came back on, and what was recorded on it.
    pub return_number: String,
    pub reason: String,
    pub condition: String,
    pub responsibility: String,
    pub note: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeldAction {
    /// To another held state.
    Move(HeldState),
    /// Back on sale at the full value.
    BackOnSale,
    /// Back on sale at this lower value for the pieces moved; the rest is written down.
    Seconds(Paise),
    /// Thrown away or given away; the whole value is a stock loss.
    WriteOff,
}

const SELECT: &str = "SELECT h.id, h.variant_id,
        p.name || CASE WHEN v.size != '' THEN ' · ' || v.size ELSE '' END || CASE WHEN v.color != '' THEN ' · ' || v.color ELSE '' END,
        h.state, h.qty, h.value, h.at, COALESCE(r.number, ''), COALESCE(r.reason, ''), COALESCE(r.condition, ''), COALESCE(r.responsibility, ''), h.note
    FROM held_stock h JOIN variants v ON v.id = h.variant_id JOIN products p ON p.id = v.product_id
    LEFT JOIN sales_returns r ON r.id = h.return_id";

fn map(r: &rusqlite::Row) -> rusqlite::Result<HeldItem> {
    Ok(HeldItem {
        id: r.get(0)?,
        variant_id: r.get(1)?,
        name: r.get(2)?,
        state: HeldState::parse(&r.get::<_, String>(3)?).unwrap_or(HeldState::Inspection),
        qty: Qty(r.get(4)?),
        value: Paise(r.get(5)?),
        at: r.get(6)?,
        return_number: r.get(7)?,
        reason: r.get(8)?,
        condition: r.get(9)?,
        responsibility: r.get(10)?,
        note: r.get(11)?,
    })
}

pub(crate) fn load_held(conn: &Connection, id: i64) -> StoreResult<HeldItem> {
    conn.query_row(&format!("{SELECT} WHERE h.id = ?1 AND h.resolved_at IS NULL"), [id], map)
        .optional()?
        .ok_or_else(|| StoreError::NotFound("Held item".into()))
}

/// Takes `qty` of a held row for a decision. When it is only some of the pieces, they are
/// split off into a row of their own with their share of the value; the rest stay. Returns
/// the row that holds exactly the pieces moved and their value.
pub(crate) fn take_held(tx: &Connection, h: &HeldItem, qty: Qty) -> StoreResult<(i64, Paise)> {
    if !qty.is_positive() {
        return invalid("Say how many pieces");
    }
    if qty > h.qty {
        return invalid(format!("Only {} of {} are held", h.qty, h.name));
    }
    if qty == h.qty {
        return Ok((h.id, h.value));
    }
    let part = Paise(retail_domain::money::div_round(h.value.0 as i128 * qty.milli() as i128, h.qty.milli() as i128));
    tx.execute("UPDATE held_stock SET qty = qty - ?1, value = value - ?2 WHERE id = ?3", params![qty.0, part.0, h.id])?;
    tx.execute(
        "INSERT INTO held_stock(variant_id, state, qty, value, return_id, at, user_id, split_from, note)
         SELECT variant_id, state, ?1, ?2, return_id, at, user_id, id, note FROM held_stock WHERE id = ?3",
        params![qty.0, part.0, h.id],
    )?;
    Ok((tx.last_insert_rowid(), part))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn record_move(tx: &Connection, held_id: i64, user: &User, action: &str, from: HeldState, to: &str, qty: Qty, value: Paise, new_value: Paise, note: &str) -> StoreResult<()> {
    tx.execute(
        "INSERT INTO held_stock_moves(held_id, at, user_id, action, from_state, to_state, qty, value, new_value, note) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![held_id, now_string(), user.id, action, from.as_str(), to, qty.0, value.0, new_value.0, note.trim()],
    )?;
    Ok(())
}

impl Store {
    /// Returned items not on sale, newest first.
    pub fn held_items(&self) -> StoreResult<Vec<HeldItem>> {
        let mut st = self.conn().prepare(&format!("{SELECT} WHERE h.resolved_at IS NULL ORDER BY h.id DESC"))?;
        let rows = st.query_map([], map)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn held_item(&self, id: i64) -> StoreResult<HeldItem> {
        load_held(self.conn(), id)
    }

    /// The owner decides what happens to `qty` of a held item (see the module notes). A
    /// note is needed for seconds and write-offs, which change the stock value.
    pub fn decide_held(&mut self, owner: &User, held_id: i64, qty: Qty, action: HeldAction, note: &str) -> StoreResult<()> {
        require_owner(owner)?;
        let h = load_held(self.conn(), held_id)?;
        if h.state == HeldState::Vendor {
            return invalid("These pieces are waiting for the vendor. Record the vendor's answer on the claim first");
        }
        let note = note.trim().to_string();
        match action {
            HeldAction::Move(to) if to == h.state => return invalid(format!("It is already {}", to.label().to_lowercase())),
            HeldAction::Move(HeldState::Vendor) => return invalid("Use Claim from the vendor, so the claim is recorded"),
            HeldAction::Seconds(v) if v.0 <= 0 => return invalid("Say what the pieces are still worth at cost, more than zero. If they are worth nothing, write them off"),
            HeldAction::Seconds(_) | HeldAction::WriteOff if note.is_empty() => {
                return invalid(if matches!(action, HeldAction::WriteOff) { "Say what happened to it, for example thrown away or given away" } else { "Say what is wrong with it, for example a small stain on the sleeve" });
            }
            _ => {}
        }
        let day = today();
        self.tx(|tx| {
            let (id, value) = take_held(tx, &h, qty)?;
            match action {
                HeldAction::Move(to) => {
                    tx.execute("UPDATE held_stock SET state = ?1, note = CASE WHEN ?2 != '' THEN ?2 ELSE note END WHERE id = ?3", params![to.as_str(), note, id])?;
                    record_move(tx, id, owner, "move", h.state, to.as_str(), qty, value, Paise::ZERO, &note)?;
                    audit(tx, Some(owner.id), "stock.held_move", "held_stock", Some(id), &format!("{} {} to {}", qty, h.name, to.label()))
                }
                HeldAction::BackOnSale | HeldAction::Seconds(_) => {
                    let back = match action {
                        HeldAction::Seconds(v) if v < value => v,
                        HeldAction::Seconds(_) => return invalid(format!("Seconds are worth less than {} at cost; for the full value use Back on sale", value.format_inr())),
                        _ => value,
                    };
                    let seconds = back < value;
                    let memo = if seconds { "Returned item back on sale as seconds" } else { "Returned item checked and back on sale" };
                    let mref = MovementRef { kind: "held_to_stock", doc_type: "held_stock", doc_id: id, user_id: Some(owner.id), reason: memo };
                    let residual = stock_in(tx, h.variant_id, qty, back, &mref)?;
                    let mut j = Journal::new();
                    j.debit(acct::INVENTORY, back - residual, memo);
                    j.debit(acct::STOCK_ADJUSTMENT, residual + (value - back), memo);
                    j.credit(acct::STOCK_HELD, value, memo);
                    if !value.is_zero() {
                        post_journal(tx, day, "held_stock", id, memo, Some(owner.id), &j)?;
                    }
                    let resolution = if seconds { "seconds" } else { "to_stock" };
                    tx.execute("UPDATE held_stock SET resolved_at = ?1, resolution = ?2 WHERE id = ?3", params![now_string(), resolution, id])?;
                    record_move(tx, id, owner, resolution, h.state, "", qty, value, back, &note)?;
                    let detail = if seconds { format!("{} {} back on sale as seconds at {} (written down by {}): {note}", qty, h.name, back.format_inr(), (value - back).format_inr()) } else { format!("{} {} back on sale", qty, h.name) };
                    audit(tx, Some(owner.id), "stock.held_resolve", "held_stock", Some(id), &detail)
                }
                HeldAction::WriteOff => {
                    let memo = "Returned item written off";
                    let mut j = Journal::new();
                    j.debit(acct::STOCK_ADJUSTMENT, value, memo).credit(acct::STOCK_HELD, value, memo);
                    if !value.is_zero() {
                        post_journal(tx, day, "held_stock", id, memo, Some(owner.id), &j)?;
                    }
                    tx.execute("UPDATE held_stock SET resolved_at = ?1, resolution = 'written_off' WHERE id = ?2", params![now_string(), id])?;
                    record_move(tx, id, owner, "written_off", h.state, "", qty, value, Paise::ZERO, &note)?;
                    audit(tx, Some(owner.id), "stock.held_resolve", "held_stock", Some(id), &format!("{} {} written off ({}): {note}", qty, h.name, value.format_inr()))
                }
            }
        })
    }
}
