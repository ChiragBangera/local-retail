//! Scheduled sales (Promotion PRD §5.1, §13–§15; PRD §24 "promotion data foundations"): the
//! owner plans a sale for every customer, "20% off Sarees, 1 to 5 November", checks it item
//! by item against the safe price, and approves it. Between its days it applies by itself at
//! the counter; each bill line keeps the sale, the version of its terms, and the sale's part
//! of the line's discount, apart from any counter discount.
//!
//! Rules, all deterministic:
//! - A line takes the live sale that gives it the most off when several match.
//! - A line whose sale price would fall below its safe price today, or whose cost is not
//!   known, is left out of the sale, and the counter says why; a sale never loses money on
//!   an item without the owner deciding at the counter.
//! - Unless the sale allows it, a counter discount on the line, or a discount on the whole
//!   bill, keeps the sale off that line (the counter says so) rather than adding up unseen.
//! - Changing a sale's days or terms makes a new version; bills keep the version they used.
//!   Pausing or ending stops it applying from then on; past bills never change.
//! - Returns take back exactly what the line was paid, sale included.
//!
//! Clearing old stock (Promotion PRD §5.7, §11.1–§11.2) is a sale on chosen sizes and colours
//! from Slow stock, each with its own share off: the most, up to the owner's limit and in
//! steps of 5%, that keeps it at or above its safe price, or none yet ("do not discount
//! yet"). It has a day to review it, keeps each item's stock and value when approved, and
//! says how much of that old stock has gone. Going deeper is a new version of the same sale.

use std::collections::HashSet;

use retail_domain::gst::TaxRule;
use retail_domain::money::div_round;
use retail_domain::{Paise, Qty};
use rusqlite::{Connection, OptionalExtension, params};
use time::Date;

use crate::clock::{display_date, fmt_date, now_string, parse_date, today};
use crate::cuts::{ItemCut, detail_key};
use crate::details::Detail;
use crate::posting::{audit, load_position};
use crate::sales::{Cart, CartDiscount};
use crate::setup::{User, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaleOff {
    /// Basis points off the listed price (2000 = 20%).
    Percent(i64),
    /// Paise off each piece (or metre).
    Amount(Paise),
    /// Buy X get Y free (Promotion PRD §5.2): this many pieces free in every group of the
    /// sale's `min_pieces` (Buy 2 get 1 free is 1 free in groups of 3). The cheapest pieces
    /// are the free ones; their value is spread over the offer's pieces on the bill as one
    /// share off each, so a return gives back what was paid for the piece.
    Free(i64),
    /// A combo's price for one piece of each of its parts (see `combos`).
    Combo(Paise),
}

/// One size or colour in a sale on chosen items, with its own share off (basis points).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SaleItem {
    pub variant_id: i64,
    pub off_bps: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaleScope {
    All,
    /// Every product of one item from the Item list (every Kurti, whatever its brand).
    Item(String),
    /// Sales made before section and category were dropped (2026-11-21); still applied and
    /// shown, never offered for a new sale.
    Section(String),
    Category(String),
    Brand(String),
    /// Chosen sizes and colours, such as old stock to clear; the sale's own share off is the
    /// most any of them has.
    Items(Vec<SaleItem>),
    /// A combo's parts: one piece of each makes a set (see `combos`).
    Combo(Vec<crate::combos::ComboPart>),
}

impl SaleScope {
    fn kind(&self) -> &'static str {
        match self {
            SaleScope::All => "all",
            SaleScope::Item(_) => "item",
            SaleScope::Section(_) => "section",
            SaleScope::Category(_) => "category",
            SaleScope::Brand(_) => "brand",
            SaleScope::Items(_) => "items",
            SaleScope::Combo(_) => "combo",
        }
    }
    fn value(&self) -> &str {
        match self {
            SaleScope::All | SaleScope::Items(_) | SaleScope::Combo(_) => "",
            SaleScope::Item(v) | SaleScope::Section(v) | SaleScope::Category(v) | SaleScope::Brand(v) => v,
        }
    }
    fn detail(&self) -> Option<Detail> {
        match self {
            SaleScope::All | SaleScope::Items(_) | SaleScope::Combo(_) => None,
            SaleScope::Item(_) => Some(Detail::Item),
            SaleScope::Section(_) => Some(Detail::Section),
            SaleScope::Category(_) => Some(Detail::Category),
            SaleScope::Brand(_) => Some(Detail::Brand),
        }
    }
}

/// What the owner plans: the sale's name, days, how much off, on what, and whether a counter
/// discount may be added on top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleTerms {
    pub name: String,
    pub starts: Date,
    pub ends: Date,
    pub off: SaleOff,
    pub scope: SaleScope,
    pub stack: bool,
    /// The day the owner means to look at how the sale is going, between its first and last
    /// days (Promotion PRD §11.2).
    pub review: Option<Date>,
    /// Multi-buy (Promotion PRD §5.2): the sale's share off goes on only when a bill has at
    /// least this many of its pieces ("buy 3 or more, 10% off each"); 1 for every piece.
    pub min_pieces: i64,
    /// Spend threshold (Promotion PRD §5.2): the sale goes on only when the bill's pieces in
    /// it come to at least this much at their listed prices; zero for any amount.
    pub min_spend: Paise,
    /// The rest of the owner's plan for it (Phase 3 sale planner).
    pub plan: SalePlan,
}

/// What the owner plans for a sale beyond its share off and its scope.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SalePlan {
    /// Notes kept with a set or sale (Promotion PRD §5.5): the occasion, colours that go
    /// together, how to show it. Shown to the owner and cashier; not printed on the bill.
    pub note: String,
    /// The vendor paying part of the sale's discount (Promotion PRD §6, §9); None for none.
    pub vendor: Option<VendorShare>,
    /// A clearance sale going deeper from a later day (Promotion PRD §11.2); None for none.
    pub step: Option<MarkdownStep>,
    /// On approving a clearance sale: stop reordering its items' products (Promotion PRD §5.7).
    /// Not kept with the sale; the products keep it.
    pub stop_reorder: bool,
    /// What the owner plans the sale to give away in all (Promotion PRD §11.3); zero for none.
    /// A warning only: the sale goes on past it.
    pub budget: Paise,
}

/// A markdown planned ahead: from `from`, each item gets the most off up to `most_bps` that
/// keeps it at or above its safe price as it stood when the sale was approved, and never less
/// than it had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarkdownStep {
    pub from: Date,
    pub most_bps: i64,
}

/// A vendor's part of a sale's discount: a share of what the sale takes off, up to an amount.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VendorShare {
    pub vendor_id: i64,
    /// Basis points of the sale's discount (5000 is half).
    pub share_bps: i64,
    /// The most the vendor pays for the whole sale; zero for no limit.
    pub cap: Paise,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaleState {
    Scheduled,
    Live,
    Paused,
    Over,
}

impl SaleState {
    pub fn label(self) -> &'static str {
        match self {
            SaleState::Scheduled => "Starts later",
            SaleState::Live => "On now",
            SaleState::Paused => "Paused",
            SaleState::Over => "Over",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Campaign {
    pub id: i64,
    pub version: i64,
    pub terms: SaleTerms,
    /// The words customers and cashiers see: "20% off Sarees, 01 Nov to 05 Nov 2026".
    pub words: String,
    pub state: SaleState,
    pub approved_by: String,
    /// The day the owner last kept it as it was at a review.
    pub reviewed_on: Option<Date>,
}

impl Campaign {
    /// On now, its review day has come, and the owner has not looked at it since.
    pub fn review_due(&self) -> bool {
        self.state == SaleState::Live && self.terms.review.is_some_and(|r| r <= today() && self.reviewed_on.is_none_or(|d| d < r))
    }
}

/// A size or colour that could go in a sale to clear old stock (Promotion PRD §5.7, §11.1),
/// with the share off suggested for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClearanceItem {
    pub variant_id: i64,
    pub product_id: i64,
    pub name: String,
    pub brand: String,
    pub size: String,
    pub color: String,
    pub metres: bool,
    /// In the shop now, and its value at cost.
    pub qty: Qty,
    pub value: Paise,
    pub price: Paise,
    /// Days since it last sold, or since it came in when it never sold.
    pub days_unsold: i64,
    pub never_sold: bool,
    /// The most off, up to the sale's most and in steps of 5% below it, that keeps the sale
    /// price at or above the safe price; 0 when it is better not discounted yet (`hold`).
    pub off_bps: i64,
    /// The price at that share off, and the safe price there (at full price when held).
    pub sale_price: Paise,
    pub safe: Paise,
    /// Why it stays out for now, when `off_bps` is 0.
    pub hold: String,
}

/// How much of a clearance sale's old stock has gone (Promotion PRD §17.1 "Old stock
/// cleared").
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cleared {
    /// The sale's items when it was first approved: pieces (or metres) and value at cost.
    pub start_qty: Qty,
    pub start_value: Paise,
    /// Those items still in the shop now.
    pub left_qty: Qty,
    pub left_value: Paise,
}

impl Cleared {
    /// The share of the starting value at cost that has gone, in basis points (0 to 10,000).
    pub fn cleared_bps(&self) -> i64 {
        if self.start_value.0 <= 0 {
            return 0;
        }
        let gone = (self.start_value - self.left_value).0.clamp(0, self.start_value.0);
        (gone as i128 * 10_000 / self.start_value.0 as i128) as i64
    }
}

/// What a sale would cover today, for the owner's check before approving.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaleCheck {
    /// Sizes and colours in it (with stock or not), and the stock in it now.
    pub variants: i64,
    pub pieces: Qty,
    /// That stock at its listed prices, and at cost.
    pub listed: Paise,
    pub at_cost: Paise,
    /// What it would give off if all of that stock sold in the sale.
    pub off_if_all_sold: Paise,
    /// Left out because the sale price would be below the safe price: name, price, sale
    /// price, safe price.
    pub below_safe: Vec<(String, Paise, Paise, Paise)>,
    /// Left out because no cost is known.
    pub no_cost: Vec<String>,
    /// For a clearance sale going deeper later: the sizes and colours that would go deeper on
    /// that day at today's costs, and what all its stock would then give off.
    pub step_deeper: i64,
    pub step_off_if_all_sold: Paise,
}

/// A sale on one bill line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedSale {
    pub campaign_id: i64,
    pub version: i64,
    pub name: String,
    /// The sale's part of the line's discount.
    pub amount: Paise,
}

/// What the sales do to one line: the sale applied, and a note for the counter ("Diwali
/// sale: 20% off", or why a matching sale is not applied).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LineSale {
    pub applied: Option<AppliedSale>,
    pub note: String,
    /// The customer's price list, on a line not in a sale (see `price_lists`).
    pub list: Option<crate::price_lists::AppliedList>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaleResults {
    pub bills: i64,
    pub pieces: Qty,
    pub listed: Paise,
    /// The sale's part of the discount, and the counter discounts on top.
    pub sale_off: Paise,
    pub taxable: Paise,
    pub cost: Paise,
    pub returned: Qty,
}

impl SaleResults {
    pub fn profit(&self) -> Paise {
        self.taxable - self.cost
    }
}

fn off_words(off: SaleOff) -> String {
    match off {
        SaleOff::Percent(b) => format!("{}% off", retail_domain::gst::pct(b)),
        SaleOff::Amount(p) => format!("{} off each", p.format_inr().trim_end_matches(".00")),
        SaleOff::Free(y) => format!("{y} free"),
        SaleOff::Combo(p) => format!("combo price {}", p.format_inr().trim_end_matches(".00")),
    }
}

/// What the sale gives, in words, for other modules.
pub(crate) fn deal_in_words(t: &SaleTerms) -> String {
    deal_words(t)
}

/// A piece's price in the sale at the worst share it can get (see `worst_off`), for other
/// modules.
pub(crate) fn worst_piece_price(t: &SaleTerms, variant_id: i64, price: Paise) -> Paise {
    sale_piece_price(worst_off(t, variant_id), price)
}

/// What the sale gives, in words: "10% off", or "buy 2 get 1 free".
fn deal_words(t: &SaleTerms) -> String {
    match t.off {
        SaleOff::Free(y) => format!("buy {} get {y} free", t.min_pieces - y),
        off => off_words(off),
    }
}

/// The share off a sale gives one item at worst, to check against the safe price before it
/// is approved: Buy 2 get 1 free is a third off when all three pieces cost the same.
fn worst_off(t: &SaleTerms, variant_id: i64) -> SaleOff {
    match t.off {
        SaleOff::Free(y) => SaleOff::Percent(y * 10_000 / t.min_pieces.max(1)),
        // A combo is checked set by set (`Store::combo_check`), not piece by piece.
        SaleOff::Combo(_) => SaleOff::Amount(Paise::ZERO),
        _ => item_off(t, variant_id),
    }
}

/// "20% off Sarees, 01 Nov 2026 to 05 Nov 2026; no other discount on these items".
pub fn terms_words(t: &SaleTerms, scope_name: &str) -> String {
    let on = match &t.scope {
        SaleScope::All => "everything".to_string(),
        SaleScope::Item(_) => format!("every {scope_name}"),
        SaleScope::Section(_) => format!("the {scope_name} section"),
        SaleScope::Category(_) => scope_name.to_string(),
        SaleScope::Brand(_) => format!("{scope_name} brand"),
        SaleScope::Items(_) => scope_name.to_string(),
        SaleScope::Combo(parts) => crate::combos::parts_words(parts),
    };
    let when = if t.starts == t.ends { format!("on {}", display_date(t.starts)) } else { format!("{} to {}", display_date(t.starts), display_date(t.ends)) };
    let stack = if t.stack { "counter discounts may be added" } else { "no other discount on these items" };
    let off = match (&t.scope, t.off) {
        (SaleScope::Items(items), SaleOff::Percent(_)) if items.iter().any(|i| SaleOff::Percent(i.off_bps) != t.off) => format!("Up to {}", off_words(t.off)),
        (_, SaleOff::Percent(_)) => off_words(t.off),
        (_, SaleOff::Amount(p)) => format!("{} off each piece of", p.format_inr().trim_end_matches(".00")),
        (_, SaleOff::Combo(p)) => {
            let when = if t.starts == t.ends { format!("on {}", display_date(t.starts)) } else { format!("{} to {}", display_date(t.starts), display_date(t.ends)) };
            return format!("{on} for {} (one of each), {when}; {stack}", p.format_inr().trim_end_matches(".00"));
        }
        (_, SaleOff::Free(y)) => {
            let buy = t.min_pieces - y;
            let on = match &t.scope {
                SaleScope::All => "anything".to_string(),
                _ => on.clone(),
            };
            let when = if t.starts == t.ends { format!("on {}", display_date(t.starts)) } else { format!("{} to {}", display_date(t.starts), display_date(t.ends)) };
            return format!("Buy {buy} get {y} free on {on} (the cheapest free), {when}; {stack}");
        }
    };
    let on = match t.plan.step {
        Some(st) => format!("{on}, then up to {}% from {}", retail_domain::gst::pct(st.most_bps), display_date(st.from)),
        None => on,
    };
    let buy = match (t.min_pieces > 1, t.min_spend.0 > 0) {
        (true, true) => format!(" when buying {} or more worth {} or more", t.min_pieces, t.min_spend.format_inr().trim_end_matches(".00")),
        (true, false) => format!(" when buying {} or more", t.min_pieces),
        (false, true) => format!(" when the bill has {} or more of it", t.min_spend.format_inr().trim_end_matches(".00")),
        _ => String::new(),
    };
    format!("{off} {on}{buy}, {when}; {stack}")
}

/// The settings that make the safe price: minimum margin and allowance.
pub(crate) fn pricing_settings(conn: &Connection) -> StoreResult<(i64, Paise)> {
    pricing(conn)
}

/// The GST rate for one piece of a variant sold at `unit_price`.
pub(crate) fn gst_rate_at(conn: &Connection, variant_id: i64, unit_price: Paise) -> StoreResult<i64> {
    rate_for(conn, variant_id, unit_price)
}

fn pricing(conn: &Connection) -> StoreResult<(i64, Paise)> {
    let get = |k: &str, d: i64| -> StoreResult<i64> { Ok(conn.query_row("SELECT value FROM settings WHERE key = ?1", [k], |r| r.get::<_, String>(0)).optional()?.and_then(|v| v.parse().ok()).unwrap_or(d)) };
    Ok((get("pricing.min_margin_bps", 1_000)?, Paise(get("pricing.allowance_paise", 0)?)))
}

/// The GST rate for one piece of a variant at a price, for the safe price (tax included).
fn rate_for(conn: &Connection, variant_id: i64, unit_price: Paise) -> StoreResult<i64> {
    let hsn: String = conn.query_row("SELECT p.hsn FROM variants v JOIN products p ON p.id = v.product_id WHERE v.id = ?1", [variant_id], |r| r.get(0))?;
    let scheme = crate::setup::load_company(conn)?.scheme;
    Ok(scheme.margin_rate_bps(rate_in(&crate::setup::load_rules(conn)?, &hsn, unit_price)))
}

fn rate_in(rules: &[TaxRule], hsn: &str, unit_price: Paise) -> i64 {
    let hsn = hsn.to_string();
    let input = retail_domain::sale::SaleInput {
        date: today(),
        supply: retail_domain::gst::SupplyKind::IntraState,
        charges_gst: true,
        lines: vec![retail_domain::sale::SaleLineInput { hsn, unit_price, qty: Qty::ONE, discount: retail_domain::sale::LineDiscount::None, rate_override_bps: None }],
        bill_discount: Paise::ZERO,
    };
    retail_domain::sale::compute_sale(&input, rules).map(|r| r.lines[0].rate_bps).unwrap_or(500)
}

/// What a sale takes off one size or colour: its own share in a sale on chosen items,
/// otherwise the sale's terms.
fn item_off(t: &SaleTerms, variant_id: i64) -> SaleOff {
    match &t.scope {
        SaleScope::Items(items) => items.iter().find(|i| i.variant_id == variant_id).map(|i| SaleOff::Percent(i.off_bps)).unwrap_or(t.off),
        _ => t.off,
    }
}

/// The terms as kept: a sale on chosen items is as much off as its deepest item, so its
/// words never promise more than any item gets.
fn settle(t: &SaleTerms) -> SaleTerms {
    let mut t = t.clone();
    if let (SaleScope::Items(items), SaleOff::Percent(_)) = (&t.scope, t.off) {
        if let Some(top) = items.iter().map(|i| i.off_bps).max() {
            t.off = SaleOff::Percent(top);
        }
    }
    t
}

/// The safe-price settings and tax rules, loaded once to suggest a share off for many items.
struct Floors {
    margin: i64,
    allowance: Paise,
    rules: Vec<TaxRule>,
    scheme: retail_domain::gst::GstScheme,
}

impl Floors {
    fn load(conn: &Connection) -> StoreResult<Self> {
        let (margin, allowance) = pricing(conn)?;
        Ok(Floors { margin, allowance, rules: crate::setup::load_rules(conn)?, scheme: crate::setup::load_company(conn)?.scheme })
    }

    /// The safe price for a piece that costs `cost` when it sells for `each` (the GST rate
    /// can depend on the price).
    fn safe(&self, cost: Paise, hsn: &str, each: Paise) -> Paise {
        retail_domain::pricing::floor_incl(cost, self.allowance, self.margin, self.scheme.margin_rate_bps(rate_in(&self.rules, hsn, each)))
    }

    /// The most off up to `most`, trying `most` and then each 5% below it, that keeps the
    /// price at or above the safe price: the share, the sale price, and the safe price there.
    /// None fits: 0, the full price, and the safe price at it.
    fn suggest(&self, cost: Paise, hsn: &str, price: Paise, most: i64) -> (i64, Paise, Paise) {
        let mut step = most;
        while step > 0 {
            let each = sale_piece_price(SaleOff::Percent(step), price);
            let safe = self.safe(cost, hsn, each);
            if each >= safe {
                return (step, each, safe);
            }
            step = if step % 500 == 0 { step - 500 } else { step / 500 * 500 };
        }
        (0, price, self.safe(cost, hsn, price))
    }

    /// One clearance candidate with its suggestion, from what is known about it.
    fn item(&self, conn: &Connection, base: ClearanceItem, on_sale: bool, most: i64) -> StoreResult<ClearanceItem> {
        let (product_id, price, hsn): (i64, i64, String) =
            conn.query_row("SELECT v.product_id, v.price, p.hsn FROM variants v JOIN products p ON p.id = v.product_id WHERE v.id = ?1", [base.variant_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let price = Paise(price);
        let cost = load_position(conn, base.variant_id)?.unit_cost();
        let mut out = ClearanceItem { product_id, price, sale_price: price, ..base };
        if !on_sale {
            out.hold = "Not on sale: you stopped selling it in Products".into();
        } else if cost.0 <= 0 {
            out.hold = "No cost known to check the price".into();
        } else {
            let (off, each, safe) = self.suggest(cost, &hsn, price, most);
            out.off_bps = off;
            out.sale_price = each;
            out.safe = safe;
            if off == 0 {
                out.hold = if price < safe {
                    format!("Do not discount: already below its safe price {}", safe.format_inr())
                } else {
                    let room = ((price - safe).0 as i128 * 100 / price.0.max(1) as i128) as i64;
                    let room = if room < 1 { "less than 1%".to_string() } else { format!("{room}%") };
                    format!("Do not discount yet: only {room} above its safe price {}", safe.format_inr())
                };
            }
        }
        Ok(out)
    }
}

/// Days since a size or colour last sold on a bill (not cancelled), or since it first came in
/// when it never sold (as Slow stock counts them), and whether it ever sold.
fn unsold_days(conn: &Connection, variant_id: i64, day: Date) -> StoreResult<(i64, bool)> {
    let last: Option<String> = conn.query_row(
        "SELECT MAX(i.date) FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id WHERE i.status = 'final' AND l.variant_id = ?1",
        [variant_id],
        |r| r.get(0),
    )?;
    if let Some(d) = last {
        return Ok(((day - parse_date(&d)?).whole_days(), true));
    }
    let first: Option<String> = conn.query_row(
        "SELECT COALESCE(MIN(CASE WHEN kind IN ('purchase', 'opening') THEN d END), MIN(d)) FROM (
            SELECT m.kind, COALESCE((SELECT MIN(j.date) FROM journals j WHERE j.doc_type = m.doc_type AND j.doc_id = m.doc_id), substr(m.at, 1, 10)) AS d
            FROM stock_movements m WHERE m.variant_id = ?1)",
        [variant_id],
        |r| r.get(0),
    )?;
    Ok((first.and_then(|d| parse_date(&d).ok()).map(|d| (day - d).whole_days()).unwrap_or(0), false))
}

fn parts_of(conn: &Connection, id: i64, version: i64) -> StoreResult<Vec<crate::combos::ComboPart>> {
    let mut st = conn.prepare("SELECT part_no, kind, name FROM campaign_parts WHERE campaign_id = ?1 AND version = ?2 ORDER BY part_no")?;
    let rows: Vec<(i64, String, String)> = st.query_map([id, version], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
    let mut pieces = conn.prepare("SELECT variant_id FROM campaign_part_pieces WHERE campaign_id = ?1 AND version = ?2 AND part_no = ?3 ORDER BY variant_id")?;
    let mut out = Vec::new();
    for (no, kind, name) in rows {
        let ids: Vec<i64> = pieces.query_map([id, version, no], |r| r.get(0))?.collect::<Result<_, _>>()?;
        out.push(crate::combos::ComboPart { kind: crate::combos::PartKind::parse(&kind), name, pieces: ids });
    }
    Ok(out)
}

fn items_of(conn: &Connection, id: i64, version: i64) -> StoreResult<Vec<SaleItem>> {
    let mut st = conn.prepare("SELECT variant_id, off_bps FROM campaign_items WHERE campaign_id = ?1 AND version = ?2 ORDER BY rowid")?;
    let rows = st.query_map([id, version], |r| Ok(SaleItem { variant_id: r.get(0)?, off_bps: r.get(1)? }))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn sale_piece_price(off: SaleOff, price: Paise) -> Paise {
    match off {
        SaleOff::Percent(b) => price - price.mul_bps(b),
        SaleOff::Amount(p) => (price - p).max(Paise::ZERO),
        // Only through `worst_off` or the bill's own share.
        SaleOff::Free(_) | SaleOff::Combo(_) => price,
    }
}

/// The variants a scope covers: id, name, price, and the product's section, category, brand.
pub(crate) fn in_scope(conn: &Connection, scope: &SaleScope) -> StoreResult<Vec<(i64, String, Paise)>> {
    let combo: Vec<i64> = match scope {
        SaleScope::Combo(parts) => {
            let mut ids = Vec::new();
            for p in parts {
                ids.extend(crate::combos::part_variants(conn, p)?);
            }
            ids
        }
        _ => Vec::new(),
    };
    let mut st = conn.prepare(
        "SELECT v.id, p.name || CASE WHEN v.size != '' THEN ' · ' || v.size ELSE '' END || CASE WHEN v.color != '' THEN ' · ' || v.color ELSE '' END,
                v.price, p.department, p.category, p.brand, p.item
         FROM variants v JOIN products p ON p.id = v.product_id WHERE v.active = 1 ORDER BY p.name, v.id",
    )?;
    let key = detail_key(scope.value());
    let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, Paise(r.get(2)?), r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?, r.get::<_, String>(6)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (id, name, price, section, category, brand, item) = row?;
        let ok = match scope {
            SaleScope::All => true,
            SaleScope::Item(_) => detail_key(&item) == key,
            SaleScope::Section(_) => detail_key(&section) == key,
            SaleScope::Category(_) => detail_key(&category) == key,
            SaleScope::Brand(_) => detail_key(&brand) == key,
            SaleScope::Items(items) => items.iter().any(|i| i.variant_id == id),
            SaleScope::Combo(_) => combo.contains(&id),
        };
        if ok {
            out.push((id, name, price));
        }
    }
    Ok(out)
}

pub(crate) fn load_campaign(conn: &Connection, id: i64) -> StoreResult<Campaign> {
    let row = conn
        .query_row(
            "SELECT c.id, c.name, c.status, c.version, v.starts_on, v.ends_on, v.off_kind, v.off_value, v.scope_kind, v.scope_value, v.stack, v.terms, COALESCE(u.name, ''), v.review_on, c.reviewed_on
             , v.min_pieces, v.min_spend, v.note, v.vendor_id, v.vendor_share_bps, v.vendor_cap, v.step_on, v.step_most_bps, v.budget FROM sales_campaigns c JOIN campaign_versions v ON v.campaign_id = c.id AND v.version = c.version LEFT JOIN users u ON u.id = v.approved_by
             WHERE c.id = ?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, bool>(10)?,
                    r.get::<_, String>(11)?,
                    r.get::<_, String>(12)?,
                    r.get::<_, Option<String>>(13)?,
                    r.get::<_, Option<String>>(14)?,
                    r.get::<_, i64>(15)?,
                    r.get::<_, i64>(16)?,
                    r.get::<_, String>(17)?,
                    (r.get::<_, Option<i64>>(18)?, r.get::<_, i64>(19)?, r.get::<_, i64>(20)?),
                    (r.get::<_, Option<String>>(21)?, r.get::<_, i64>(22)?),
                    r.get::<_, i64>(23)?,
                ))
            },
        )
        .optional()?
        .ok_or_else(|| StoreError::NotFound("Sale".into()))?;
    let (id, name, status, version, starts, ends, off_kind, off_value, scope_kind, scope_value, stack, words, by, review, reviewed, min_pieces, min_spend, note, vendor, step, budget) = row;
    let step = match step {
        (Some(d), most) if most > 0 => Some(MarkdownStep { from: parse_date(&d)?, most_bps: most }),
        _ => None,
    };
    let vendor = match vendor {
        (Some(vendor_id), share_bps, cap) if share_bps > 0 => Some(VendorShare { vendor_id, share_bps, cap: Paise(cap) }),
        _ => None,
    };
    let min_spend = Paise(min_spend);
    let (starts, ends) = (parse_date(&starts)?, parse_date(&ends)?);
    let review = review.as_deref().map(parse_date).transpose()?;
    let reviewed_on = reviewed.as_deref().map(parse_date).transpose()?;
    let off = match off_kind.as_str() {
        "percent" => SaleOff::Percent(off_value),
        "free" => SaleOff::Free(off_value),
        "combo" => SaleOff::Combo(Paise(off_value)),
        _ => SaleOff::Amount(Paise(off_value)),
    };
    let scope = match scope_kind.as_str() {
        "item" => SaleScope::Item(scope_value),
        "section" => SaleScope::Section(scope_value),
        "category" => SaleScope::Category(scope_value),
        "brand" => SaleScope::Brand(scope_value),
        "items" => SaleScope::Items(items_of(conn, id, version)?),
        "combo" => SaleScope::Combo(parts_of(conn, id, version)?),
        _ => SaleScope::All,
    };
    let t = today();
    let state = match status.as_str() {
        "ended" => SaleState::Over,
        _ if ends < t => SaleState::Over,
        "paused" => SaleState::Paused,
        _ if starts > t => SaleState::Scheduled,
        _ => SaleState::Live,
    };
    Ok(Campaign { id, version, terms: SaleTerms { name, starts, ends, off, scope, stack, review, min_pieces, min_spend, plan: SalePlan { note, vendor, step, stop_reorder: false, budget: Paise(budget) } }, words, state, approved_by: by, reviewed_on })
}

/// The sales on for `day`, newest first.
fn live(conn: &Connection, day: Date) -> StoreResult<Vec<Campaign>> {
    let d = fmt_date(day);
    let mut st = conn.prepare(
        "SELECT c.id FROM sales_campaigns c JOIN campaign_versions v ON v.campaign_id = c.id AND v.version = c.version
         WHERE c.status = 'approved' AND v.starts_on <= ?1 AND v.ends_on >= ?1 ORDER BY c.id DESC",
    )?;
    let ids: Vec<i64> = st.query_map([&d], |r| r.get(0))?.collect::<Result<_, _>>()?;
    ids.into_iter().map(|id| load_campaign(conn, id).and_then(|c| stepped(conn, c, day))).collect()
}

/// A clearance sale on `day`: from its step's day, each item at its deeper share (Promotion
/// PRD §11.2).
fn stepped(conn: &Connection, mut c: Campaign, day: Date) -> StoreResult<Campaign> {
    let Some(step) = c.terms.plan.step else { return Ok(c) };
    if day < step.from {
        return Ok(c);
    }
    if let SaleScope::Items(items) = &mut c.terms.scope {
        let mut st = conn.prepare("SELECT variant_id, step_off_bps FROM campaign_items WHERE campaign_id = ?1 AND version = ?2")?;
        let deeper: Vec<(i64, i64)> = st.query_map([c.id, c.version], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        for i in items.iter_mut() {
            if let Some((_, off)) = deeper.iter().find(|(v, _)| *v == i.variant_id) {
                i.off_bps = (*off).max(i.off_bps);
            }
        }
        if let Some(top) = items.iter().map(|i| i.off_bps).max() {
            c.terms.off = SaleOff::Percent(top);
        }
    }
    Ok(c)
}

/// The bill as the counter will make it today: each goods line in a live sale gets the
/// sale's part added to its discount (see the module notes for which sale and when not).
/// The lines and their order are unchanged.
pub(crate) fn with_sales(conn: &Connection, cart: &Cart, day: Date) -> StoreResult<(Cart, Vec<LineSale>)> {
    apply_sales(conn, cart, live(conn, day)?)
}

/// The sales on `day` with a planned one in place of `change` (or beside them): how the
/// counter would make a bill once it is approved (Promotion PRD §6 step 9, the test bill).
/// The planned sale's lines carry `campaign_id` 0.
pub(crate) fn with_planned(conn: &Connection, cart: &Cart, day: Date, t: &SaleTerms, change: Option<i64>) -> StoreResult<(Cart, Vec<LineSale>)> {
    let mut sales: Vec<Campaign> = live(conn, day)?.into_iter().filter(|s| Some(s.id) != change).collect();
    let planned = Campaign { id: 0, version: 0, terms: settle(t), words: String::new(), state: SaleState::Live, approved_by: String::new(), reviewed_on: None };
    // The newest sale wins a tie, as an approved plan would be the newest.
    sales.insert(0, planned);
    apply_sales(conn, cart, sales)
}

fn apply_sales(conn: &Connection, cart: &Cart, sales: Vec<Campaign>) -> StoreResult<(Cart, Vec<LineSale>)> {
    let mut out = cart.clone();
    let mut notes = vec![LineSale::default(); cart.lines.len()];
    let (margin, allowance) = pricing(conn)?;
    let mut scopes: Vec<Vec<i64>> = Vec::new();
    for s in &sales {
        scopes.push(in_scope(conn, &s.terms.scope)?.into_iter().map(|(id, _, _)| id).collect());
    }
    // Buy X get Y free: the value of the cheapest pieces of each such sale on the bill, and
    // the value of all its pieces there, to spread it in proportion; None while too few.
    let shares: Vec<Option<(i64, i64)>> = sales
        .iter()
        .zip(&scopes)
        .map(|(s, ids)| {
            let SaleOff::Free(y) = s.terms.off else { return None };
            let lines: Vec<&crate::sales::CartLine> = cart
                .lines
                .iter()
                .filter(|l| !l.is_service && l.variant_id.is_some_and(|v| ids.contains(&v)))
                .filter(|l| s.terms.stack || (l.discount == CartDiscount::None && cart.bill_discount == 0))
                .collect();
            let mut each: Vec<i64> = lines.iter().flat_map(|l| std::iter::repeat_n(l.unit_price, (l.qty / 1000).max(1) as usize)).collect();
            let groups = each.len() as i64 / s.terms.min_pieces.max(1);
            if groups == 0 {
                return None;
            }
            each.sort_unstable();
            let free: i64 = each.iter().take((groups * y) as usize).sum();
            let total: i64 = lines.iter().map(|l| div_round(l.unit_price as i128 * l.qty as i128, 1000)).sum();
            (total > 0).then_some((free, total))
        })
        .collect();
    // Spend threshold: what each sale's pieces on the bill come to at their listed prices.
    let spent: Vec<i64> = scopes
        .iter()
        .map(|ids| cart.lines.iter().filter(|l| !l.is_service && l.variant_id.is_some_and(|v| ids.contains(&v))).map(|l| div_round(l.unit_price as i128 * l.qty as i128, 1000)).sum())
        .collect();
    // Multi-buy: how many of each sale's pieces the bill has (a length of fabric is one).
    let pieces: Vec<i64> = scopes
        .iter()
        .map(|ids| cart.lines.iter().filter(|l| !l.is_service && l.variant_id.is_some_and(|v| ids.contains(&v))).map(|l| (l.qty / 1000).max(1)).sum())
        .collect();
    // Combos first (see `combos`): their pieces take the combo price and no other sale.
    let mut taken = vec![false; cart.lines.len()];
    for s in &sales {
        let (SaleScope::Combo(parts), SaleOff::Combo(price)) = (&s.terms.scope, s.terms.off) else { continue };
        let got = crate::combos::apply(conn, cart, &s.terms.name, parts, price, s.terms.stack, &taken)?;
        let ids: Vec<i64> = scopes[sales.iter().position(|x| x.id == s.id).unwrap_or(0)].clone();
        for (i, l) in cart.lines.iter().enumerate() {
            match got.off[i] {
                Some(off) => {
                    let gross = Paise(div_round(l.unit_price as i128 * l.qty as i128, 1000));
                    let manual = match l.discount {
                        CartDiscount::None => Paise::ZERO,
                        CartDiscount::Percent(b) => (gross - off).mul_bps(b),
                        CartDiscount::Amount(p) => Paise(p),
                    };
                    out.lines[i].discount = CartDiscount::Amount((off + manual).0);
                    notes[i] = LineSale { applied: Some(AppliedSale { campaign_id: s.id, version: s.version, name: s.terms.name.clone(), amount: off }), note: format!("{}: combo price", s.terms.name), list: None };
                    taken[i] = true;
                }
                None if !taken[i] && notes[i].note.is_empty() && l.variant_id.is_some_and(|v| ids.contains(&v)) => {
                    if let Some(n) = &got.note {
                        notes[i].note = n.clone();
                    }
                }
                None => {}
            }
        }
    }
    for (i, l) in cart.lines.iter().enumerate() {
        let (Some(vid), false) = (l.variant_id, l.is_service) else { continue };
        if taken[i] {
            continue;
        }
        let mut short: Option<String> = None;
        let matching: Vec<(usize, &Campaign)> = sales
            .iter()
            .enumerate()
            .zip(&scopes)
            .zip(&pieces)
            .filter(|(((_, s), _), _)| !matches!(s.terms.off, SaleOff::Combo(_)))
            .filter(|((_, ids), _)| ids.contains(&vid))
            .filter(|(((k, s), _), n)| {
                let short_by = s.terms.min_spend.0 - spent[*k];
                if short_by > 0 {
                    short = Some(format!("{}: on bills with {} or more of it ({} more)", s.terms.name, s.terms.min_spend.format_inr().trim_end_matches(".00"), Paise(short_by).format_inr()));
                    return false;
                }
                let enough = **n >= s.terms.min_pieces;
                if !enough {
                    short = Some(match s.terms.off {
                        SaleOff::Free(_) => format!("{}: {} ({} on this bill)", s.terms.name, deal_words(&s.terms), n),
                        off => format!("{}: buy {} or more for {} ({} on this bill)", s.terms.name, s.terms.min_pieces, off_words(off), n),
                    });
                }
                enough
            })
            .map(|(((k, s), _), _)| (k, s))
            .collect();
        if matching.is_empty() {
            if let Some(note) = short {
                notes[i].note = note;
            }
            continue;
        }
        let qty = Qty(l.qty);
        let gross = Paise(div_round(l.unit_price as i128 * qty.milli() as i128, 1000));
        let price = Paise(l.unit_price);
        // Most off for the customer first; the newest sale on a tie.
        let mut best: Option<(&Campaign, Paise, SaleOff)> = None;
        for &(k, s) in &matching {
            let (terms, off) = match s.terms.off {
                // This line's part of the free pieces' value, and what that is on each piece.
                SaleOff::Free(_) => match shares[k] {
                    Some((free, total)) => {
                        let off = Paise(div_round(free as i128 * gross.0 as i128, total as i128));
                        (SaleOff::Amount(Paise(div_round(off.0 as i128 * 1000, qty.milli().max(1) as i128))), off)
                    }
                    None => continue,
                },
                _ => {
                    let terms = item_off(&s.terms, vid);
                    let off = match terms {
                        SaleOff::Percent(b) => gross.mul_bps(b),
                        SaleOff::Amount(p) => Paise(div_round(p.0 as i128 * qty.milli() as i128, 1000)).min(gross),
                        SaleOff::Free(_) | SaleOff::Combo(_) => Paise::ZERO,
                    };
                    (terms, off)
                }
            };
            if best.is_none_or(|(_, b, _)| off > b) {
                best = Some((s, off, terms));
            }
        }
        let Some((s, off, terms)) = best else { continue };
        let name = &s.terms.name;
        if !s.terms.stack && l.discount != CartDiscount::None {
            notes[i].note = format!("Not in the {name}: this line has a counter discount");
            continue;
        }
        if !s.terms.stack && cart.bill_discount > 0 {
            notes[i].note = format!("Not in the {name}: the bill has a discount");
            continue;
        }
        let cost = load_position(conn, vid)?.unit_cost();
        if cost.0 <= 0 {
            notes[i].note = format!("Not in the {name}: no cost known to check the price");
            continue;
        }
        let each = sale_piece_price(terms, price);
        let safe = retail_domain::pricing::floor_incl(cost, allowance, margin, rate_for(conn, vid, each)?);
        if each < safe {
            notes[i].note = format!("Not in the {name}: {} is below the safe price {} today", each.format_inr(), safe.format_inr());
            continue;
        }
        let manual = match l.discount {
            CartDiscount::None => Paise::ZERO,
            CartDiscount::Percent(b) => (gross - off).mul_bps(b),
            CartDiscount::Amount(p) => Paise(p),
        };
        out.lines[i].discount = CartDiscount::Amount((off + manual).0);
        let words = if matches!(s.terms.off, SaleOff::Free(_)) { deal_words(&s.terms) } else { off_words(terms) };
        notes[i] = LineSale { applied: Some(AppliedSale { campaign_id: s.id, version: s.version, name: name.clone(), amount: off }), note: format!("{name}: {words}"), list: None };
    }
    if out.discount_reason.trim().is_empty() {
        if let Some(a) = notes.iter().find_map(|n| n.applied.as_ref()) {
            out.discount_reason = a.name.clone();
        }
    }
    // The customer's price list on the lines no sale took.
    let in_sale: Vec<bool> = notes.iter().map(|n| n.applied.is_some()).collect();
    let mut lists: Vec<Option<crate::price_lists::AppliedList>> = vec![None; cart.lines.len()];
    let mut words: Vec<String> = notes.iter().map(|n| n.note.clone()).collect();
    crate::price_lists::apply(conn, cart, &mut out, &mut lists, &mut words, &in_sale)?;
    for ((n, l), w) in notes.iter_mut().zip(lists).zip(words) {
        if n.applied.is_none() && !w.is_empty() {
            n.note = w;
        }
        n.list = l;
    }
    Ok((out, notes))
}

impl Store {
    /// What the live sales do to each line of a bill being made, for the counter.
    pub fn sales_on_bill(&self, cart: &Cart) -> StoreResult<Vec<LineSale>> {
        Ok(with_sales(self.conn(), cart, today())?.1)
    }

    /// What the sales would do to a bill's lines on `day` (a clearance sale going deeper from
    /// a later day, for the owner to see and for tests); the counter always uses today.
    pub fn sales_on_bill_on(&self, cart: &Cart, day: Date) -> StoreResult<Vec<LineSale>> {
        Ok(with_sales(self.conn(), cart, day)?.1)
    }

    pub(crate) fn check_terms(&self, t: &SaleTerms) -> StoreResult<String> {
        if !(1..=20).contains(&t.min_pieces) {
            return invalid("Buy at least: from 1 (every piece) to 20 pieces");
        }
        match (&t.scope, t.off) {
            (SaleScope::Combo(parts), SaleOff::Combo(p)) => {
                if !(2..=4).contains(&parts.len()) {
                    return invalid("A combo has two to four parts");
                }
                if p.0 <= 0 {
                    return invalid("Type the combo price");
                }
                for part in parts {
                    match part.kind.detail() {
                        Some(d) => {
                            if self.listed_value(d, &part.name)?.is_none() {
                                return invalid(format!("Pick each part of the combo from your lists ({} is not on them)", part.name));
                            }
                        }
                        None => {
                            if part.pieces.is_empty() {
                                return invalid(format!("Tick at least one size or colour of {} for the set", part.name));
                            }
                            if part.pieces.len() > 60 {
                                return invalid("A part of a set has at most 60 sizes and colours");
                            }
                            let products: HashSet<i64> = part
                                .pieces
                                .iter()
                                .map(|v| self.conn().query_row("SELECT product_id FROM variants WHERE id = ?1", [v], |r| r.get::<_, i64>(0)).optional())
                                .collect::<Result<Option<HashSet<i64>>, _>>()?
                                .ok_or_else(|| StoreError::NotFound("Size or colour".into()))?;
                            if products.len() != 1 {
                                return invalid("Each part of a set is one product's sizes and colours");
                            }
                        }
                    }
                }
                if t.plan.note.chars().count() > 300 {
                    return invalid("Keep the set's notes to 300 letters");
                }
            }
            (SaleScope::Combo(_), _) | (_, SaleOff::Combo(_)) => return invalid("A combo has its parts and one price"),
            _ => {}
        }
        if t.min_spend.is_negative() {
            return invalid("The bill amount for the sale cannot be below zero");
        }
        if t.plan.budget.is_negative() {
            return invalid("The sale's budget cannot be below zero");
        }
        if let Some(st) = t.plan.step {
            let SaleScope::Items(_) = &t.scope else { return invalid("Only a clearance sale goes deeper on a later day; change other sales with Change…") };
            let SaleOff::Percent(most) = t.off else { return invalid("A clearance sale takes a share off each item") };
            if st.from <= t.starts || st.from > t.ends {
                return invalid("The day it goes deeper must be after the first day and no later than the last");
            }
            if st.most_bps <= most || st.most_bps > 9_000 {
                return invalid("Going deeper means a bigger most off than now, up to 90%");
            }
        }
        if let Some(v) = t.plan.vendor {
            if !(100..=10_000).contains(&v.share_bps) {
                return invalid("The vendor's part is between 1% and 100% of the sale's discount");
            }
            if v.cap.is_negative() {
                return invalid("The most the vendor pays cannot be below zero");
            }
            let active: Option<bool> = self.conn().query_row("SELECT active = 1 FROM vendors WHERE id = ?1", [v.vendor_id], |r| r.get(0)).optional()?;
            if active != Some(true) {
                return invalid("Pick the vendor from your vendors");
            }
        }
        if t.name.trim().is_empty() {
            return invalid("Give the sale a name customers know, for example Diwali sale");
        }
        if t.ends < t.starts {
            return invalid("The sale cannot end before it starts");
        }
        if t.ends < today() {
            return invalid("The sale's last day has passed");
        }
        match t.off {
            SaleOff::Percent(b) if !(100..=9_000).contains(&b) => return invalid("A sale's share off is between 1% and 90%"),
            SaleOff::Amount(p) if p.0 <= 0 => return invalid("Type how much off each piece"),
            SaleOff::Free(y) if y < 1 || t.min_pieces < y + 1 => return invalid("Buy at least 1 and get at least 1 free, for example buy 2 get 1 free"),
            _ => {}
        }
        if t.review.is_some_and(|r| r < t.starts || r > t.ends) {
            return invalid("The day to review the sale must be between its first and last days");
        }
        if let SaleScope::Items(items) = &t.scope {
            let SaleOff::Percent(most) = t.off else { return invalid("A sale on chosen items takes a share off each one") };
            if items.is_empty() {
                return invalid("Tick at least one item for the sale");
            }
            let (mut seen, mut products) = (HashSet::new(), HashSet::new());
            for i in items {
                if !seen.insert(i.variant_id) {
                    return invalid("A size or colour is in the sale twice");
                }
                if !(100..=most).contains(&i.off_bps) {
                    return invalid("Each item's share off is between 1% and the sale's most");
                }
                let pid: Option<i64> = self.conn().query_row("SELECT product_id FROM variants WHERE id = ?1", [i.variant_id], |r| r.get(0)).optional()?;
                products.insert(pid.ok_or_else(|| StoreError::NotFound("Item".into()))?);
            }
            let n = products.len();
            return Ok(if n == 1 { "1 item of old stock".into() } else { format!("{n} items of old stock") });
        }
        match t.scope.detail() {
            None => Ok("everything".into()),
            Some(d) => self.listed_value(d.clone(), t.scope.value())?.ok_or_else(|| StoreError::Invalid(format!("'{}' is not on the list of {}", t.scope.value().trim(), d.plural()))),
        }
    }

    /// What a planned sale would cover today: its items and stock, and those left out
    /// because the sale price would be below the safe price or no cost is known.
    pub fn check_sale(&self, t: &SaleTerms) -> StoreResult<SaleCheck> {
        let t = &settle(t);
        self.check_terms(t)?;
        let c = self.conn();
        let (margin, allowance) = pricing(c)?;
        let floors = Floors::load(c)?;
        let mut out = SaleCheck::default();
        for (vid, name, price) in in_scope(c, &t.scope)? {
            let pos = load_position(c, vid)?;
            let cost = pos.unit_cost();
            out.variants += 1;
            if cost.0 <= 0 {
                out.no_cost.push(name);
                continue;
            }
            let each = sale_piece_price(worst_off(t, vid), price);
            let safe = retail_domain::pricing::floor_incl(cost, allowance, margin, rate_for(c, vid, each)?);
            if each < safe {
                out.below_safe.push((name, price, each, safe));
                continue;
            }
            if pos.qty.is_positive() {
                out.pieces += pos.qty;
                out.listed += pos.qty.times(price);
                out.at_cost += pos.value;
                out.off_if_all_sold += pos.qty.times(price - each);
            }
            if let (Some(st), SaleOff::Percent(now)) = (t.plan.step, worst_off(t, vid)) {
                let hsn: String = c.query_row("SELECT p.hsn FROM variants v JOIN products p ON p.id = v.product_id WHERE v.id = ?1", [vid], |r| r.get(0))?;
                let later = floors.suggest(cost, &hsn, price, st.most_bps).0.max(now);
                if later > now {
                    out.step_deeper += 1;
                }
                if pos.qty.is_positive() {
                    out.step_off_if_all_sold += pos.qty.times(price.mul_bps(later));
                }
            }
        }
        Ok(out)
    }

    /// Approves a new sale (owner only). Returns its id.
    pub fn approve_sale(&mut self, owner: &User, t: &SaleTerms) -> StoreResult<i64> {
        require_owner(owner)?;
        let t = &settle(t);
        let scope_name = self.check_terms(t)?;
        let words = terms_words(t, &scope_name);
        self.tx(|tx| {
            tx.execute("INSERT INTO sales_campaigns(name, created_at, created_by) VALUES (?1, ?2, ?3)", params![t.name.trim(), now_string(), owner.id])?;
            let id = tx.last_insert_rowid();
            insert_version(tx, id, 1, t, &words, owner)?;
            audit(tx, Some(owner.id), "sale_campaign.approve", "sales_campaign", Some(id), &format!("{}: {words}", t.name.trim()))?;
            Ok(id)
        })
    }

    /// Changes a sale's days or terms as a new version (owner only); bills already made keep
    /// the version they used. Returns the new version.
    pub fn change_sale(&mut self, owner: &User, id: i64, t: &SaleTerms) -> StoreResult<i64> {
        require_owner(owner)?;
        let t = &settle(t);
        let old = load_campaign(self.conn(), id)?;
        if old.state == SaleState::Over {
            return invalid("This sale is over. Plan a new one");
        }
        let scope_name = self.check_terms(t)?;
        let words = terms_words(t, &scope_name);
        let version = old.version + 1;
        self.tx(|tx| {
            insert_version(tx, id, version, t, &words, owner)?;
            tx.execute("UPDATE sales_campaigns SET name = ?1, version = ?2 WHERE id = ?3", params![t.name.trim(), version, id])?;
            audit(tx, Some(owner.id), "sale_campaign.change", "sales_campaign", Some(id), &format!("version {version}: {words}"))?;
            Ok(version)
        })
    }

    /// Pauses a sale (it stops applying at once) or starts it again (owner only).
    pub fn pause_sale(&mut self, owner: &User, id: i64, paused: bool) -> StoreResult<()> {
        require_owner(owner)?;
        let c = load_campaign(self.conn(), id)?;
        if c.state == SaleState::Over {
            return invalid("This sale is over");
        }
        self.tx(|tx| {
            tx.execute("UPDATE sales_campaigns SET status = ?1 WHERE id = ?2", params![if paused { "paused" } else { "approved" }, id])?;
            audit(tx, Some(owner.id), if paused { "sale_campaign.pause" } else { "sale_campaign.resume" }, "sales_campaign", Some(id), &c.terms.name)
        })
    }

    /// The owner looked at a sale on its review day and keeps it as it is (owner only).
    pub fn keep_sale(&mut self, owner: &User, id: i64) -> StoreResult<()> {
        require_owner(owner)?;
        let c = load_campaign(self.conn(), id)?;
        if c.state == SaleState::Over {
            return invalid("This sale is over");
        }
        self.tx(|tx| {
            tx.execute("UPDATE sales_campaigns SET reviewed_on = ?1 WHERE id = ?2", params![fmt_date(today()), id])?;
            audit(tx, Some(owner.id), "sale_campaign.keep", "sales_campaign", Some(id), &c.terms.name)
        })
    }

    /// Ends a sale now (owner only); bills already made keep it.
    pub fn end_sale(&mut self, owner: &User, id: i64) -> StoreResult<()> {
        require_owner(owner)?;
        let c = load_campaign(self.conn(), id)?;
        self.tx(|tx| {
            tx.execute("UPDATE sales_campaigns SET status = 'ended' WHERE id = ?1", [id])?;
            audit(tx, Some(owner.id), "sale_campaign.end", "sales_campaign", Some(id), &c.terms.name)
        })
    }

    /// Every sale, newest first.
    pub fn sale_campaigns(&self) -> StoreResult<Vec<Campaign>> {
        let mut st = self.conn().prepare("SELECT id FROM sales_campaigns ORDER BY id DESC")?;
        let ids: Vec<i64> = st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        ids.into_iter().map(|id| load_campaign(self.conn(), id)).collect()
    }

    pub fn sale_campaign(&self, id: i64) -> StoreResult<Campaign> {
        load_campaign(self.conn(), id)
    }

    /// How a sale did: bills, pieces, listed value, the sale's part of the discount, sales
    /// before GST, cost, and pieces returned. Cancelled bills are left out.
    pub fn sale_results(&self, id: i64) -> StoreResult<SaleResults> {
        let c = self.conn();
        let (bills, pieces, listed, off, taxable, cost): (i64, i64, i64, i64, i64, i64) = c.query_row(
            "SELECT COUNT(DISTINCT l.invoice_id), COALESCE(SUM(l.qty), 0), COALESCE(SUM(l.gross), 0), COALESCE(SUM(l.campaign_discount), 0), COALESCE(SUM(l.taxable), 0), COALESCE(SUM(l.cost), 0)
             FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id WHERE l.campaign_id = ?1 AND i.status = 'final'",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )?;
        let (returned, back_taxable, back_cost): (i64, i64, i64) = c.query_row(
            "SELECT COALESCE(SUM(r.qty), 0), COALESCE(SUM(r.taxable), 0), COALESCE(SUM(r.cost), 0) FROM sales_return_lines r JOIN sales_lines l ON l.id = r.invoice_line_id
             JOIN sales_invoices i ON i.id = l.invoice_id WHERE l.campaign_id = ?1 AND i.status = 'final'",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        Ok(SaleResults { bills, pieces: Qty(pieces), listed: Paise(listed), sale_off: Paise(off), taxable: Paise(taxable - back_taxable), cost: Paise(cost - back_cost), returned: Qty(returned) })
    }

    /// How a sale went, item by item, for the end-of-sale review (Promotion PRD §17.2): each
    /// size and colour sold in it, or chosen for it (an old-stock sale), with what sold, came
    /// back, and is left in the shop now, best sellers first; and the owner's call, if made.
    pub fn sale_review(&self, id: i64) -> StoreResult<SaleReview> {
        let c = self.conn();
        let mut st = c.prepare(
            "SELECT x.vid, SUM(x.sold), SUM(x.back) FROM (
                 SELECT l.variant_id AS vid, l.qty AS sold, 0 AS back FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
                 WHERE l.campaign_id = ?1 AND i.status = 'final' AND l.variant_id IS NOT NULL
                 UNION ALL
                 SELECT l.variant_id, 0, r.qty FROM sales_return_lines r JOIN sales_lines l ON l.id = r.invoice_line_id JOIN sales_invoices i ON i.id = l.invoice_id
                 WHERE l.campaign_id = ?1 AND i.status = 'final' AND l.variant_id IS NOT NULL
                 UNION ALL
                 SELECT variant_id, 0, 0 FROM campaign_items WHERE campaign_id = ?1
             ) x GROUP BY x.vid ORDER BY SUM(x.sold) DESC, x.vid",
        )?;
        let rows: Vec<(i64, i64, i64)> = st.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
        let mut items = Vec::with_capacity(rows.len());
        for (vid, sold, back) in rows {
            let v = crate::catalog::load_variant(c, vid)?;
            items.push(ReviewItem { variant_id: vid, name: v.display_name(), sold: Qty(sold), returned: Qty(back), left: v.on_hand });
        }
        let (verdict, note): (Option<String>, String) = c.query_row("SELECT verdict, verdict_note FROM sales_campaigns WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?.ok_or_else(|| StoreError::NotFound("Sale".into()))?;
        Ok(SaleReview { results: self.sale_results(id)?, items, verdict: verdict.as_deref().and_then(SaleVerdict::parse), note })
    }

    /// The owner's call on a sale that is over: run it again, change it next time, or do not
    /// repeat it, with a note; kept for the next time a sale is planned.
    pub fn record_sale_verdict(&mut self, owner: &User, id: i64, verdict: SaleVerdict, note: &str) -> StoreResult<()> {
        require_owner(owner)?;
        let sale = self.sale_campaign(id)?;
        if sale.state != SaleState::Over {
            return invalid("A sale is reviewed once it is over");
        }
        self.tx(|tx| {
            tx.execute("UPDATE sales_campaigns SET verdict = ?1, verdict_note = ?2, verdict_on = ?3 WHERE id = ?4", params![verdict.as_str(), note.trim(), fmt_date(today()), id])?;
            audit(tx, Some(owner.id), "sale.review", "sales_campaign", Some(id), &format!("{} {}", verdict.as_str(), note.trim()))
        })
    }
}

/// The owner's call on a sale that is over (Promotion PRD §17.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaleVerdict {
    Repeat,
    Change,
    Stop,
}

impl SaleVerdict {
    pub const ALL: [SaleVerdict; 3] = [SaleVerdict::Repeat, SaleVerdict::Change, SaleVerdict::Stop];

    fn as_str(self) -> &'static str {
        match self {
            SaleVerdict::Repeat => "repeat",
            SaleVerdict::Change => "change",
            SaleVerdict::Stop => "stop",
        }
    }

    fn parse(s: &str) -> Option<SaleVerdict> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }

    /// As the review says it: "Run it again".
    pub fn label(self) -> &'static str {
        match self {
            SaleVerdict::Repeat => "Run it again",
            SaleVerdict::Change => "Change it next time",
            SaleVerdict::Stop => "Do not repeat",
        }
    }
}

/// One size and colour in an end-of-sale review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewItem {
    pub variant_id: i64,
    pub name: String,
    pub sold: Qty,
    pub returned: Qty,
    /// In the shop now.
    pub left: Qty,
}

/// How a sale went (Promotion PRD §17.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleReview {
    pub results: SaleResults,
    pub items: Vec<ReviewItem>,
    pub verdict: Option<SaleVerdict>,
    pub note: String,
}

impl Store {
    /// Slow stock to clear (Promotion PRD §5.7, §11.1): each size and colour with no sale in
    /// `days` days (as Reports → Stock → Slow stock lists them, only the items
    /// `within` keeps), biggest value first, with the share off suggested at most
    /// `most_bps` (see [`ClearanceItem::off_bps`]).
    pub fn clearance_candidates(&self, day: Date, days: i64, within: impl Into<crate::cuts::Only>, most_bps: i64) -> StoreResult<Vec<ClearanceItem>> {
        let c = self.conn();
        let floors = Floors::load(c)?;
        self.slow_stock_by(day, days, ItemCut::Variant, within)?
            .into_iter()
            .map(|s| {
                let base = ClearanceItem { variant_id: s.id, name: s.name, brand: s.brand, size: s.size, color: s.color, metres: s.metres, qty: s.qty, value: s.value, days_unsold: s.days_unsold, never_sold: s.last_sold.is_none(), ..Default::default() };
                floors.item(c, base, s.on_sale, most_bps)
            })
            .collect()
    }

    /// Broken sizes (Promotion PRD §5.7, §8 "isolated leftover variants"): products with three
    /// or more sizes and colours of which a third or fewer are still in stock, each size and
    /// colour left, biggest value first, with the share off suggested at most `most_bps`.
    pub fn broken_size_candidates(&self, day: Date, most_bps: i64) -> StoreResult<Vec<ClearanceItem>> {
        let c = self.conn();
        let floors = Floors::load(c)?;
        let mut st = c.prepare(
            "SELECT p.id, COUNT(v.id), SUM(CASE WHEN COALESCE(s.qty, 0) > 0 THEN 1 ELSE 0 END)
             FROM products p JOIN variants v ON v.product_id = p.id AND v.active = 1 LEFT JOIN stock_balances s ON s.variant_id = v.id
             WHERE p.active = 1 AND p.kind <> 'service' GROUP BY p.id",
        )?;
        let products: Vec<(i64, i64, i64)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
        let mut out = Vec::new();
        for (pid, all, left) in products {
            if all < 3 || left == 0 || left * 3 > all {
                continue;
            }
            for v in self.product_variants(pid)? {
                if !v.active || !v.on_hand.is_positive() {
                    continue;
                }
                let pos = load_position(c, v.variant_id)?;
                let (days, ever) = unsold_days(c, v.variant_id, day)?;
                let base = ClearanceItem {
                    variant_id: v.variant_id,
                    name: v.product_name.clone(),
                    brand: v.brand.clone(),
                    size: v.size.clone(),
                    color: v.color.clone(),
                    metres: v.unit.eq_ignore_ascii_case("MTR"),
                    qty: pos.qty,
                    value: pos.value,
                    days_unsold: days,
                    never_sold: !ever,
                    ..Default::default()
                };
                out.push(floors.item(c, base, true, most_bps)?);
            }
        }
        out.sort_by(|a, b| b.value.cmp(&a.value).then(a.name.cmp(&b.name)));
        Ok(out)
    }

    /// Seconds and damaged stock (Promotion PRD §5.7): sizes and colours in stock that came
    /// back on sale as seconds, each with the share off suggested at most `most_bps`; and
    /// pieces still held as damaged, which cannot go in a sale until they are put back on sale
    /// as seconds (shown held, with that reason).
    pub fn seconds_candidates(&self, day: Date, most_bps: i64) -> StoreResult<Vec<ClearanceItem>> {
        let c = self.conn();
        let floors = Floors::load(c)?;
        let mut st = c.prepare("SELECT DISTINCT h.variant_id FROM held_stock h JOIN held_stock_moves m ON m.held_id = h.id WHERE m.action = 'seconds' ORDER BY h.variant_id")?;
        let seconds: Vec<i64> = st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        let mut out = Vec::new();
        for vid in seconds {
            let v = self.variant(vid)?;
            let pos = load_position(c, vid)?;
            if !v.active || !pos.qty.is_positive() {
                continue;
            }
            let (days, ever) = unsold_days(c, vid, day)?;
            let base = ClearanceItem { variant_id: vid, name: v.product_name.clone(), brand: v.brand.clone(), size: v.size.clone(), color: v.color.clone(), metres: v.unit.eq_ignore_ascii_case("MTR"), qty: pos.qty, value: pos.value, days_unsold: days, never_sold: !ever, ..Default::default() };
            out.push(floors.item(c, base, true, most_bps)?);
        }
        for h in self.held_items()?.into_iter().filter(|h| h.state == crate::held::HeldState::Damaged) {
            let v = self.variant(h.variant_id)?;
            out.push(ClearanceItem {
                variant_id: h.variant_id,
                product_id: v.product_id,
                name: v.product_name.clone(),
                brand: v.brand.clone(),
                size: v.size.clone(),
                color: v.color.clone(),
                qty: h.qty,
                value: h.value,
                price: v.price,
                sale_price: v.price,
                hold: "Still held as damaged: put it back on sale as seconds in Returns → Held items first".into(),
                ..Default::default()
            });
        }
        out.sort_by(|a, b| b.value.cmp(&a.value).then(a.name.cmp(&b.name)));
        Ok(out)
    }

    /// Stops or starts reordering a product (owner only; Promotion PRD §5.7): What should I
    /// order? leaves a stopped one out. It stays on sale.
    pub fn set_stop_reorder(&mut self, owner: &User, product_id: i64, stop: bool) -> StoreResult<()> {
        require_owner(owner)?;
        self.tx(|tx| {
            let n = tx.execute("UPDATE products SET stop_reorder = ?1 WHERE id = ?2", params![stop, product_id])?;
            if n == 0 {
                return Err(StoreError::NotFound("Product".into()));
            }
            audit(tx, Some(owner.id), if stop { "product.stop_reorder" } else { "product.reorder_again" }, "product", Some(product_id), "")
        })
    }

    /// Whether the owner stopped reordering a product.
    pub fn stops_reorder(&self, product_id: i64) -> StoreResult<bool> {
        Ok(self.conn().query_row("SELECT stop_reorder = 1 FROM products WHERE id = ?1", [product_id], |r| r.get(0)).optional()?.unwrap_or(false))
    }

    /// A clearance sale's items still in the shop, with the share off suggested again at
    /// most `most_bps`, to go deeper (Promotion PRD §11.2). Empty for other sales.
    pub fn clearance_for_sale(&self, id: i64, most_bps: i64) -> StoreResult<Vec<ClearanceItem>> {
        let c = self.conn();
        let sale = load_campaign(c, id)?;
        let SaleScope::Items(items) = &sale.terms.scope else { return Ok(vec![]) };
        let floors = Floors::load(c)?;
        let day = today();
        let mut out = Vec::new();
        for i in items {
            let pos = load_position(c, i.variant_id)?;
            if !pos.qty.is_positive() {
                continue;
            }
            let (name, brand, size, color, unit, on_sale): (String, String, String, String, String, bool) = c.query_row(
                "SELECT p.name, p.brand, v.size, v.color, p.unit, v.active = 1 AND p.active = 1 FROM variants v JOIN products p ON p.id = v.product_id WHERE v.id = ?1",
                [i.variant_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )?;
            let (days_unsold, sold) = unsold_days(c, i.variant_id, day)?;
            let base = ClearanceItem { variant_id: i.variant_id, name, brand, size, color, metres: unit.eq_ignore_ascii_case("MTR"), qty: pos.qty, value: pos.value, days_unsold, never_sold: !sold, ..Default::default() };
            out.push(floors.item(c, base, on_sale, most_bps)?);
        }
        out.sort_by(|a, b| b.value.cmp(&a.value).then(a.name.cmp(&b.name)).then(a.variant_id.cmp(&b.variant_id)));
        Ok(out)
    }

    /// How much of a clearance sale's old stock has gone: its items when first approved, and
    /// what is left of them now. None for other sales.
    pub fn clearance_progress(&self, id: i64) -> StoreResult<Option<Cleared>> {
        let c = self.conn();
        let first: Option<i64> = c.query_row("SELECT MIN(version) FROM campaign_items WHERE campaign_id = ?1", [id], |r| r.get(0))?;
        let Some(first) = first else { return Ok(None) };
        let (start_qty, start_value): (i64, i64) =
            c.query_row("SELECT COALESCE(SUM(qty), 0), COALESCE(SUM(value), 0) FROM campaign_items WHERE campaign_id = ?1 AND version = ?2", [id, first], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let (left_qty, left_value): (i64, i64) = c.query_row(
            "SELECT COALESCE(SUM(MAX(qty, 0)), 0), COALESCE(SUM(CASE WHEN qty > 0 THEN value ELSE 0 END), 0) FROM stock_balances
             WHERE variant_id IN (SELECT variant_id FROM campaign_items WHERE campaign_id = ?1)",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(Some(Cleared { start_qty: Qty(start_qty), start_value: Paise(start_value), left_qty: Qty(left_qty), left_value: Paise(left_value) }))
    }
}

fn insert_version(tx: &Connection, id: i64, version: i64, t: &SaleTerms, words: &str, owner: &User) -> StoreResult<()> {
    let (kind, value) = match t.off {
        SaleOff::Percent(b) => ("percent", b),
        SaleOff::Amount(p) => ("amount", p.0),
        SaleOff::Free(y) => ("free", y),
        SaleOff::Combo(p) => ("combo", p.0),
    };
    tx.execute(
        "INSERT INTO campaign_versions(campaign_id, version, name, starts_on, ends_on, off_kind, off_value, scope_kind, scope_value, stack, terms, approved_at, approved_by, review_on, min_pieces, min_spend, note, vendor_id, vendor_share_bps, vendor_cap, step_on, step_most_bps, budget)
         VALUES (?1, ?2, ?13, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
        params![
            id,
            version,
            fmt_date(t.starts),
            fmt_date(t.ends),
            kind,
            value,
            t.scope.kind(),
            detail_key(t.scope.value()),
            t.stack,
            words,
            now_string(),
            owner.id,
            t.name.trim(),
            t.review.map(fmt_date),
            t.min_pieces.max(1),
            t.min_spend.0.max(0),
            t.plan.note.trim(),
            t.plan.vendor.map(|v| v.vendor_id),
            t.plan.vendor.map(|v| v.share_bps).unwrap_or(0),
            t.plan.vendor.map(|v| v.cap.0).unwrap_or(0),
            t.plan.step.map(|x| fmt_date(x.from)),
            t.plan.step.map(|x| x.most_bps).unwrap_or(0),
            t.plan.budget.0.max(0)
        ],
    )?;
    if let SaleScope::Combo(parts) = &t.scope {
        for (n, p) in parts.iter().enumerate() {
            tx.execute("INSERT INTO campaign_parts(campaign_id, version, part_no, kind, name) VALUES (?1, ?2, ?3, ?4, ?5)", params![id, version, n as i64 + 1, p.kind.as_str(), p.name])?;
            for vid in &p.pieces {
                tx.execute("INSERT OR IGNORE INTO campaign_part_pieces(campaign_id, version, part_no, variant_id) VALUES (?1, ?2, ?3, ?4)", params![id, version, n as i64 + 1, vid])?;
            }
        }
    }
    if let SaleScope::Items(items) = &t.scope {
        let day = today();
        let floors = Floors::load(tx)?;
        for i in items {
            let pos = load_position(tx, i.variant_id)?;
            let (price, hsn): (i64, String) = tx.query_row("SELECT v.price, p.hsn FROM variants v JOIN products p ON p.id = v.product_id WHERE v.id = ?1", [i.variant_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let (days, _) = unsold_days(tx, i.variant_id, day)?;
            // The item's share from the step's day: the most up to the step's that keeps it
            // safe at today's cost, never less than it has now.
            let step_off = match t.plan.step {
                Some(st) if pos.unit_cost().0 > 0 => floors.suggest(pos.unit_cost(), &hsn, Paise(price), st.most_bps).0.max(i.off_bps),
                Some(_) => i.off_bps,
                None => 0,
            };
            tx.execute(
                "INSERT INTO campaign_items(campaign_id, version, variant_id, off_bps, qty, value, price, days_unsold, step_off_bps) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![id, version, i.variant_id, i.off_bps, pos.qty.0.max(0), if pos.qty.is_positive() { pos.value.0 } else { 0 }, price, days, step_off],
            )?;
        }
        if t.plan.stop_reorder {
            let mut done = HashSet::new();
            for i in items {
                let pid: i64 = tx.query_row("SELECT product_id FROM variants WHERE id = ?1", [i.variant_id], |r| r.get(0))?;
                if done.insert(pid) {
                    tx.execute("UPDATE products SET stop_reorder = 1 WHERE id = ?1", [pid])?;
                    audit(tx, Some(owner.id), "product.stop_reorder", "product", Some(pid), &format!("with the {}", t.name.trim()))?;
                }
            }
        }
    }
    Ok(())
}
