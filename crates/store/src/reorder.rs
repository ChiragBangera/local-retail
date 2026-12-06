//! What should I order? (Stock and Vendor Intelligence PRD, Stage A): plain reorder
//! suggestions from recent sales and the reorder level, with what each vendor charged last,
//! so the owner decides and can start a vendor bill draft. Nothing here changes stock or
//! the books; a draft does that only once the owner checks and posts it.

use std::collections::HashMap;

use retail_domain::{Paise, Qty};
use rusqlite::params;
use time::Duration;

use crate::clock::{fmt_date, parse_date, today};
use crate::purchase::{PurchaseDraft, PurchaseLineDraft};
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// Why an item is on the list, most urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReorderReason {
    /// None left, and it sells or has a reorder level.
    Out,
    /// At or below the reorder level the owner set.
    Low,
    /// Will run out within two weeks at the recent rate.
    Fast,
}

impl ReorderReason {
    pub fn title(self) -> &'static str {
        match self {
            ReorderReason::Out => "Out of stock",
            ReorderReason::Low => "Running low",
            ReorderReason::Fast => "Selling fast",
        }
    }
}

/// What the owner chose: sales over how many days, and how many days the order should last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReorderDays {
    pub lookback: i64,
    pub cover: i64,
}

impl Default for ReorderDays {
    fn default() -> Self {
        ReorderDays { lookback: 30, cover: 30 }
    }
}

/// What a vendor charged for one piece (or metre) on a posted bill, after discount, before GST.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorPrice {
    pub vendor_id: i64,
    pub vendor: String,
    pub date: String,
    pub net_rate: Paise,
    pub rate: Paise,
    pub discount_bps: i64,
    pub gst_rate_bps: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReorderLine {
    pub variant_id: i64,
    pub name: String,
    pub brand: String,
    pub size: String,
    pub color: String,
    pub sku: String,
    /// Sold by the metre.
    pub metres: bool,
    pub reason: ReorderReason,
    pub on_hand: Qty,
    /// On vendor bill drafts not yet posted, counted as already ordered.
    pub in_drafts: Qty,
    /// Sold in the last `lookback` days, less what customers brought back.
    pub sold: Qty,
    /// Days the stock lasts at that rate, when it sells.
    pub days_left: Option<i64>,
    pub reorder_level: i64,
    pub suggested: Qty,
    /// Most of what sold went at 20% off or more, so the rate may not hold at full price.
    pub mostly_discounted: bool,
    pub last: Option<VendorPrice>,
    /// The lowest price paid in the last 12 months, when it differs from the last one.
    pub cheapest: Option<VendorPrice>,
    /// Why, in words: "Sold 9 in the last 30 days; 3 left, enough for about 10 days."
    pub why: String,
}

fn units(q: Qty, metres: bool) -> String {
    let n = q.to_string();
    if metres { format!("{n} m") } else { n }
}

impl Store {
    pub fn reorder_days(&self) -> ReorderDays {
        let d = ReorderDays::default();
        let get = |k: &str, v: i64| self.setting(k).ok().flatten().and_then(|x| x.parse().ok()).unwrap_or(v);
        ReorderDays { lookback: get("reorder.lookback", d.lookback), cover: get("reorder.cover", d.cover) }
    }

    pub fn set_reorder_days(&mut self, owner: &User, d: ReorderDays) -> StoreResult<()> {
        require_owner(owner)?;
        if !(7..=365).contains(&d.lookback) || !(7..=180).contains(&d.cover) {
            return invalid("Look back 7 to 365 days, and order for 7 to 180 days");
        }
        self.set_setting("reorder.lookback", &d.lookback.to_string())?;
        self.set_setting("reorder.cover", &d.cover.to_string())
    }

    /// Items to think about ordering, most urgent first. Items the owner stopped selling are
    /// never suggested (clearance and end of line are not reordered), nor those the owner
    /// stopped reordering (Promotion PRD §5.7).
    pub fn reorder_suggestions(&self) -> StoreResult<Vec<ReorderLine>> {
        let c = self.conn();
        let t = today();
        let days = self.reorder_days();
        let from = fmt_date(t - Duration::days(days.lookback - 1));
        // Sold and returned per size and colour in the window; the share sold at 20% off or more.
        // The window's bills first, then their lines (CROSS JOIN keeps that order): left to
        // itself SQLite read every sale line ever, in item order, to save a sort (2026-11-28:
        // 110 ms on a busy year, 5 ms this way).
        // A size's pieces at older prices count with its current row (PRD §28): one line per
        // size, whatever price its pieces sell at.
        let current: HashMap<i64, i64> = c.prepare("SELECT id, newer_id FROM variants WHERE newer_id IS NOT NULL")?.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        let cur = |v: i64| current.get(&v).copied().unwrap_or(v);
        let mut sold: HashMap<i64, (i64, i64)> = HashMap::new();
        let mut st = c.prepare(
            "SELECT l.variant_id, SUM(l.qty), SUM(CASE WHEN l.gross > 0 AND (l.line_discount + l.bill_share) * 5 >= l.gross THEN l.qty ELSE 0 END)
             FROM sales_invoices i CROSS JOIN sales_lines l ON l.invoice_id = i.id
             WHERE i.status = 'final' AND i.date >= ?1 AND l.variant_id IS NOT NULL AND l.is_service = 0 GROUP BY l.variant_id",
        )?;
        for r in st.query_map([&from], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))? {
            let (v, q, d) = r?;
            let e = sold.entry(cur(v)).or_default();
            e.0 += q;
            e.1 += d;
        }
        let mut st = c.prepare("SELECT l.variant_id, SUM(l.qty) FROM sales_return_lines l JOIN sales_returns r ON r.id = l.return_id WHERE r.date >= ?1 GROUP BY l.variant_id")?;
        for r in st.query_map([&from], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
            let (v, q) = r?;
            sold.entry(cur(v)).or_default().0 -= q;
        }
        let mut drafts: HashMap<i64, i64> = HashMap::new();
        for r in c
            .prepare("SELECT l.variant_id, SUM(l.qty) FROM purchase_lines l JOIN purchase_bills b ON b.id = l.bill_id WHERE b.status = 'draft' GROUP BY l.variant_id")?
            .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
        {
            let (v, q) = r?;
            *drafts.entry(cur(v)).or_default() += q;
        }
        let items: Vec<(i64, String, String, String, String, String, String, i64, i64)> = c
            .prepare(
                "SELECT v.id, p.name, p.brand, v.size, v.color, v.sku, p.unit, p.reorder_level,
                        COALESCE(s.qty, 0) + COALESCE((SELECT SUM(o.qty) FROM variants w JOIN stock_balances o ON o.variant_id = w.id WHERE w.newer_id = v.id), 0)
                 FROM variants v JOIN products p ON p.id = v.product_id LEFT JOIN stock_balances s ON s.variant_id = v.id
                 WHERE v.active = 1 AND v.newer_id IS NULL AND p.active = 1 AND p.stop_reorder = 0 ORDER BY p.name, v.id",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)))?
            .collect::<Result<_, _>>()?;
        let year_ago = fmt_date(t - Duration::days(365));
        let mut out = Vec::new();
        for (vid, name, brand, size, color, sku, unit, level, on_hand) in items {
            let (sold_q, discounted) = sold.get(&vid).copied().unwrap_or((0, 0));
            let sold_q = sold_q.max(0);
            let metres = unit.eq_ignore_ascii_case("MTR");
            let in_drafts = drafts.get(&vid).copied().unwrap_or(0);
            let level_milli = level * 1000;
            let reason = if on_hand <= 0 && (sold_q > 0 || level > 0) {
                ReorderReason::Out
            } else if level > 0 && on_hand <= level_milli {
                ReorderReason::Low
            } else if sold_q > 0 && on_hand * days.lookback < sold_q * 14 {
                ReorderReason::Fast
            } else {
                continue;
            };
            // Enough for the chosen days at the recent rate, and above the reorder level.
            let by_rate = (sold_q * days.cover + days.lookback - 1) / days.lookback;
            let target = by_rate.max(if level > 0 { level_milli + 1000 } else { 0 });
            let need = (target - on_hand.max(0) - in_drafts).max(0);
            let suggested = Qty((need + 999) / 1000 * 1000);
            let days_left = (sold_q > 0).then(|| (on_hand.max(0) * days.lookback / sold_q).max(0));
            let history = self.vendor_cost_history(vid)?;
            let price = |h: &crate::reports::VendorCost| VendorPrice {
                vendor_id: h.vendor_id,
                vendor: h.vendor.clone(),
                date: h.bill_date.clone(),
                net_rate: h.net_rate,
                rate: h.rate,
                discount_bps: h.discount_bps,
                gst_rate_bps: h.gst_rate_bps,
            };
            let last = history.first().map(price);
            let cheapest = history
                .iter()
                .filter(|h| h.bill_date >= year_ago)
                .min_by(|a, b| a.net_rate.cmp(&b.net_rate).then(b.bill_date.cmp(&a.bill_date)))
                .map(price)
                .filter(|p| last.as_ref().is_some_and(|l| p.net_rate < l.net_rate));
            let mut why = if sold_q > 0 {
                format!("Sold {} in the last {} days", units(Qty(sold_q), metres), days.lookback)
            } else {
                format!("No sale in the last {} days", days.lookback)
            };
            why.push_str(&format!("; {} left", units(Qty(on_hand), metres)));
            if let Some(d) = days_left.filter(|_| on_hand > 0) {
                why.push_str(&format!(", enough for about {d} days"));
            }
            if level > 0 {
                why.push_str(&format!("; reorder level {level}"));
            }
            if in_drafts > 0 {
                why.push_str(&format!("; {} already on a vendor bill draft", units(Qty(in_drafts), metres)));
            }
            why.push('.');
            out.push(ReorderLine {
                variant_id: vid,
                name,
                brand,
                size,
                color,
                sku,
                metres,
                reason,
                on_hand: Qty(on_hand),
                in_drafts: Qty(in_drafts),
                sold: Qty(sold_q),
                days_left,
                reorder_level: level,
                suggested,
                mostly_discounted: sold_q > 0 && discounted * 2 > sold_q,
                last,
                cheapest,
                why,
            });
        }
        out.sort_by(|a, b| a.reason.cmp(&b.reason).then(b.sold.cmp(&a.sold)).then(a.name.cmp(&b.name)));
        Ok(out)
    }

    /// Starts a vendor bill draft for `vendor_id` with the chosen items and quantities, at
    /// the vendor's last rate and discount for each (or 0 to fill in). Owner only. The draft
    /// changes nothing until the owner checks and posts it in Add stock.
    pub fn draft_from_reorder(&mut self, owner: &User, vendor_id: i64, lines: &[(i64, Qty)]) -> StoreResult<i64> {
        require_owner(owner)?;
        let lines: Vec<&(i64, Qty)> = lines.iter().filter(|(_, q)| q.is_positive()).collect();
        if lines.is_empty() {
            return invalid("Choose at least one item with a quantity to order");
        }
        let mut draft_lines = Vec::new();
        for (vid, qty) in lines {
            let history = self.vendor_cost_history(*vid)?;
            let from_vendor = history.iter().find(|h| h.vendor_id == vendor_id).or(history.first());
            draft_lines.push(PurchaseLineDraft {
                variant_id: *vid,
                qty: *qty,
                rate: from_vendor.map(|h| h.rate).unwrap_or(Paise::ZERO),
                discount_bps: from_vendor.map(|h| h.discount_bps).unwrap_or(0),
                gst_rate_bps: from_vendor.map(|h| h.gst_rate_bps).unwrap_or(500),
..Default::default()
});
        }
        let t = today();
        let draft = PurchaseDraft {
            vendor_id,
            supplier_bill_no: String::new(),
            bill_date: t,
            received_date: t,
            bill_discount: Default::default(),
            round_off: Paise::ZERO,
            notes: "From What should I order. Check quantities and rates against the vendor's bill before adding to stock.".into(),
            lines: draft_lines,
        };
        // What was suggested against what was ordered, for each item (outcome records).
        let suggestions = self.reorder_suggestions()?;
        let days = self.reorder_days();
        let records: Vec<(i64, Qty, Qty, Qty, Qty, String)> = draft
            .lines
            .iter()
            .map(|l| {
                let s = suggestions.iter().find(|s| s.variant_id == l.variant_id);
                let on_hand = s.map(|s| s.on_hand).unwrap_or_else(|| crate::posting::load_position(self.conn(), l.variant_id).map(|p| p.qty).unwrap_or_default());
                (l.variant_id, s.map(|s| s.suggested).unwrap_or(Qty::ZERO), l.qty, on_hand, s.map(|s| s.sold).unwrap_or(Qty::ZERO), s.map(|s| s.reason.title().to_string()).unwrap_or_default())
            })
            .collect();
        let id = self.save_purchase_draft(owner, None, &draft)?;
        self.tx(|tx| {
            let last_bill: i64 = tx.query_row("SELECT COALESCE(MAX(id), 0) FROM sales_invoices", [], |r| r.get(0))?;
            for (vid, suggested, ordered, on_hand, sold, reason) in &records {
                tx.execute(
                    "INSERT INTO reorder_records(made_at, made_by, bill_id, variant_id, suggested, ordered, on_hand, sold_before, lookback_days, cover_days, reason, after_invoice)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    rusqlite::params![crate::clock::now_string(), owner.id, id, vid, suggested.0, ordered.0, on_hand.0, sold.0, days.lookback, days.cover, reason, last_bill],
                )?;
            }
            crate::posting::audit(tx, Some(owner.id), "reorder.draft", "purchase_bill", Some(id), &format!("{} items", draft.lines.len()))
        })?;
        Ok(id)
    }

    /// Vendors the shop has bought from, most recent first, for the draft's vendor menu.
    pub fn recent_vendors(&self) -> StoreResult<Vec<(i64, String)>> {
        let mut st = self.conn().prepare(
            "SELECT v.id, v.name FROM vendors v LEFT JOIN purchase_bills b ON b.vendor_id = v.id AND b.status = 'posted'
             GROUP BY v.id ORDER BY MAX(b.bill_date) IS NULL, MAX(b.bill_date) DESC, v.name",
        )?;
        let rows = st.query_map(params![], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

/// "₹520.00 from Metro on 03 Oct 2026".
pub fn price_words(p: &VendorPrice) -> String {
    let d = parse_date(&p.date).map(crate::clock::display_date).unwrap_or_else(|_| p.date.clone());
    format!("{} from {} on {d}", p.net_rate.format_inr(), p.vendor)
}
