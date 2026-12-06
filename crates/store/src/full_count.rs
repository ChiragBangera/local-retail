//! Counting one item or the whole shop (PRD §10.5; by section until 2026-11-21, when section
//! and category were dropped and the item took their place): the app lists every size and
//! colour it expects there, the owner scans each piece or types how many, and one reviewed
//! stock correction goes in at the end. The count is saved as it goes, so it can take hours
//! and survive the app closing; stock and the books change only when it is posted.

use std::collections::BTreeMap;

use retail_domain::costing::StockPosition;
use retail_domain::{Paise, Qty};
use rusqlite::{Connection, OptionalExtension, params};

use crate::adjust::{AdjustReason, AdjustResult, CountLine, apply_adjustment, check_lines};
use crate::clock::{now_string, today};
use crate::cuts::detail_key;
use crate::details::Detail;
use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// What one count covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CountScope {
    Shop,
    /// Every product of one item from the Item list (every Saree); an empty name is the
    /// products saved without an item.
    Item(String),
}

impl CountScope {
    /// For menus and headings: `Whole shop`, `Saree`, `No item`.
    pub fn title(&self) -> String {
        match self {
            CountScope::Shop => "Whole shop".into(),
            CountScope::Item(s) if s.trim().is_empty() => "No item".into(),
            CountScope::Item(s) => s.trim().into(),
        }
    }

    /// In a sentence: `the whole shop`, `Saree`, `products with no item`.
    pub fn phrase(&self) -> String {
        match self {
            CountScope::Shop => "the whole shop".into(),
            CountScope::Item(s) if s.trim().is_empty() => "products with no item".into(),
            CountScope::Item(s) => s.trim().into(),
        }
    }

    /// Whether a product of this item is part of the count.
    pub fn includes(&self, section: &str) -> bool {
        match self {
            CountScope::Shop => true,
            CountScope::Item(s) => detail_key(s) == detail_key(section),
        }
    }

    fn parts(&self) -> (&'static str, String) {
        match self {
            CountScope::Shop => ("shop", String::new()),
            // Stored as 'section', the name it had before; it holds the item now.
            CountScope::Item(s) => ("section", s.trim().to_string()),
        }
    }

    fn from_parts(scope: &str, section: String) -> CountScope {
        if scope == "shop" { CountScope::Shop } else { CountScope::Item(section) }
    }
}

/// One choice on the start screen, with what the app expects there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeChoice {
    pub scope: CountScope,
    /// Sizes and colours whose stock in the app is not zero.
    pub items: usize,
    /// Their value at cost.
    pub value: Paise,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountState {
    NotCounted,
    Counted,
    /// Counted, but a bill, return, or vendor bill changed the app's stock afterwards, so
    /// the count no longer says what is on the shelf. It has to be counted again.
    Changed,
}

/// One size or colour on the count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountItem {
    pub variant_id: i64,
    pub product_name: String,
    pub size: String,
    pub color: String,
    pub sku: String,
    /// The product's item (Saree, Vest).
    pub item: String,
    pub unit: String,
    /// Where the size has pieces at another price too (PRD §28), its price, to tell the two
    /// apart on the count; zero otherwise.
    pub own_price: Paise,
    /// The app's stock now.
    pub on_hand: Qty,
    pub unit_cost: Paise,
    pub counted: Option<Qty>,
    /// The app's stock when it was counted.
    pub counted_against: Option<Qty>,
    pub state: CountState,
}

impl CountItem {
    /// `Mysore silk saree · Maroon`
    pub fn display_name(&self) -> String {
        let mut s = self.product_name.clone();
        for part in [&self.size, &self.color] {
            if !part.is_empty() {
                s.push_str(" · ");
                s.push_str(part);
            }
        }
        if self.own_price.0 > 0 {
            s.push_str(" · ");
            s.push_str(&self.own_price.format_inr_short());
        }
        s
    }

    pub fn by_metre(&self) -> bool {
        self.unit == "MTR"
    }

    /// Counted less what the app had then; `None` until it is counted, and when it has to be
    /// counted again.
    pub fn change(&self) -> Option<Qty> {
        match (self.state, self.counted, self.counted_against) {
            (CountState::Counted, Some(c), Some(e)) => Some(c - e),
            _ => None,
        }
    }
}

/// The open count with every item on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullCount {
    pub id: i64,
    pub scope: CountScope,
    /// `YYYY-MM-DD HH:MM:SS`
    pub started_at: String,
    pub started_by: String,
    /// By item, then name, then the order sizes and colours were added.
    pub items: Vec<CountItem>,
}

/// What posting the count would do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CountReview {
    /// Items on the list.
    pub items: usize,
    pub counted: usize,
    /// Counted, but the app's stock changed since; these have to be counted again.
    pub count_again: Vec<String>,
    /// Counted as more than the app has, but they never had a cost price.
    pub no_cost: Vec<String>,
    /// Not counted, with stock in the app, and its value at cost.
    pub not_counted: usize,
    pub not_counted_value: Paise,
    /// Not counted and below zero in the app: always left as they are, as a count of zero
    /// would add pieces nobody saw.
    pub below_zero: usize,
    pub fewer: usize,
    pub qty_down: Qty,
    pub value_down: Paise,
    pub more: usize,
    pub qty_up: Qty,
    pub value_up: Paise,
    /// Items counted as missing because they were not counted.
    pub missing: usize,
    /// The corrections posting would make.
    pub lines: Vec<CountLine>,
}

impl CountReview {
    /// Why the count cannot be posted yet, if it cannot.
    pub fn blocker(&self, decided: bool) -> Option<String> {
        if self.counted == 0 && self.count_again.is_empty() {
            return Some("Count at least one item first.".into());
        }
        if !self.count_again.is_empty() {
            return Some(format!(
                "{} changed in the app after you counted {} (a bill, return, or vendor bill). Count {} again: {}.",
                items(self.count_again.len()),
                if self.count_again.len() == 1 { "it" } else { "them" },
                if self.count_again.len() == 1 { "it" } else { "them" },
                some_names(&self.count_again)
            ));
        }
        if let Some(name) = self.no_cost.first() {
            return Some(format!(
                "{name} has no cost price yet, so the pieces found cannot be valued. Add them through Opening stock or a vendor bill, or type the app's figure for now."
            ));
        }
        if self.not_counted > 0 && !decided {
            return Some(format!("Choose what to do with the {} you did not count.", items(self.not_counted)));
        }
        None
    }

    /// Whether posting changes any stock.
    pub fn changes_stock(&self) -> bool {
        !self.lines.is_empty()
    }
}

/// `1 item`, `3 items`
pub fn items(n: usize) -> String {
    if n == 1 { "1 item".into() } else { format!("{n} items") }
}

fn some_names(names: &[String]) -> String {
    match names.len() {
        0..=3 => names.join(", "),
        n => format!("{} and {} more", names[..3].join(", "), n - 3),
    }
}

impl FullCount {
    /// What posting would do. `missing` says whether the items not counted are not on the
    /// shelf (`Some(true)`) or are left as they are (`Some(false)`); `None` until the owner
    /// decides, which corrects nothing for them.
    pub fn review(&self, missing: Option<bool>) -> CountReview {
        let mut r = CountReview { items: self.items.len(), ..Default::default() };
        for it in &self.items {
            match it.state {
                CountState::Changed => r.count_again.push(it.display_name()),
                CountState::NotCounted if it.on_hand.is_positive() => {
                    r.not_counted += 1;
                    r.not_counted_value += it.on_hand.times(it.unit_cost);
                    if missing == Some(true) {
                        r.missing += 1;
                        r.fewer += 1;
                        r.qty_down += it.on_hand;
                        r.value_down += it.on_hand.times(it.unit_cost);
                        r.lines.push(CountLine { variant_id: it.variant_id, expected: it.on_hand, counted: Qty::ZERO });
                    }
                }
                CountState::NotCounted => r.below_zero += 1,
                CountState::Counted => {
                    r.counted += 1;
                    let (Some(counted), Some(expected), Some(d)) = (it.counted, it.counted_against, it.change()) else { continue };
                    if d.is_zero() {
                        continue;
                    }
                    if d.is_positive() {
                        if it.unit_cost.is_zero() {
                            r.no_cost.push(it.display_name());
                        }
                        r.more += 1;
                        r.qty_up += d;
                        r.value_up += d.times(it.unit_cost);
                    } else {
                        r.fewer += 1;
                        r.qty_down += -d;
                        r.value_down += (-d).times(it.unit_cost);
                    }
                    r.lines.push(CountLine { variant_id: it.variant_id, expected, counted });
                }
            }
        }
        r
    }
}

/// What a posted count did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullCountResult {
    pub scope: CountScope,
    pub items: usize,
    pub counted: usize,
    /// Not counted, and corrected to zero as missing.
    pub missing: usize,
    /// Not counted, and left as they were.
    pub left: usize,
    /// The stock correction; `None` when every count matched.
    pub adjustment: Option<AdjustResult>,
}

struct Head {
    id: i64,
    scope: CountScope,
    started_at: String,
    started_by: String,
}

fn open_head(conn: &Connection) -> StoreResult<Option<Head>> {
    Ok(conn
        .query_row(
            "SELECT c.id, c.scope, c.section, c.started_at, COALESCE(u.name, '') FROM stock_counts c LEFT JOIN users u ON u.id = c.started_by WHERE c.status = 'counting'",
            [],
            |r| Ok(Head { id: r.get(0)?, scope: CountScope::from_parts(&r.get::<_, String>(1)?, r.get(2)?), started_at: r.get(3)?, started_by: r.get(4)? }),
        )
        .optional()?)
}

/// The open count, if it is `count_id`.
fn head(conn: &Connection, count_id: i64) -> StoreResult<Head> {
    match open_head(conn)? {
        Some(h) if h.id == count_id => Ok(h),
        _ => invalid("This count is no longer open. It was finished or discarded; start a new count to count again."),
    }
}

/// Every size and colour with stock other than zero in `scope`, and every item counted on
/// count `count_id` wherever it is now; or only `variant_id`, whatever its stock and item.
fn load_items(conn: &Connection, count_id: i64, scope: &CountScope, variant_id: Option<i64>) -> StoreResult<Vec<CountItem>> {
    let filter = if variant_id.is_some() { "v.id = ?2" } else { "(l.variant_id IS NOT NULL OR COALESCE(s.qty, 0) <> 0)" };
    let sql = format!(
        "SELECT v.id, p.name, v.size, v.color, v.sku, p.item, p.unit,
                COALESCE(s.qty, 0), COALESCE(s.value, 0), COALESCE(s.last_unit_cost, 0), l.expected, l.counted,
                CASE WHEN v.newer_id IS NOT NULL OR EXISTS(SELECT 1 FROM variants w WHERE w.newer_id = v.id) THEN v.price ELSE 0 END
         FROM variants v
         JOIN products p ON p.id = v.product_id
         LEFT JOIN stock_balances s ON s.variant_id = v.id
         LEFT JOIN stock_count_lines l ON l.variant_id = v.id AND l.count_id = ?1
         WHERE {filter}
         ORDER BY trim(p.item) = '', lower(trim(p.item)), lower(p.name), p.id, v.id"
    );
    let mut st = conn.prepare(&sql)?;
    let map = |r: &rusqlite::Row| -> rusqlite::Result<(CountItem, bool)> {
        let on_hand = Qty(r.get(7)?);
        let pos = StockPosition { qty: on_hand, value: Paise(r.get(8)?), last_unit_cost: Paise(r.get(9)?) };
        let counted_against: Option<Qty> = r.get::<_, Option<i64>>(10)?.map(Qty);
        let counted: Option<Qty> = r.get::<_, Option<i64>>(11)?.map(Qty);
        let state = match counted_against {
            None => CountState::NotCounted,
            Some(e) if e == on_hand => CountState::Counted,
            Some(_) => CountState::Changed,
        };
        let item = CountItem {
            variant_id: r.get(0)?,
            product_name: r.get(1)?,
            size: r.get(2)?,
            color: r.get(3)?,
            sku: r.get(4)?,
            item: r.get(5)?,
            unit: r.get(6)?,
            own_price: Paise(r.get(12)?),
            on_hand,
            unit_cost: pos.unit_cost(),
            counted,
            counted_against,
            state,
        };
        Ok((item, counted_against.is_some()))
    };
    let rows = match variant_id {
        Some(v) => st.query_map(params![count_id, v], map)?.collect::<Result<Vec<_>, _>>()?,
        None => st.query_map(params![count_id], map)?.collect::<Result<Vec<_>, _>>()?,
    };
    Ok(rows.into_iter().filter(|(it, has_line)| variant_id.is_some() || *has_line || scope.includes(&it.item)).map(|(it, _)| it).collect())
}

fn load_count(conn: &Connection, count_id: i64) -> StoreResult<FullCount> {
    let h = head(conn, count_id)?;
    let items = load_items(conn, h.id, &h.scope, None)?;
    Ok(FullCount { id: h.id, scope: h.scope, started_at: h.started_at, started_by: h.started_by, items })
}

fn one_item(conn: &Connection, count_id: i64, variant_id: i64) -> StoreResult<CountItem> {
    match load_items(conn, count_id, &CountScope::Shop, Some(variant_id))?.pop() {
        Some(it) => Ok(it),
        None => Err(crate::StoreError::NotFound("Item".into())),
    }
}

/// Refuses a piece of another item, so a piece on the wrong shelf is never taken for
/// all of that item's stock.
fn check_in_scope(scope: &CountScope, it: &CountItem) -> StoreResult<()> {
    if scope.includes(&it.item) || it.counted.is_some() {
        return Ok(());
    }
    let name = it.display_name();
    let theirs = CountScope::Item(it.item.clone()).phrase();
    invalid(format!(
        "{name} belongs to {theirs}, so it is counted there, not in {}. Put it back on its own shelf, or change its item in Products if it belongs in {}.",
        scope.phrase(),
        scope.phrase()
    ))
}

fn save_line(conn: &Connection, count_id: i64, it: &CountItem, counted: Qty) -> StoreResult<()> {
    conn.execute(
        "INSERT INTO stock_count_lines(count_id, variant_id, expected, counted, counted_at) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(count_id, variant_id) DO UPDATE SET expected = excluded.expected, counted = excluded.counted, counted_at = excluded.counted_at",
        params![count_id, it.variant_id, it.on_hand.0, counted.0, now_string()],
    )?;
    Ok(())
}

impl Store {
    /// The choices for a new count: the whole shop first, then each item with stock in the
    /// app, then the products with no item, each with how many items the app expects.
    pub fn count_scopes(&self) -> StoreResult<Vec<ScopeChoice>> {
        let mut st = self.conn().prepare(
            "SELECT p.item, s.qty, s.value FROM stock_balances s
             JOIN variants v ON v.id = s.variant_id JOIN products p ON p.id = v.product_id
             WHERE s.qty <> 0",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(2)?)))?.collect::<Result<Vec<_>, _>>()?;
        // Items by their letters, whatever the capitals; each takes the list's spelling, or
        // the one most of its products use.
        let mut by_key: BTreeMap<String, (BTreeMap<String, usize>, usize, Paise)> = BTreeMap::new();
        let (mut all_items, mut all_value) = (0, Paise::ZERO);
        for (section, value) in rows {
            let value = Paise(value.max(0));
            let e = by_key.entry(detail_key(&section)).or_default();
            *e.0.entry(section.trim().to_string()).or_default() += 1;
            e.1 += 1;
            e.2 += value;
            all_items += 1;
            all_value += value;
        }
        let mut out = vec![ScopeChoice { scope: CountScope::Shop, items: all_items, value: all_value }];
        let mut none = None;
        for (key, (spellings, items, value)) in by_key {
            if key.is_empty() {
                none = Some(ScopeChoice { scope: CountScope::Item(String::new()), items, value });
                continue;
            }
            let most_used = spellings.iter().max_by_key(|(_, n)| **n).map(|(s, _)| s.clone()).unwrap_or_default();
            let name = self.listed_value(Detail::Item, &most_used)?.unwrap_or(most_used);
            out.push(ScopeChoice { scope: CountScope::Item(name), items, value });
        }
        out.extend(none);
        Ok(out)
    }

    /// The count that is open, if any.
    pub fn open_full_count(&self) -> StoreResult<Option<FullCount>> {
        match open_head(self.conn())? {
            Some(h) => Ok(Some(load_count(self.conn(), h.id)?)),
            None => Ok(None),
        }
    }

    /// Starts counting `scope`. Only one count is open at a time.
    pub fn start_full_count(&mut self, owner: &User, scope: &CountScope) -> StoreResult<FullCount> {
        require_owner(owner)?;
        self.tx(|tx| {
            if let Some(h) = open_head(tx)? {
                return invalid(format!("The count of {} is still open. Finish or discard it before starting another.", h.scope.phrase()));
            }
            let listed = load_items(tx, 0, scope, None)?.len();
            if listed == 0 {
                return invalid(format!("The app has nothing in stock in {}, so there is nothing to count.", scope.phrase()));
            }
            let (kind, section) = scope.parts();
            tx.execute(
                "INSERT INTO stock_counts(scope, section, started_at, started_by) VALUES (?1, ?2, ?3, ?4)",
                params![kind, section, now_string(), owner.id],
            )?;
            let id = tx.last_insert_rowid();
            audit(tx, Some(owner.id), "stock.count.start", "stock_count", Some(id), &format!("Count of {} started with {} on the list", scope.phrase(), items(listed)))?;
            load_count(tx, id)
        })
    }

    /// One more piece of a scanned item. An item counted before something changed its stock
    /// starts again at one. Goods sold by the metre are typed, not scanned.
    pub fn count_piece(&mut self, owner: &User, count_id: i64, variant_id: i64) -> StoreResult<CountItem> {
        require_owner(owner)?;
        self.tx(|tx| {
            let h = head(tx, count_id)?;
            let it = one_item(tx, count_id, variant_id)?;
            check_in_scope(&h.scope, &it)?;
            if it.by_metre() {
                return invalid(format!("{} is sold by the metre. Type how many metres are left on its row.", it.display_name()));
            }
            let counted = match (it.state, it.counted) {
                (CountState::Counted, Some(c)) => c + Qty::ONE,
                _ => Qty::ONE,
            };
            save_line(tx, count_id, &it, counted)?;
            one_item(tx, count_id, variant_id)
        })
    }

    /// Sets how many of an item were counted, or (`None`) takes it off the count.
    pub fn set_count(&mut self, owner: &User, count_id: i64, variant_id: i64, counted: Option<Qty>) -> StoreResult<CountItem> {
        require_owner(owner)?;
        self.tx(|tx| {
            let h = head(tx, count_id)?;
            let it = one_item(tx, count_id, variant_id)?;
            match counted {
                None => {
                    tx.execute("DELETE FROM stock_count_lines WHERE count_id = ?1 AND variant_id = ?2", params![count_id, variant_id])?;
                }
                Some(q) => {
                    let name = it.display_name();
                    if q.0 < 0 {
                        return invalid(format!("The count for {name} cannot be below zero"));
                    }
                    if !it.by_metre() && !q.is_whole() {
                        return invalid(format!("Count {name} in whole pieces"));
                    }
                    check_in_scope(&h.scope, &it)?;
                    save_line(tx, count_id, &it, q)?;
                }
            }
            one_item(tx, count_id, variant_id)
        })
    }

    /// Posts the count as one stock correction (reason Shelf count) and closes it. `missing`
    /// says what happens to items not counted; it must be given when there are any. When
    /// every count matches, the count closes without a correction.
    pub fn post_full_count(&mut self, owner: &User, count_id: i64, missing: Option<bool>, note: &str) -> StoreResult<FullCountResult> {
        require_owner(owner)?;
        let day = today();
        self.tx(|tx| {
            let count = load_count(tx, count_id)?;
            let review = count.review(missing);
            if let Some(why) = review.blocker(missing.is_some()) {
                return invalid(why);
            }
            let mut doc_note = format!("Count of {}", count.scope.phrase());
            if !note.trim().is_empty() {
                doc_note.push_str(": ");
                doc_note.push_str(note.trim());
            }
            let adjustment = if review.changes_stock() {
                let names = check_lines(tx, &review.lines, AdjustReason::Count)?;
                Some(apply_adjustment(tx, owner, &review.lines, &names, AdjustReason::Count, &doc_note, day)?)
            } else {
                None
            };
            tx.execute(
                "UPDATE stock_counts SET status = 'posted', finished_at = ?1, finished_by = ?2, adjustment_id = ?3 WHERE id = ?4",
                params![now_string(), owner.id, adjustment.as_ref().map(|a| a.id), count_id],
            )?;
            let left = review.not_counted - review.missing + review.below_zero;
            let mut detail = format!("Count of {}: {} of {} counted", count.scope.phrase(), review.counted, items(review.items));
            if review.missing > 0 {
                detail.push_str(&format!(", {} not counted taken as missing", items(review.missing)));
            }
            if left > 0 {
                detail.push_str(&format!(", {} not counted left as they were", items(left)));
            }
            match &adjustment {
                Some(a) => detail.push_str(&format!("; stock corrected in {}", a.number)),
                None => detail.push_str("; everything matched"),
            }
            audit(tx, Some(owner.id), "stock.count", "stock_count", Some(count_id), &detail)?;
            Ok(FullCountResult { scope: count.scope, items: review.items, counted: review.counted, missing: review.missing, left, adjustment })
        })
    }

    /// Throws the count away; stock does not change. Returns how many items had been counted.
    pub fn discard_full_count(&mut self, owner: &User, count_id: i64) -> StoreResult<usize> {
        require_owner(owner)?;
        self.tx(|tx| {
            let h = head(tx, count_id)?;
            let counted: i64 = tx.query_row("SELECT COUNT(*) FROM stock_count_lines WHERE count_id = ?1", [count_id], |r| r.get(0))?;
            tx.execute("UPDATE stock_counts SET status = 'discarded', finished_at = ?1, finished_by = ?2 WHERE id = ?3", params![now_string(), owner.id, count_id])?;
            audit(tx, Some(owner.id), "stock.count.discard", "stock_count", Some(count_id), &format!("Count of {} discarded with {} counted; stock not changed", h.scope.phrase(), items(counted as usize)))?;
            Ok(counted as usize)
        })
    }
}
