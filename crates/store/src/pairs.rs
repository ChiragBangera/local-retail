//! Items that go together (Promotion PRD §7.2, the combination matrix; built 2026-11-21 with a
//! safe default: the list is empty until the owner adds a pair). The owner keeps pairs of
//! items from the Item list, "Shirt goes with Trouser", with a note ("same colour family").
//!
//! - Plan a combo starts from a pair in one click, and, once the list has any pair, warns when
//!   a combo puts two items together that are not on it. The owner may still approve: choosing
//!   the parts by hand is the owner accepting them.
//! - Ideas from the shop's bills never add a pair by themselves (§7.2: a suggestion never
//!   silently expands the matrix); they say whether their pair is on the list, and those on it
//!   come first.
//!
//! A pair works both ways: "Shirt with Trouser" also allows "Trouser with Shirt".

use rusqlite::{Connection, params};

use crate::clock::now_string;
use crate::cuts::detail_key;
use crate::details::{Detail, list_value};
use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

/// A pair of items the owner says go together.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemPair {
    pub id: i64,
    pub lead: String,
    pub companion: String,
    pub note: String,
}

fn same(a: &str, b: &str) -> bool {
    detail_key(a) == detail_key(b)
}

/// Every pair the owner keeps, oldest first.
pub(crate) fn all(conn: &Connection) -> StoreResult<Vec<ItemPair>> {
    let mut st = conn.prepare("SELECT id, lead, companion, note FROM item_pairs ORDER BY id")?;
    let rows = st.query_map([], |r| Ok(ItemPair { id: r.get(0)?, lead: r.get(1)?, companion: r.get(2)?, note: r.get(3)? }))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Whether the owner's list allows `a` with `b` (either way round).
pub(crate) fn allowed(pairs: &[ItemPair], a: &str, b: &str) -> bool {
    pairs.iter().any(|p| (same(&p.lead, a) && same(&p.companion, b)) || (same(&p.lead, b) && same(&p.companion, a)))
}

impl Store {
    /// The items that go together, as the owner keeps them.
    pub fn item_pairs(&self) -> StoreResult<Vec<ItemPair>> {
        all(self.conn())
    }

    /// Adds a pair of items from the Item list (owner only). Returns its id.
    pub fn add_item_pair(&mut self, owner: &User, lead: &str, companion: &str, note: &str) -> StoreResult<i64> {
        require_owner(owner)?;
        let note = note.split_whitespace().collect::<Vec<_>>().join(" ");
        if note.chars().count() > 120 {
            return invalid("Keep the note to 120 letters");
        }
        self.tx(|tx| {
            let missing = |t: &str| StoreError::Invalid(format!("Pick both items from the Item list ('{}' is not on it)", t.trim()));
            let lead = list_value(tx, &Detail::Item, lead, None).map_err(|_| missing(lead))?;
            let companion = list_value(tx, &Detail::Item, companion, None).map_err(|_| missing(companion))?;
            if lead.is_empty() || companion.is_empty() {
                return invalid("Pick both items from the Item list");
            }
            if same(&lead, &companion) {
                return invalid("Pick two different items; one item with itself is a multi-buy sale");
            }
            if allowed(&all(tx)?, &lead, &companion) {
                return invalid(format!("{lead} and {companion} are already on the list"));
            }
            tx.execute("INSERT INTO item_pairs(lead, companion, note, created_at, created_by) VALUES (?1, ?2, ?3, ?4, ?5)", params![lead, companion, note, now_string(), owner.id])?;
            let id = tx.last_insert_rowid();
            audit(tx, Some(owner.id), "add_item_pair", "item_pair", Some(id), &format!("{lead} with {companion}"))?;
            Ok(id)
        })
    }

    /// Takes a pair off the list (owner only). Combos already approved keep their parts.
    pub fn remove_item_pair(&mut self, owner: &User, id: i64) -> StoreResult<()> {
        require_owner(owner)?;
        self.tx(|tx| {
            let n = tx.execute("DELETE FROM item_pairs WHERE id = ?1", [id])?;
            if n == 0 {
                return Err(StoreError::NotFound("Pair".into()));
            }
            audit(tx, Some(owner.id), "remove_item_pair", "item_pair", Some(id), "")?;
            Ok(())
        })
    }
}
