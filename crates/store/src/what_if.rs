//! Comparing offers before approving a sale (Promotion PRD §6 step 6, §16; built 2026-11-21).
//! For a sale being planned, two or three offers side by side, worked out from today's stock,
//! prices, costs, safe prices, and the shop's own sales in the last 90 days:
//!
//! - how many sizes and colours are in the sale and how many are left out (below the safe
//!   price, or no cost known), and the stock in it;
//! - what the customer saves on the usual piece (the middle price of the pieces in stock);
//! - the shop's margin before GST on the sale's pieces, beside the normal margin;
//! - how many more pieces the shop must sell in the sale to make the same profit as at full
//!   price (Promotion PRD §9.5);
//! - what happens at three guesses for the sale's days: sales at the usual pace, up by the
//!   owner's guess (50% at first), and up by twice that: pieces sold, stock left, the sale's
//!   discount, and gross profit; beside what the usual pace makes with no sale.
//!
//! Every figure that looks ahead is a guess from the stated pace and the owner's number, never
//! a forecast (Promotion PRD §16: "assumption-based until supported by a validated model").
//! Sizes and colours with no sale in 90 days add nothing to the guesses; the result says how
//! many there are.

use retail_domain::money::div_round;
use retail_domain::{Paise, Qty};

use crate::campaigns::{SaleOff, SaleScope, SaleTerms, deal_in_words, in_scope, pricing_settings, worst_piece_price};
use crate::clock::{fmt_date, today};
use crate::posting::load_position;
use crate::{Store, StoreResult};

/// The share the owner guesses sales go up by while a sale is on, at first.
pub const FIRST_LIFT_BPS: i64 = 5_000;

/// One guess at the sale's days.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// How much faster than the usual pace, in basis points (10 000 is the usual pace).
    pub pace_bps: i64,
    pub pieces: Qty,
    /// Stock in the sale left at the end.
    pub left: Qty,
    /// What the sale takes off those pieces.
    pub off: Paise,
    /// Sales before GST less the pieces' cost.
    pub profit: Paise,
}

/// One offer compared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Scenario {
    /// The sale with this offer (the plan's other terms unchanged).
    pub terms: SaleTerms,
    /// "20% off", "buy 2 get 1 free".
    pub words: String,
    /// Whether it is the offer typed in the plan.
    pub typed: bool,
    /// Sizes and colours in the sale, and those left out (below the safe price or no cost).
    pub in_sale: i64,
    pub left_out: i64,
    /// Stock in the sale.
    pub pieces: Qty,
    /// The usual piece's price and its price in the sale.
    pub usual_price: Paise,
    pub usual_sale_price: Paise,
    /// Margin before GST on the sale's stock, in the sale and at full price (basis points).
    pub margin_bps: Option<i64>,
    pub normal_margin_bps: Option<i64>,
    /// Pieces needed in the sale for every piece at full price to make the same profit, in
    /// hundredths (160 is 1.6 times); None when a sale piece makes no profit.
    pub volume_x100: Option<i64>,
    /// At the usual pace, up by the owner's guess, and up by twice that.
    pub outcomes: [Outcome; 3],
}

/// The comparison (see the module notes).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WhatIf {
    /// The sale's days.
    pub days: i64,
    /// The owner's guess, in basis points.
    pub lift_bps: i64,
    /// The usual pace without a sale over the sale's days (of the typed offer's items): pieces
    /// and gross profit.
    pub normal_pieces: Qty,
    pub normal_profit: Paise,
    /// Sizes and colours in stock with no sale in the last 90 days (they add nothing to the
    /// guesses).
    pub unsold: i64,
    pub scenarios: Vec<Scenario>,
}

/// One size or colour in stock, as the comparison uses it.
struct Piece {
    variant_id: i64,
    price: Paise,
    cost: Paise,
    stock: i64,
    /// Pieces (milli) sold in the last 90 days.
    sold_90: i64,
}

fn before_gst(p: Paise, rate_bps: i64) -> Paise {
    Paise(div_round(p.0 as i128 * 10_000, (10_000 + rate_bps) as i128))
}

fn margin(sales_ex: Paise, cost: Paise) -> Option<i64> {
    (sales_ex.0 > 0).then(|| div_round((sales_ex - cost).0 as i128 * 10_000, sales_ex.0 as i128))
}

/// The offers to compare with the one typed, each with the pieces a bill needs: one lighter,
/// and one deeper (the deepest that keeps every item at or above its safe price, when that is
/// not the one typed). Buy X get Y free compares buying one fewer and one more.
fn alternatives(t: &SaleTerms, deepest_safe: i64) -> Vec<(SaleOff, i64)> {
    let mut out = vec![(t.off, t.min_pieces)];
    match t.off {
        SaleOff::Percent(p) => {
            if p - 1_000 >= 500 {
                out.push((SaleOff::Percent(p - 1_000), t.min_pieces));
            }
            if deepest_safe >= 500 && deepest_safe != p {
                out.push((SaleOff::Percent(deepest_safe), t.min_pieces));
            } else if p + 1_000 <= 9_000 {
                out.push((SaleOff::Percent(p + 1_000), t.min_pieces));
            }
        }
        SaleOff::Amount(a) => {
            let tens = |x: i64| Paise((x + 500) / 1_000 * 1_000).max(Paise::from_rupees(10));
            out.push((SaleOff::Amount(tens(a.0 / 2)), t.min_pieces));
            out.push((SaleOff::Amount(tens(a.0 * 3 / 2)), t.min_pieces));
        }
        SaleOff::Free(y) => {
            let buy = t.min_pieces - y;
            if buy > 1 {
                out.push((SaleOff::Free(y), y + buy - 1));
            }
            out.push((SaleOff::Free(y), y + buy + 1));
        }
        SaleOff::Combo(_) => {}
    }
    let mut picked: Vec<(SaleOff, i64)> = Vec::new();
    for o in out {
        if !picked.contains(&o) {
            picked.push(o);
        }
    }
    picked
}

impl Store {
    /// Two or three offers for the sale `t` side by side (see the module notes); `lift_bps` is
    /// the owner's guess at how much sales go up while it is on. Empty for a combo or a sale
    /// on chosen items, which have their own planners.
    pub fn what_if(&self, t: &SaleTerms, lift_bps: i64) -> StoreResult<WhatIf> {
        let c = self.conn();
        let lift_bps = lift_bps.clamp(0, 50_000);
        let days = ((t.ends - t.starts).whole_days() + 1).max(1);
        let mut out = WhatIf { days, lift_bps, ..Default::default() };
        if matches!(t.scope, SaleScope::Combo(_) | SaleScope::Items(_)) || matches!(t.off, SaleOff::Combo(_)) {
            return Ok(out);
        }
        let (margin_bps, allowance) = pricing_settings(c)?;
        let since = fmt_date(today() - time::Duration::days(90));
        let mut pieces = Vec::new();
        let mut no_cost = 0;
        let mut sold_st = c.prepare("SELECT COALESCE(SUM((l.qty - COALESCE((SELECT SUM(rq.qty) FROM sales_return_lines rq WHERE rq.invoice_line_id = l.id), 0))), 0) FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id WHERE i.status = 'final' AND i.date >= ?1 AND l.variant_id = ?2")?;
        for (vid, _, price) in in_scope(c, &t.scope)? {
            let pos = load_position(c, vid)?;
            if !pos.qty.is_positive() {
                continue;
            }
            if pos.unit_cost().0 <= 0 {
                no_cost += 1;
                continue;
            }
            let sold_90: i64 = sold_st.query_row(rusqlite::params![since, vid], |r| r.get(0))?;
            pieces.push(Piece { variant_id: vid, price, cost: pos.unit_cost(), stock: pos.qty.milli(), sold_90: sold_90.max(0) });
        }
        out.unsold = pieces.iter().filter(|p| p.sold_90 == 0).count() as i64;
        let rate = |p: &Piece, each: Paise| crate::campaigns::gst_rate_at(c, p.variant_id, each);
        let safe = |p: &Piece, each: Paise| -> StoreResult<Paise> { Ok(retail_domain::pricing::floor_incl(p.cost, allowance, margin_bps, rate(p, each)?)) };
        // The deepest share, in steps of 5%, that keeps every piece at or above its safe price.
        let mut deepest = 9_000;
        for p in &pieces {
            let mut step = deepest;
            while step >= 500 {
                let each = p.price - p.price.mul_bps(step);
                if each >= safe(p, each)? {
                    break;
                }
                step -= 500;
            }
            deepest = deepest.min(step.max(0));
        }
        // The usual pace over the sale's days, with no sale: (pieces milli, profit).
        let pace = |p: &Piece, mult_bps: i64| -> i64 { (div_round(p.sold_90 as i128 * days as i128 * mult_bps as i128, 90 * 10_000)).min(p.stock).max(0) };
        for p in &pieces {
            let q = pace(p, 10_000);
            out.normal_pieces += Qty(q);
            out.normal_profit += Qty(q).times(before_gst(p.price, rate(p, p.price)?) - p.cost);
        }
        let mut prices: Vec<Paise> = pieces.iter().map(|p| p.price).collect();
        prices.sort();
        let usual = prices.get(prices.len() / 2).copied().unwrap_or_default();
        let mults = [10_000, 10_000 + lift_bps, 10_000 + 2 * lift_bps];
        for (i, (off, min_pieces)) in alternatives(t, deepest).into_iter().enumerate() {
            let mut st = t.clone();
            st.off = off;
            st.min_pieces = min_pieces;
            let mut sc = Scenario {
                words: deal_in_words(&st),
                typed: i == 0,
                in_sale: 0,
                left_out: no_cost,
                pieces: Qty::ZERO,
                usual_price: usual,
                usual_sale_price: worst_piece_price(&st, 0, usual),
                margin_bps: None,
                normal_margin_bps: None,
                volume_x100: None,
                outcomes: Default::default(),
                terms: st.clone(),
            };
            let (mut sale_ex, mut sale_cost, mut full_ex) = (Paise::ZERO, Paise::ZERO, Paise::ZERO);
            let (mut w_full, mut w_sale) = (0i128, 0i128);
            for (k, m) in mults.iter().enumerate() {
                sc.outcomes[k].pace_bps = *m;
            }
            for p in &pieces {
                let each = worst_piece_price(&st, p.variant_id, p.price);
                if each < safe(p, each)? {
                    sc.left_out += 1;
                    continue;
                }
                sc.in_sale += 1;
                sc.pieces += Qty(p.stock);
                let ex = before_gst(each, rate(p, each)?);
                let ex_full = before_gst(p.price, rate(p, p.price)?);
                sale_ex += Qty(p.stock).times(ex);
                full_ex += Qty(p.stock).times(ex_full);
                sale_cost += Qty(p.stock).times(p.cost);
                // Weights for the volume needed: the pace, or the stock with no sales at all.
                let w = if p.sold_90 > 0 { p.sold_90 } else { p.stock } as i128;
                w_full += w * (ex_full - p.cost).0 as i128;
                w_sale += w * (ex - p.cost).0 as i128;
                for (k, m) in mults.iter().enumerate() {
                    let q = Qty(pace(p, *m));
                    let o = &mut sc.outcomes[k];
                    o.pieces += q;
                    o.off += q.times(p.price - each);
                    o.profit += q.times(ex - p.cost);
                }
            }
            for o in &mut sc.outcomes {
                o.left = sc.pieces - o.pieces;
            }
            sc.margin_bps = margin(sale_ex, sale_cost);
            sc.normal_margin_bps = margin(full_ex, sale_cost);
            sc.volume_x100 = (w_sale > 0).then(|| div_round(w_full * 100, w_sale) as i64);
            out.scenarios.push(sc);
        }
        // Lightest first.
        out.scenarios.sort_by_key(|s| std::cmp::Reverse(s.usual_sale_price));
        Ok(out)
    }

    /// The middle bill (with GST) of the last 90 days, for a spend threshold to aim at; zero
    /// with no bills.
    pub fn usual_bill(&self) -> StoreResult<Paise> {
        let mut st = self.conn().prepare("SELECT total FROM sales_invoices WHERE status = 'final' AND tailoring_order_id IS NULL AND date >= ?1 ORDER BY total")?;
        let totals: Vec<i64> = st.query_map([fmt_date(today() - time::Duration::days(90))], |r| r.get(0))?.collect::<Result<_, _>>()?;
        Ok(Paise(totals.get(totals.len() / 2).copied().unwrap_or(0)))
    }
}
