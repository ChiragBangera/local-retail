//! Combos (Promotion PRD §5.3 mix-and-match; asked for by the user on 2026-11-21: "the user
//! should be able to create combos and the system should help them … set margins, what makes
//! sense, what does not … because the system has purchase and sales prices"). A combo is a
//! scheduled sale whose terms are two to four parts (an item such as Kurti, or a section,
//! category, or brand) and one price for one piece of each: "Kurti + Legging for ₹999".
//!
//! Planning: [`Store::combo_check`] works out, from what each part's pieces cost the shop and
//! sell for, what the set normally comes to (cheapest, usual, dearest), the lowest safe
//! price for any choice and for the usual pieces, what the customer saves and the shop's
//! margin at the price typed, a suggested price, and what does not make sense (no saving, below
//! the safe price, no stock, no cost known). [`Store::combo_ideas`] suggests combos from the
//! shop's own bills: items often bought together, and slow stock paired with a good seller.
//!
//! At the counter ([`apply`]): once the bill has one piece of each part, the combo price goes
//! on, for as many sets as the bill has, using the dearest pieces of each part (most saved
//! for the customer). The saving is spread over those pieces in proportion to their price, so
//! every line keeps a plain discount and a return gives back what was paid. The combo is left
//! off a bill where it would not save the customer anything, or where the set would go below
//! the safe price of the pieces chosen; the counter says why.

use std::collections::HashMap;

use retail_domain::money::div_round;
use retail_domain::{Paise, Qty};
use rusqlite::Connection;

use crate::cuts::detail_key;
use crate::posting::load_position;
use crate::sales::{Cart, CartDiscount};
use crate::{Store, StoreResult};

/// What a part of a combo is chosen by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PartKind {
    /// The item from the Item list: every Kurti, whatever its brand.
    #[default]
    Item,
    Category,
    Brand,
    Section,
    /// Chosen sizes and colours of one product (Promotion PRD §5.5, a curated set): "this
    /// kurti in M and L". The part's name is the product's.
    Pieces,
}

impl PartKind {
    pub const ALL: [PartKind; 5] = [PartKind::Item, PartKind::Category, PartKind::Brand, PartKind::Section, PartKind::Pieces];
    /// What a new combo's parts are chosen by (section and category were dropped on
    /// 2026-11-21; combos made before keep theirs).
    pub const OFFERED: [PartKind; 3] = [PartKind::Item, PartKind::Brand, PartKind::Pieces];

    pub fn as_str(self) -> &'static str {
        match self {
            PartKind::Item => "item",
            PartKind::Category => "category",
            PartKind::Brand => "brand",
            PartKind::Section => "section",
            PartKind::Pieces => "pieces",
        }
    }

    pub fn parse(s: &str) -> PartKind {
        Self::ALL.into_iter().find(|k| k.as_str() == s).unwrap_or(PartKind::Item)
    }

    /// The products column it matches.
    fn column(self) -> &'static str {
        match self {
            PartKind::Item => "p.item",
            PartKind::Category => "p.category",
            PartKind::Brand => "p.brand",
            PartKind::Section => "p.department",
            PartKind::Pieces => "p.name",
        }
    }

    /// The shop's list it picks from; none for chosen pieces, which pick a product.
    pub fn detail(self) -> Option<crate::details::Detail> {
        match self {
            PartKind::Item => Some(crate::details::Detail::Item),
            PartKind::Category => Some(crate::details::Detail::Category),
            PartKind::Brand => Some(crate::details::Detail::Brand),
            PartKind::Section => Some(crate::details::Detail::Section),
            PartKind::Pieces => None,
        }
    }
}

/// One part of a combo: "any Kurti", or "this kurti in M and L".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComboPart {
    pub kind: PartKind,
    /// As the list spells it; the product's name for chosen pieces.
    pub name: String,
    /// For chosen pieces, the sizes and colours (variant ids) in the set; empty otherwise.
    pub pieces: Vec<i64>,
}

impl ComboPart {
    /// A part chosen from a list.
    pub fn of(kind: PartKind, name: &str) -> ComboPart {
        ComboPart { kind, name: name.to_string(), pieces: Vec::new() }
    }
}

/// The parts in words: "Kurti + Legging".
pub fn parts_words(parts: &[ComboPart]) -> String {
    parts.iter().map(|p| p.name.clone()).collect::<Vec<_>>().join(" + ")
}

/// One size and colour of a part, with what it sells for and what it costs the shop.
#[derive(Debug, Clone)]
struct Piece {
    variant_id: i64,
    price: Paise,
    /// Average cost before GST; zero when no cost is known.
    cost: Paise,
    on_hand: Qty,
}

/// The active sizes and colours a part covers.
pub(crate) fn part_variants(conn: &Connection, part: &ComboPart) -> StoreResult<Vec<i64>> {
    if part.kind == PartKind::Pieces {
        let mut out = Vec::new();
        for vid in &part.pieces {
            let on: bool = conn
                .query_row("SELECT v.active = 1 AND p.active = 1 FROM variants v JOIN products p ON p.id = v.product_id WHERE v.id = ?1", [vid], |r| r.get(0))
                .unwrap_or(false);
            if on && !out.contains(vid) {
                out.push(*vid);
            }
        }
        return Ok(out);
    }
    let key = detail_key(&part.name);
    let sql = format!("SELECT v.id, {} FROM variants v JOIN products p ON p.id = v.product_id WHERE v.active = 1 AND p.active = 1", part.kind.column());
    let mut st = conn.prepare(&sql)?;
    let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = Vec::new();
    for row in rows {
        let (id, value) = row?;
        if detail_key(&value) == key {
            out.push(id);
        }
    }
    Ok(out)
}

fn pieces(conn: &Connection, part: &ComboPart) -> StoreResult<Vec<Piece>> {
    let mut out = Vec::new();
    for vid in part_variants(conn, part)? {
        let price: i64 = conn.query_row("SELECT price FROM variants WHERE id = ?1", [vid], |r| r.get(0))?;
        let pos = load_position(conn, vid)?;
        out.push(Piece { variant_id: vid, price: Paise(price), cost: pos.unit_cost(), on_hand: pos.qty });
    }
    Ok(out)
}

/// The safe price of one piece (GST included): cost plus the shop's minimum margin.
fn safe_price(conn: &Connection, p: &Piece) -> StoreResult<Paise> {
    let (margin, allowance) = crate::campaigns::pricing_settings(conn)?;
    Ok(retail_domain::pricing::floor_incl(p.cost, allowance, margin, crate::campaigns::gst_rate_at(conn, p.variant_id, p.price)?))
}

/// A part as the combo planner sees it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartFacts {
    pub name: String,
    /// Sizes and colours it covers, and those with stock.
    pub variants: i64,
    pub in_stock: i64,
    pub pieces: Qty,
    /// Selling prices of its pieces in stock (all of them when none is): lowest, usual (the
    /// middle one), highest.
    pub price_low: Paise,
    pub price_usual: Paise,
    pub price_high: Paise,
    /// What one piece cost the shop before GST, lowest and highest.
    pub cost_low: Paise,
    pub cost_high: Paise,
    /// The highest safe price among its pieces, and the usual piece's.
    pub safe_high: Paise,
    pub safe_usual: Paise,
    /// Pieces sold in the last 90 days.
    pub sold_90: Qty,
    /// Sizes and colours with no cost known.
    pub no_cost: i64,
}

/// What the planner says about a combo at a price (see the module notes).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComboCheck {
    pub parts: Vec<PartFacts>,
    /// One of each bought separately: the cheapest pieces, the usual ones, the dearest.
    pub normal_low: Paise,
    pub normal_usual: Paise,
    pub normal_high: Paise,
    /// The lowest combo price that keeps the minimum margin whichever pieces are chosen,
    /// and for the usual pieces.
    pub safe_any: Paise,
    pub safe_usual: Paise,
    /// A price to start from: about a tenth off the usual set and at least 5% off the
    /// cheapest, ending in 9, never below the safe price for any choice.
    pub suggested: Paise,
    /// At the price typed: what the customer saves (on the cheapest and dearest sets), and
    /// the shop's margin before GST (on the dearest-cost and cheapest-cost sets), in basis
    /// points.
    pub save_low: Paise,
    pub save_high: Paise,
    pub margin_low_bps: Option<i64>,
    pub margin_high_bps: Option<i64>,
    /// How many complete sets the stock makes.
    pub sets_in_stock: i64,
    /// What does not make sense, worst first: (kind "danger", "warning", or "info", words).
    pub advice: Vec<(String, String)>,
}

impl ComboCheck {
    /// Whether the combo can be approved at the price: it saves the customer something on
    /// some set and keeps the safe price on the usual set.
    pub fn can_approve(&self) -> bool {
        !self.advice.iter().any(|(k, _)| k == "danger")
    }
}

/// The middle of a list of prices.
fn middle(mut v: Vec<Paise>) -> Paise {
    if v.is_empty() {
        return Paise::ZERO;
    }
    v.sort();
    v[v.len() / 2]
}

/// A price ending in 9 rupees, at or above `p`: ₹942 is ₹949, ₹1,000 is ₹1,009.
fn ending_in_nine(p: Paise) -> Paise {
    let rupees = (p.0 + 99) / 100;
    let up = rupees + (9 - rupees.rem_euclid(10)).rem_euclid(10);
    Paise::from_rupees(up)
}

/// A price ending in 9 rupees, at or below `p`: ₹1,187.50 is ₹1,179.
fn nine_below(p: Paise) -> Paise {
    let rupees = p.0.div_euclid(100);
    Paise::from_rupees(rupees - (rupees - 9).rem_euclid(10))
}

/// The share of a GST-included price that is before GST, at about the garments' 5%.
fn before_gst(p: Paise, rate_bps: i64) -> Paise {
    Paise(div_round(p.0 as i128 * 10_000, (10_000 + rate_bps) as i128))
}

impl Store {
    /// What the combo planner says about `parts` at `price` (zero for no price yet).
    pub fn combo_check(&self, parts: &[ComboPart], price: Paise) -> StoreResult<ComboCheck> {
        let c = self.conn();
        let mut out = ComboCheck::default();
        let since = crate::clock::fmt_date(crate::clock::today() - time::Duration::days(90));
        let mut rate_bps = 500;
        for part in parts {
            let all = pieces(c, part)?;
            let stocked: Vec<&Piece> = all.iter().filter(|p| p.on_hand.is_positive()).collect();
            let shown: Vec<&Piece> = if stocked.is_empty() { all.iter().collect() } else { stocked.clone() };
            let mut f = PartFacts { name: part.name.clone(), variants: all.len() as i64, in_stock: stocked.len() as i64, ..Default::default() };
            f.pieces = stocked.iter().map(|p| p.on_hand).sum();
            if !shown.is_empty() {
                f.price_low = shown.iter().map(|p| p.price).min().unwrap_or_default();
                f.price_high = shown.iter().map(|p| p.price).max().unwrap_or_default();
                f.price_usual = middle(shown.iter().map(|p| p.price).collect());
                let costed: Vec<&&Piece> = shown.iter().filter(|p| p.cost.0 > 0).collect();
                f.no_cost = shown.len() as i64 - costed.len() as i64;
                f.cost_low = costed.iter().map(|p| p.cost).min().unwrap_or_default();
                f.cost_high = costed.iter().map(|p| p.cost).max().unwrap_or_default();
                let mut safes = Vec::new();
                for p in &costed {
                    safes.push((p.price, safe_price(c, p)?));
                }
                f.safe_high = safes.iter().map(|s| s.1).max().unwrap_or_default();
                // The usual piece's safe price: that of the piece nearest the usual price.
                f.safe_usual = safes.iter().min_by_key(|s| (s.0 - f.price_usual).abs()).map(|s| s.1).unwrap_or_default();
                if let Some(p) = costed.first() {
                    rate_bps = crate::campaigns::gst_rate_at(c, p.variant_id, p.price)?;
                }
            }
            let ids = part_variants(c, part)?;
            if !ids.is_empty() {
                let list = ids.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
                let sold: i64 = c.query_row(
                    &format!("SELECT COALESCE(SUM((l.qty - COALESCE((SELECT SUM(rq.qty) FROM sales_return_lines rq WHERE rq.invoice_line_id = l.id), 0))), 0) FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id WHERE i.status = 'final' AND i.date >= ?1 AND l.variant_id IN ({list})"),
                    [&since],
                    |r| r.get(0),
                )?;
                f.sold_90 = Qty(sold);
            }
            out.parts.push(f);
        }
        let sum = |g: fn(&PartFacts) -> Paise| out.parts.iter().map(g).sum::<Paise>();
        out.normal_low = sum(|f| f.price_low);
        out.normal_usual = sum(|f| f.price_usual);
        out.normal_high = sum(|f| f.price_high);
        out.safe_any = sum(|f| f.safe_high);
        out.safe_usual = sum(|f| f.safe_usual);
        out.sets_in_stock = out.parts.iter().map(|f| f.pieces.milli() / 1000).min().unwrap_or(0);
        // About a tenth off the usual set, and at least 5% off the cheapest so every choice
        // saves something; ending in 9, and never below the safe price for any choice.
        let aim = (out.normal_usual - out.normal_usual.mul_bps(1_000)).min(out.normal_low - out.normal_low.mul_bps(500));
        out.suggested = nine_below(aim).max(ending_in_nine(out.safe_any));

        let advice = &mut out.advice;
        if parts.len() < 2 {
            advice.push(("info".into(), "Choose at least two parts for the combo.".into()));
        }
        // The owner's items that go together (Promotion PRD §7.2), once there are any.
        let pairs = crate::pairs::all(c)?;
        if !pairs.is_empty() {
            let items: Vec<&ComboPart> = parts.iter().filter(|p| p.kind == PartKind::Item).collect();
            for (i, a) in items.iter().enumerate() {
                for b in &items[i + 1..] {
                    if !crate::pairs::allowed(&pairs, &a.name, &b.name) {
                        advice.push(("warning".into(), format!("{} and {} are not on your items that go together. Approving is your call; add the pair if they do go together.", a.name, b.name)));
                    }
                }
            }
        }
        for f in &out.parts {
            if f.variants == 0 {
                advice.push(("danger".into(), format!("{}: the shop has no items of it.", f.name)));
            } else if f.in_stock == 0 {
                advice.push(("warning".into(), format!("{}: none in stock, so no bill can have the combo until it comes in.", f.name)));
            }
            if f.no_cost > 0 {
                advice.push(("warning".into(), format!("{}: {} with no cost known; bills with them are checked against the others' safe prices.", f.name, if f.no_cost == 1 { "1 size or colour".to_string() } else { format!("{} sizes and colours", f.no_cost) })));
            }
        }
        if price.0 > 0 && parts.len() >= 2 {
            out.save_low = out.normal_low - price;
            out.save_high = out.normal_high - price;
            let ex = before_gst(price, rate_bps);
            let cost_high: Paise = out.parts.iter().map(|f| f.cost_high).sum();
            let cost_low: Paise = out.parts.iter().map(|f| f.cost_low).sum();
            if ex.0 > 0 {
                out.margin_low_bps = Some(div_round((ex - cost_high).0 as i128 * 10_000, ex.0 as i128));
                out.margin_high_bps = Some(div_round((ex - cost_low).0 as i128 * 10_000, ex.0 as i128));
            }
            if price >= out.normal_high {
                advice.push(("danger".into(), format!("{} is not a deal: one of each costs at most {} bought separately.", price.format_inr(), out.normal_high.format_inr())));
            } else if price >= out.normal_low {
                advice.push(("warning".into(), format!("Picking the cheapest of each ({}) saves nothing; the counter gives the combo only when it saves the customer money.", out.normal_low.format_inr())));
            }
            if out.safe_usual > Paise::ZERO && price < out.safe_usual {
                advice.push(("danger".into(), format!("{} is below the safe price of the usual pieces ({}). Most bills would not get the combo.", price.format_inr(), out.safe_usual.format_inr())));
            } else if price < out.safe_any {
                advice.push(("warning".into(), format!("Below the safe price when the dearest-cost pieces are chosen ({}); those bills do not get the combo.", out.safe_any.format_inr())));
            }
            if out.margin_low_bps.is_some_and(|m| m < 0) {
                advice.push(("danger".into(), "Some sets would sell below what they cost the shop.".into()));
            }
            if advice.is_empty() {
                let save = if out.save_low == out.save_high { out.save_low.format_inr() } else { format!("{} to {}", out.save_low.format_inr(), out.save_high.format_inr()) };
                advice.push(("success".into(), format!("Makes sense: every choice keeps your minimum margin and saves the customer {save}.")));
            }
        }
        Ok(out)
    }

    /// Combos worth trying, from the shop's own bills (see [`ComboIdea`]), best first.
    pub fn combo_ideas(&self) -> StoreResult<Vec<ComboIdea>> {
        let c = self.conn();
        let since = crate::clock::fmt_date(crate::clock::today() - time::Duration::days(365));
        // The items on each bill in the last year.
        let mut st = c.prepare(
            "SELECT DISTINCT l.invoice_id, p.item FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
             JOIN variants v ON v.id = l.variant_id JOIN products p ON p.id = v.product_id
             WHERE i.status = 'final' AND i.date >= ?1 AND trim(p.item) <> '' ORDER BY l.invoice_id",
        )?;
        let rows: Vec<(i64, String)> = st.query_map([&since], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        let mut bills: HashMap<i64, Vec<String>> = HashMap::new();
        let mut names: HashMap<String, String> = HashMap::new();
        for (bill, item) in rows {
            let key = detail_key(&item);
            names.entry(key.clone()).or_insert(item);
            let v = bills.entry(bill).or_default();
            if !v.contains(&key) {
                v.push(key);
            }
        }
        let mut pairs: HashMap<(String, String), i64> = HashMap::new();
        for items in bills.values() {
            for (i, a) in items.iter().enumerate() {
                for b in &items[i + 1..] {
                    let k = if a < b { (a.clone(), b.clone()) } else { (b.clone(), a.clone()) };
                    *pairs.entry(k).or_default() += 1;
                }
            }
        }
        let mut ideas: Vec<ComboIdea> = Vec::new();
        let mut together: Vec<((String, String), i64)> = pairs.into_iter().filter(|(_, n)| *n >= 2).collect();
        together.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        for ((a, b), n) in together.into_iter().take(3) {
            let parts = vec![ComboPart::of(PartKind::Item, &names[&a]), ComboPart::of(PartKind::Item, &names[&b])];
            ideas.push(ComboIdea { why: format!("Bought together on {n} bills in the last year"), parts, paired: false });
        }
        // Slow stock with a good seller: the item with the most stock unsold for 90 days, and
        // the item that sold the most pieces in the last 90 days.
        let slow = self.slow_stock_by(crate::clock::today(), 90, crate::cuts::ItemCut::Name, None)?;
        let best: Option<(String, i64)> = c
            .query_row(
                "SELECT p.item, SUM((l.qty - COALESCE((SELECT SUM(rq.qty) FROM sales_return_lines rq WHERE rq.invoice_line_id = l.id), 0))) AS kept FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id JOIN variants v ON v.id = l.variant_id JOIN products p ON p.id = v.product_id
                 WHERE i.status = 'final' AND i.date >= ?1 AND trim(p.item) <> '' GROUP BY lower(p.item) HAVING kept > 0 ORDER BY kept DESC LIMIT 1",
                [crate::clock::fmt_date(crate::clock::today() - time::Duration::days(90))],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok();
        if let (Some(s), Some((good, sold))) = (slow.iter().find(|s| !s.name.starts_with("No ") && s.key != crate::cuts::SERVICES), best)
            && detail_key(&s.name) != detail_key(&good)
        {
            ideas.push(ComboIdea {
                why: format!("Moves slow {} ({} at cost, no sale in 90 days) with {}, your best seller ({} sold in 90 days)", s.name, s.value.format_inr(), good, Qty(sold)),
                parts: vec![ComboPart::of(PartKind::Item, &s.name), ComboPart::of(PartKind::Item, &good)],
                paired: false,
            });
        }
        // Whether the owner's list has each idea's pair; those it has come first. An idea never
        // adds a pair by itself.
        let pairs = crate::pairs::all(c)?;
        for idea in &mut ideas {
            idea.paired = idea.parts.len() == 2 && crate::pairs::allowed(&pairs, &idea.parts[0].name, &idea.parts[1].name);
            if idea.paired {
                idea.why.push_str("; on your items that go together");
            } else if !pairs.is_empty() {
                idea.why.push_str("; not on your items that go together yet");
            }
        }
        ideas.sort_by_key(|i| !i.paired);
        Ok(ideas)
    }
}

/// A combo worth trying, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComboIdea {
    pub parts: Vec<ComboPart>,
    pub why: String,
    /// The owner's items that go together has this pair.
    pub paired: bool,
}

/// What a combo gives the lines of a bill: each line's part of the saving, or why the combo
/// is not on the bill (said on the lines of its parts).
pub(crate) struct ComboOnBill {
    pub off: Vec<Option<Paise>>,
    pub note: Option<String>,
}

/// Works a combo out on a bill (see the module notes). `taken` marks lines another combo
/// already used; lines with a counter discount, or a bill discount, keep the combo off
/// unless counter discounts may be added on top.
pub(crate) fn apply(conn: &Connection, cart: &Cart, name: &str, parts: &[ComboPart], price: Paise, stack: bool, taken: &[bool]) -> StoreResult<ComboOnBill> {
    let mut off = vec![None; cart.lines.len()];
    if !stack && cart.bill_discount > 0 {
        return Ok(ComboOnBill { off, note: Some(format!("Not in the {name}: the bill has a discount")) });
    }
    // Each part's pieces on the bill: (line, price), dearest first.
    let mut per_part: Vec<Vec<(usize, Paise)>> = Vec::new();
    for part in parts {
        let ids = part_variants(conn, part)?;
        let mut ps = Vec::new();
        for (i, l) in cart.lines.iter().enumerate() {
            let Some(vid) = l.variant_id else { continue };
            if l.is_service || taken[i] || !ids.contains(&vid) || (!stack && l.discount != CartDiscount::None) {
                continue;
            }
            for _ in 0..(l.qty / 1000).max(1) {
                ps.push((i, Paise(l.unit_price)));
            }
        }
        ps.sort_by(|a, b| b.1.cmp(&a.1));
        per_part.push(ps);
    }
    let sets = per_part.iter().map(Vec::len).min().unwrap_or(0);
    if sets == 0 {
        let missing: Vec<&str> = parts.iter().zip(&per_part).filter(|(_, p)| p.is_empty()).map(|(p, _)| p.name.as_str()).collect();
        return Ok(ComboOnBill { off, note: Some(format!("{name}: add {} for the combo price", missing.join(" and "))) });
    }
    // The dearest pieces of each part, a set at a time; parts that share pieces (a kurti that
    // is also in Womenswear) use each piece once.
    let mut used: HashMap<usize, i64> = HashMap::new();
    let mut chosen: Vec<(usize, Paise)> = Vec::new();
    let mut made = 0;
    'sets: for _ in 0..sets {
        let mut set = Vec::new();
        for ps in &per_part {
            let pick = ps.iter().find(|(line, _)| {
                let have = (cart.lines[*line].qty / 1000).max(1);
                (used.get(line).copied().unwrap_or(0) + set.iter().filter(|(l, _)| l == line).count() as i64) < have
            });
            match pick {
                Some(&p) => set.push(p),
                None => break 'sets,
            }
        }
        for (line, _) in &set {
            *used.entry(*line).or_default() += 1;
        }
        chosen.extend(set);
        made += 1;
    }
    if made == 0 {
        return Ok(ComboOnBill { off, note: Some(format!("{name}: add one of each part for the combo price")) });
    }
    let listed: Paise = chosen.iter().map(|c| c.1).sum();
    let combo = Paise(price.0 * made);
    if listed <= combo {
        return Ok(ComboOnBill { off, note: Some(format!("{name}: no saving on these pieces ({} bought separately)", listed.format_inr())) });
    }
    // The shop's minimum margin on the pieces chosen.
    let mut safe = Paise::ZERO;
    for (line, p) in &chosen {
        let vid = cart.lines[*line].variant_id.unwrap_or_default();
        let pos = load_position(conn, vid)?;
        if pos.unit_cost().0 > 0 {
            safe = safe + safe_price(conn, &Piece { variant_id: vid, price: *p, cost: pos.unit_cost(), on_hand: pos.qty })?;
        }
    }
    if combo < safe {
        return Ok(ComboOnBill { off, note: Some(format!("Not in the {name}: {} is below the safe price {} of these pieces", combo.format_inr(), safe.format_inr())) });
    }
    // The saving spread over the pieces in proportion to their price; the last takes what
    // rounding leaves, so the lines add up to it exactly.
    let saving = listed - combo;
    let mut by_line: Vec<(usize, Paise)> = Vec::new();
    for (line, p) in &chosen {
        match by_line.iter_mut().find(|(l, _)| l == line) {
            Some(x) => x.1 = x.1 + *p,
            None => by_line.push((*line, *p)),
        }
    }
    let mut given = Paise::ZERO;
    let n = by_line.len();
    for (k, (line, value)) in by_line.into_iter().enumerate() {
        let part = if k + 1 == n { saving - given } else { Paise(div_round(saving.0 as i128 * value.0 as i128, listed.0 as i128)) };
        given = given + part;
        off[line] = Some(part);
    }
    Ok(ComboOnBill { off, note: None })
}
