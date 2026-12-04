//! The shop's own words for the four main boxes of a product (PRD §7.1a, decided 2026-11-24):
//! Brand, Item, Sub-item, and Model can be called Company, Category, Type, and Design. Only
//! the words change; how the lists work stays the same. Every sentence and heading that names
//! one of them (Add product, Lists, the list messages, the Group by menus) reads them here,
//! so they change everywhere at once.
//!
//! The words are kept in the shop's settings and, for the screens, in this thread (the app
//! runs on one thread; each test has its own).

use std::cell::RefCell;

use rusqlite::Connection;

use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// The four boxes' names, each in the singular as a heading: "Brand", "Model or design".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxNames {
    pub brand: String,
    pub item: String,
    pub sub_item: String,
    pub model: String,
}

impl Default for BoxNames {
    fn default() -> Self {
        BoxNames { brand: "Brand".into(), item: "Item".into(), sub_item: "Sub-item".into(), model: "Model or design".into() }
    }
}

const KEYS: [&str; 4] = ["names.brand", "names.item", "names.sub_item", "names.model"];

thread_local! {
    static NAMES: RefCell<BoxNames> = RefCell::new(BoxNames::default());
}

/// The words in use now.
pub fn current() -> BoxNames {
    NAMES.with(|n| n.borrow().clone())
}

/// "brand", "model or design": a box's name in a sentence.
pub fn lower(word: &str) -> String {
    word.to_lowercase()
}

/// "brands", "categories", "models and designs": several of them.
pub fn plural(word: &str) -> String {
    let w = word.to_lowercase();
    if w == "model or design" {
        return "models and designs".into();
    }
    if let Some(stem) = w.strip_suffix('y').filter(|s| !s.ends_with(['a', 'e', 'i', 'o', 'u'])) {
        return format!("{stem}ies");
    }
    if w.ends_with('s') || w.ends_with('x') || w.ends_with("ch") || w.ends_with("sh") {
        return format!("{w}es");
    }
    format!("{w}s")
}

/// Reads the shop's words into this thread (when the data is opened, and after a change).
pub(crate) fn load(conn: &Connection) -> StoreResult<()> {
    let d = BoxNames::default();
    let get = |key: &str, default: &str| -> StoreResult<String> {
        let v: Option<String> = rusqlite::OptionalExtension::optional(conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)))?;
        Ok(v.filter(|v| !v.trim().is_empty()).unwrap_or_else(|| default.to_string()))
    };
    let names = BoxNames { brand: get(KEYS[0], &d.brand)?, item: get(KEYS[1], &d.item)?, sub_item: get(KEYS[2], &d.sub_item)?, model: get(KEYS[3], &d.model)? };
    NAMES.with(|n| *n.borrow_mut() = names);
    Ok(())
}

impl Store {
    /// The shop's words for Brand, Item, Sub-item, and Model.
    pub fn box_names(&self) -> BoxNames {
        current()
    }

    /// Renames the four boxes in the shop's own words (owner only, in the activity log); an
    /// empty name goes back to the usual one. Each is 2 to 25 letters, and no two the same.
    pub fn set_box_names(&mut self, owner: &User, names: &BoxNames) -> StoreResult<()> {
        require_owner(owner)?;
        let d = BoxNames::default();
        let tidy = |s: &str, default: &str| {
            let t = s.split_whitespace().collect::<Vec<_>>().join(" ");
            if t.is_empty() { default.to_string() } else { t }
        };
        let chosen = BoxNames { brand: tidy(&names.brand, &d.brand), item: tidy(&names.item, &d.item), sub_item: tidy(&names.sub_item, &d.sub_item), model: tidy(&names.model, &d.model) };
        let all = [&chosen.brand, &chosen.item, &chosen.sub_item, &chosen.model];
        for n in all {
            if n.chars().count() < 2 || n.chars().count() > 25 {
                return invalid("Each name is 2 to 25 letters, such as Company or Design");
            }
            if !n.chars().all(|c| c.is_alphanumeric() || c == ' ' || c == '-') {
                return invalid("Use only letters, numbers, spaces, and hyphens in the names");
            }
        }
        for (i, a) in all.iter().enumerate() {
            if all.iter().skip(i + 1).any(|b| b.to_lowercase() == a.to_lowercase()) {
                return invalid(format!("{a} is given to two boxes. Give each its own name"));
            }
        }
        self.tx(|tx| {
            for (key, (value, default)) in KEYS.iter().zip([(&chosen.brand, &d.brand), (&chosen.item, &d.item), (&chosen.sub_item, &d.sub_item), (&chosen.model, &d.model)]) {
                if value == default {
                    tx.execute("DELETE FROM settings WHERE key = ?1", [key])?;
                } else {
                    tx.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", [key, value.as_str()])?;
                }
            }
            audit(tx, Some(owner.id), "settings.box_names", "settings", None, &format!("{}, {}, {}, {}", chosen.brand, chosen.item, chosen.sub_item, chosen.model))
        })?;
        load(self.conn())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plurals_read_naturally() {
        assert_eq!([plural("Brand"), plural("Category"), plural("Model or design"), plural("Class"), plural("Day")], ["brands", "categories", "models and designs", "classes", "days"]);
    }
}
