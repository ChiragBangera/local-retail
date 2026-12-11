//! Barcode generator (PRD §7.3b): labels printed for anything outside the shop's stock. They
//! are kept, newest first, so one can be printed again; nothing here is an item, so stock,
//! bills, and the books never change. The shop's own codes are never made here, and a code
//! typed here that is an item's is reported, so a label never sells something by mistake.

use retail_domain::labels::{Label, MAX_COPIES, made_code, made_number};
use rusqlite::{OptionalExtension, Row, params};

use crate::clock::now_string;
use crate::people::{Allow, require_allowed};
use crate::posting::audit;
use crate::setup::User;
use crate::{Store, StoreResult, invalid};

/// The next number for a made code; a code printed or skipped is never made again.
const NEXT_CODE: &str = "labels.next_code";
/// Labels kept to print again; older ones drop off the list.
pub const KEEP: i64 = 50;

/// A label printed before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrintedLabel {
    pub id: i64,
    pub label: Label,
    /// When it last printed.
    pub printed_at: String,
    /// Labels printed in all.
    pub copies: i64,
}

const COLUMNS: &str = "id, barcode, code, show_code, top_line, brand, item, sub_item, model, size, colour, other, price, mrp, copies, printed_at";

fn printed(r: &Row) -> rusqlite::Result<PrintedLabel> {
    Ok(PrintedLabel {
        id: r.get(0)?,
        label: Label {
            barcode: r.get(1)?,
            code: r.get(2)?,
            show_code: r.get(3)?,
            top: r.get(4)?,
            brand: r.get(5)?,
            item: r.get(6)?,
            sub_item: r.get(7)?,
            model: r.get(8)?,
            size: r.get(9)?,
            colour: r.get(10)?,
            other: r.get(11)?,
            price: r.get(12)?,
            mrp: r.get(13)?,
        },
        copies: r.get(14)?,
        printed_at: r.get(15)?,
    })
}

/// The label with its words trimmed, as it is kept and compared.
fn trimmed(l: &Label) -> Label {
    let t = |s: &str| s.trim().to_string();
    Label {
        barcode: l.barcode,
        code: t(&l.code),
        show_code: l.show_code,
        top: t(&l.top),
        brand: t(&l.brand),
        item: t(&l.item),
        sub_item: t(&l.sub_item),
        model: t(&l.model),
        size: t(&l.size),
        colour: t(&l.colour),
        other: t(&l.other),
        price: t(&l.price),
        mrp: t(&l.mrp),
    }
}

impl Store {
    /// A new code for a label: never one the shop's items use, one printed here before, or
    /// `not` (the code on the screen, so New code always changes it).
    pub fn next_label_code(&self, not: &str) -> StoreResult<String> {
        let mut n: u64 = self.setting(NEXT_CODE)?.and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
        loop {
            let code = made_code(n);
            if code != not.trim() && !self.label_code_taken(&code)? {
                return Ok(code);
            }
            n += 1;
        }
    }

    fn label_code_taken(&self, code: &str) -> StoreResult<bool> {
        Ok(self.conn().query_row(
            "SELECT EXISTS(SELECT 1 FROM barcodes WHERE code = ?1)
                 OR EXISTS(SELECT 1 FROM variants WHERE upper(sku) = upper(?1))
                 OR EXISTS(SELECT 1 FROM custom_labels WHERE code = ?1)",
            [code],
            |r| r.get(0),
        )?)
    }

    /// The labels printed before, newest first.
    pub fn printed_labels(&self) -> StoreResult<Vec<PrintedLabel>> {
        let mut st = self.conn().prepare(&format!("SELECT {COLUMNS} FROM custom_labels ORDER BY turn DESC"))?;
        let rows = st.query_map([], printed)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// A label printed before with this code and other words, if there is one: two labels
    /// with one code would scan as the same thing.
    pub fn label_with_code(&self, label: &Label) -> StoreResult<Option<PrintedLabel>> {
        let l = trimmed(label);
        let mut st = self.conn().prepare(&format!("SELECT {COLUMNS} FROM custom_labels WHERE code = ?1 ORDER BY turn DESC"))?;
        let rows = st.query_map([&l.code], printed)?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().find(|p| Label { show_code: l.show_code, ..p.label.clone() } != l))
    }

    /// Records `copies` labels just printed: the same label printed before moves to the top
    /// of the list; a made code is not made again. Only for people allowed to print tags.
    pub fn label_printed(&mut self, user: &User, label: &Label, copies: i64) -> StoreResult<i64> {
        require_allowed(self.conn(), user, Allow::PrintTags)?;
        let l = trimmed(label);
        if let Err(msg) = l.check() {
            return invalid(msg);
        }
        if !(1..=MAX_COPIES).contains(&copies) {
            return invalid(format!("Print 1 to {MAX_COPIES} labels at a time."));
        }
        let next: u64 = self.setting(NEXT_CODE)?.and_then(|v| v.parse().ok()).unwrap_or(1);
        self.tx(|tx| {
            let same: Option<i64> = tx
                .query_row(
                    "SELECT id FROM custom_labels WHERE barcode = ?1 AND code = ?2 AND show_code = ?3 AND top_line = ?4 AND brand = ?5 AND item = ?6
                       AND sub_item = ?7 AND model = ?8 AND size = ?9 AND colour = ?10 AND other = ?11 AND price = ?12 AND mrp = ?13",
                    params![l.barcode, l.code, l.show_code, l.top, l.brand, l.item, l.sub_item, l.model, l.size, l.colour, l.other, l.price, l.mrp],
                    |r| r.get(0),
                )
                .optional()?;
            let now = now_string();
            let turn: i64 = tx.query_row("SELECT COALESCE(MAX(turn), 0) + 1 FROM custom_labels", [], |r| r.get(0))?;
            let id = match same {
                Some(id) => {
                    tx.execute("UPDATE custom_labels SET copies = copies + ?1, printed_at = ?2, turn = ?3 WHERE id = ?4", params![copies, now, turn, id])?;
                    id
                }
                None => {
                    tx.execute(
                        "INSERT INTO custom_labels(barcode, code, show_code, top_line, brand, item, sub_item, model, size, colour, other, price, mrp, copies, printed_at, turn)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                        params![l.barcode, l.code, l.show_code, l.top, l.brand, l.item, l.sub_item, l.model, l.size, l.colour, l.other, l.price, l.mrp, copies, now, turn],
                    )?;
                    tx.last_insert_rowid()
                }
            };
            if let Some(n) = made_number(&l.code).filter(|n| *n >= next) {
                tx.execute("INSERT INTO settings(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value", params![NEXT_CODE, (n + 1).to_string()])?;
            }
            tx.execute(&format!("DELETE FROM custom_labels WHERE id NOT IN (SELECT id FROM custom_labels ORDER BY turn DESC LIMIT {KEEP})"), [])?;
            audit(tx, Some(user.id), "label.print", "custom_label", Some(id), &format!("{copies} × {} ({})", l.code, l.title()))?;
            Ok(id)
        })
    }

    /// Takes a label off the list of printed labels. Its code is still never made again.
    pub fn forget_label(&mut self, user: &User, id: i64) -> StoreResult<()> {
        require_allowed(self.conn(), user, Allow::PrintTags)?;
        self.tx(|tx| {
            let code: Option<String> = tx.query_row("SELECT code FROM custom_labels WHERE id = ?1", [id], |r| r.get(0)).optional()?;
            let Some(code) = code else { return Ok(()) };
            tx.execute("DELETE FROM custom_labels WHERE id = ?1", [id])?;
            audit(tx, Some(user.id), "label.forget", "custom_label", Some(id), &code)
        })
    }
}
