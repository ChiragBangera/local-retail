//! Vendor history and comparison (Stock and Vendor Intelligence PRD §15 Stage A, built
//! 2026-11-22): what each vendor supplied in a period, what went back to them and what was
//! claimed, the margin their goods are expected to make at today's prices, and how their rates
//! moved from one bill to the next; items bought from more than one vendor side by side; and
//! the vendor's terms (credit days, days to arrive, smallest order), typed by the owner.
//!
//! Only posted vendor bills count; drafts change nothing until they are checked. Rates are what
//! one piece (or metre) really cost: the bill's taxable value of the line divided by its
//! quantity, after the vendor's discount and before GST.

use std::collections::{BTreeMap, HashMap};

use retail_domain::money::div_round;
use retail_domain::{Paise, Qty};
use rusqlite::params;
use time::Date;

use crate::clock::fmt_date;
use crate::posting::audit;
use crate::setup::{User, require_owner};
use crate::{Store, StoreResult, invalid};

/// What the owner noted about a vendor's terms. Zero means not noted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VendorTerms {
    /// Days the shop has to pay a bill.
    pub credit_days: i64,
    /// Days from ordering to the goods arriving.
    pub lead_days: i64,
    /// The smallest order the vendor takes, before GST.
    pub min_order: Paise,
}

/// One item (all its sizes and colours) a vendor supplied in the period.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorItem {
    pub product_id: i64,
    pub name: String,
    pub brand: String,
    pub metres: bool,
    pub qty: Qty,
    /// Taxable value of what was bought.
    pub value: Paise,
    pub bills: i64,
    pub last_date: String,
    /// The lowest and highest rate on the latest bill (sizes can cost differently).
    pub last_low: Paise,
    pub last_high: Paise,
    /// The biggest change on a size or colour bought again, latest bill against the bill
    /// before it from this vendor, in basis points; `None` when nothing was bought twice.
    pub change_bps: Option<i64>,
    /// That size or colour's rate on the earlier bill.
    pub was: Paise,
    /// Expected gross margin on what was bought, at today's prices before GST.
    pub margin_bps: Option<i64>,
    /// Sent back to this vendor in the period.
    pub sent_back: Qty,
}

/// What a vendor supplied in a period, and how it went.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VendorHistory {
    pub terms: VendorTerms,
    pub bills: i64,
    /// Taxable value bought.
    pub bought: Paise,
    /// Taxable value sent back (debit notes).
    pub sent_back: Paise,
    pub returns: i64,
    pub claims: i64,
    pub claims_open: i64,
    pub claims_value: Paise,
    pub margin_bps: Option<i64>,
    /// Items whose rate went up or down on the latest bill.
    pub went_up: i64,
    pub went_down: i64,
    /// Most bought first.
    pub items: Vec<VendorItem>,
}

impl VendorHistory {
    /// What was sent back as a share of what was bought, in basis points.
    pub fn sent_back_bps(&self) -> Option<i64> {
        (self.bought.0 > 0).then(|| div_round(self.sent_back.0 as i128 * 10_000, self.bought.0 as i128))
    }
}

/// One vendor's side of an item bought from more than one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparedVendor {
    pub vendor_id: i64,
    pub vendor: String,
    pub qty: Qty,
    /// Average rate over every size and colour bought from them in the period.
    pub avg_rate: Paise,
    pub last_date: String,
    pub last_low: Paise,
    pub last_high: Paise,
    pub sent_back: Qty,
    pub claims: i64,
    pub margin_bps: Option<i64>,
}

/// An item bought from two or more vendors in the period.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComparedItem {
    pub product_id: i64,
    pub name: String,
    pub brand: String,
    pub metres: bool,
    /// Cheapest average rate first.
    pub vendors: Vec<ComparedVendor>,
    /// How much dearer the dearest is than the cheapest, in basis points.
    pub gap_bps: i64,
}

/// One posted vendor bill line.
#[derive(Debug, Clone)]
struct Line {
    vendor_id: i64,
    vendor: String,
    bill_id: i64,
    date: String,
    product_id: i64,
    name: String,
    brand: String,
    metres: bool,
    variant_id: i64,
    qty: Qty,
    taxable: Paise,
    price: Paise,
}

impl Line {
    fn rate(&self) -> Paise {
        rate_of(self.taxable, self.qty)
    }
}

/// Taxable value for one whole unit, to the nearest paisa.
fn rate_of(value: Paise, qty: Qty) -> Paise {
    if qty.0 <= 0 { Paise::ZERO } else { Paise(div_round(value.0 as i128 * 1000, qty.0 as i128)) }
}

fn share(part: i64, whole: i64) -> Option<i64> {
    (whole > 0).then(|| div_round(part as i128 * 10_000, whole as i128))
}

impl Store {
    pub fn vendor_terms(&self, vendor_id: i64) -> StoreResult<VendorTerms> {
        Ok(self.conn().query_row("SELECT payment_terms_days, lead_days, min_order FROM vendors WHERE id = ?1", [vendor_id], |r| {
            Ok(VendorTerms { credit_days: r.get(0)?, lead_days: r.get(1)?, min_order: Paise(r.get(2)?) })
        })?)
    }

    /// The owner notes a vendor's terms: credit days, days to arrive, and the smallest order.
    pub fn set_vendor_terms(&mut self, owner: &User, vendor_id: i64, t: VendorTerms) -> StoreResult<()> {
        require_owner(owner)?;
        if !(0..=365).contains(&t.credit_days) {
            return invalid("Days to pay must be between 0 and 365");
        }
        if !(0..=365).contains(&t.lead_days) {
            return invalid("Days to arrive must be between 0 and 365");
        }
        if t.min_order.0 < 0 {
            return invalid("The smallest order cannot be below zero");
        }
        let name: String = self.conn().query_row("SELECT name FROM vendors WHERE id = ?1", [vendor_id], |r| r.get(0)).map_err(|_| crate::StoreError::NotFound("Vendor".into()))?;
        self.tx(|tx| {
            tx.execute("UPDATE vendors SET payment_terms_days = ?1, lead_days = ?2, min_order = ?3 WHERE id = ?4", params![t.credit_days, t.lead_days, t.min_order.0, vendor_id])?;
            audit(tx, Some(owner.id), "vendor.terms", "vendor", Some(vendor_id), &format!("{name}: {} days to pay, {} days to arrive, smallest order {}", t.credit_days, t.lead_days, t.min_order.format_inr()))?;
            Ok(())
        })
    }

    /// Posted vendor bill lines up to `to`, oldest first; one vendor's, or everyone's. Without
    /// input credit (Composition, not registered) what a line cost includes its GST.
    fn bought_lines(&self, vendor_id: Option<i64>, to: Date) -> StoreResult<Vec<Line>> {
        let mut st = self.conn().prepare(
            "SELECT b.vendor_id, vn.name, b.id, b.bill_date, p.id, p.name, p.brand, p.unit, l.variant_id, l.qty,
                    l.taxable + CASE WHEN (SELECT gst_scheme FROM company WHERE id = 1) = 'regular' THEN 0 ELSE l.tax END, v.price
             FROM purchase_lines l
             JOIN purchase_bills b ON b.id = l.bill_id
             JOIN vendors vn ON vn.id = b.vendor_id
             JOIN variants v ON v.id = l.variant_id
             JOIN products p ON p.id = v.product_id
             WHERE b.status = 'posted' AND l.qty > 0 AND b.bill_date <= ?1 AND (?2 IS NULL OR b.vendor_id = ?2)
             ORDER BY b.bill_date, b.id, l.line_no",
        )?;
        let rows = st.query_map(params![fmt_date(to), vendor_id], |r| {
            Ok(Line {
                vendor_id: r.get(0)?,
                vendor: r.get(1)?,
                bill_id: r.get(2)?,
                date: r.get(3)?,
                product_id: r.get(4)?,
                name: r.get(5)?,
                brand: r.get(6)?,
                metres: r.get::<_, String>(7)?.eq_ignore_ascii_case("MTR"),
                variant_id: r.get(8)?,
                qty: Qty(r.get(9)?),
                taxable: Paise(r.get(10)?),
                price: Paise(r.get(11)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Selling price before GST, for each size or colour, at today's price.
    fn price_before_gst(&self, cache: &mut HashMap<i64, Paise>, l: &Line) -> StoreResult<Paise> {
        if let Some(p) = cache.get(&l.variant_id) {
            return Ok(*p);
        }
        let gst = crate::campaigns::gst_rate_at(self.conn(), l.variant_id, l.price)?;
        let p = Paise(div_round(l.price.0 as i128 * 10_000, (10_000 + gst) as i128));
        cache.insert(l.variant_id, p);
        Ok(p)
    }

    /// Expected margin on these lines: (price before GST less cost) over price before GST,
    /// weighted by quantity. Lines without a selling price are left out.
    fn expected_margin(&self, cache: &mut HashMap<i64, Paise>, lines: &[&Line]) -> StoreResult<Option<i64>> {
        let (mut sales, mut cost) = (0i64, 0i64);
        for l in lines {
            let p = self.price_before_gst(cache, l)?;
            if p.0 > 0 {
                sales += l.qty.times(p).0;
                cost += l.taxable.0;
            }
        }
        Ok(share(sales - cost, sales))
    }

    /// Pieces (or metres) sent back in `[from, to]`, by (vendor, product).
    fn sent_back_by(&self, from: Date, to: Date) -> StoreResult<HashMap<(i64, i64), Qty>> {
        let mut st = self.conn().prepare(
            "SELECT r.vendor_id, v.product_id, SUM(l.qty) FROM purchase_return_lines l
             JOIN purchase_returns r ON r.id = l.return_id JOIN variants v ON v.id = l.variant_id
             WHERE r.date BETWEEN ?1 AND ?2 GROUP BY r.vendor_id, v.product_id",
        )?;
        let rows = st.query_map(params![fmt_date(from), fmt_date(to)], |r| Ok(((r.get(0)?, r.get(1)?), Qty(r.get(2)?))))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Claims opened in `[from, to]`, by (vendor, product).
    fn claims_by(&self, from: Date, to: Date) -> StoreResult<HashMap<(i64, i64), i64>> {
        let mut st = self.conn().prepare(
            "SELECT c.vendor_id, v.product_id, COUNT(*) FROM vendor_claims c JOIN variants v ON v.id = c.variant_id
             WHERE substr(c.opened_at, 1, 10) BETWEEN ?1 AND ?2 GROUP BY c.vendor_id, v.product_id",
        )?;
        let rows = st.query_map(params![fmt_date(from), fmt_date(to)], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// What one vendor supplied in `[from, to]` (Stock and Vendor Intelligence PRD §4.3, §15).
    pub fn vendor_history(&self, vendor_id: i64, from: Date, to: Date) -> StoreResult<VendorHistory> {
        self.books_open()?;
        let terms = self.vendor_terms(vendor_id)?;
        let all = self.bought_lines(Some(vendor_id), to)?;
        let (f, t) = (fmt_date(from), fmt_date(to));
        let in_period: Vec<&Line> = all.iter().filter(|l| l.date >= f).collect();
        let mut cache = HashMap::new();
        let mut h = VendorHistory { terms, ..Default::default() };
        let mut bills: Vec<i64> = in_period.iter().map(|l| l.bill_id).collect();
        bills.sort_unstable();
        bills.dedup();
        h.bills = bills.len() as i64;
        h.bought = in_period.iter().map(|l| l.taxable).sum();
        h.margin_bps = self.expected_margin(&mut cache, &in_period)?;
        let (returns, sent): (i64, i64) = self.conn().query_row(
            // Counted as what was bought is: with GST when the shop cannot claim it back.
            "SELECT COUNT(*), COALESCE(SUM(taxable + CASE WHEN (SELECT gst_scheme FROM company WHERE id = 1) = 'regular' THEN 0 ELSE cgst + sgst + igst END), 0)
             FROM purchase_returns WHERE vendor_id = ?1 AND date BETWEEN ?2 AND ?3",
            params![vendor_id, f, t],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        h.returns = returns;
        h.sent_back = Paise(sent);
        let (claims, open, value): (i64, i64, i64) = self.conn().query_row(
            "SELECT COUNT(*), COALESCE(SUM(status = 'open'), 0), COALESCE(SUM(value), 0) FROM vendor_claims
             WHERE vendor_id = ?1 AND substr(opened_at, 1, 10) BETWEEN ?2 AND ?3",
            params![vendor_id, f, t],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        (h.claims, h.claims_open, h.claims_value) = (claims, open, Paise(value));
        let sent_back = self.sent_back_by(from, to)?;

        let mut by_product: BTreeMap<i64, Vec<&Line>> = BTreeMap::new();
        for l in &in_period {
            by_product.entry(l.product_id).or_default().push(l);
        }
        for (pid, lines) in by_product {
            let first = lines[0];
            let last_bill = lines.iter().map(|l| (l.date.as_str(), l.bill_id)).max().map(|(_, b)| b).unwrap_or(0);
            let on_last: Vec<&&Line> = lines.iter().filter(|l| l.bill_id == last_bill).collect();
            let rates: Vec<Paise> = on_last.iter().map(|l| l.rate()).collect();
            let mut item_bills: Vec<i64> = lines.iter().map(|l| l.bill_id).collect();
            item_bills.sort_unstable();
            item_bills.dedup();
            // Each size or colour on the latest bill against its rate on this vendor's bill
            // before that one (which may be before the period).
            let mut change: Option<(i64, Paise)> = None;
            for l in &on_last {
                let before = all.iter().filter(|e| e.variant_id == l.variant_id && e.bill_id != last_bill && (e.date.as_str(), e.bill_id) < (l.date.as_str(), l.bill_id)).last();
                if let Some(e) = before {
                    let (was, now) = (e.rate(), l.rate());
                    if let Some(bps) = share(now.0 - was.0, was.0)
                        && change.is_none_or(|(c, _)| bps.abs() > c.abs())
                    {
                        change = Some((bps, was));
                    }
                }
            }
            match change {
                Some((c, _)) if c > 0 => h.went_up += 1,
                Some((c, _)) if c < 0 => h.went_down += 1,
                _ => {}
            }
            h.items.push(VendorItem {
                product_id: pid,
                name: first.name.clone(),
                brand: first.brand.clone(),
                metres: first.metres,
                qty: lines.iter().map(|l| l.qty).sum(),
                value: lines.iter().map(|l| l.taxable).sum(),
                bills: item_bills.len() as i64,
                last_date: on_last.first().map(|l| l.date.clone()).unwrap_or_default(),
                last_low: rates.iter().copied().min().unwrap_or_default(),
                last_high: rates.iter().copied().max().unwrap_or_default(),
                change_bps: change.map(|(c, _)| c),
                was: change.map(|(_, w)| w).unwrap_or_default(),
                margin_bps: self.expected_margin(&mut cache, &lines)?,
                sent_back: sent_back.get(&(vendor_id, pid)).copied().unwrap_or_default(),
            });
        }
        h.items.sort_by(|a, b| b.value.cmp(&a.value).then(a.name.cmp(&b.name)));
        Ok(h)
    }

    /// Items bought from two or more vendors in `[from, to]`, side by side, the biggest gap
    /// in average rate first.
    pub fn vendor_comparison(&self, from: Date, to: Date) -> StoreResult<Vec<ComparedItem>> {
        self.books_open()?;
        let f = fmt_date(from);
        let all = self.bought_lines(None, to)?;
        let lines: Vec<&Line> = all.iter().filter(|l| l.date >= f).collect();
        let sent_back = self.sent_back_by(from, to)?;
        let claims = self.claims_by(from, to)?;
        let mut cache = HashMap::new();
        let mut by_product: BTreeMap<i64, BTreeMap<i64, Vec<&Line>>> = BTreeMap::new();
        for l in &lines {
            by_product.entry(l.product_id).or_default().entry(l.vendor_id).or_default().push(l);
        }
        let mut out = Vec::new();
        for (pid, vendors) in by_product {
            if vendors.len() < 2 {
                continue;
            }
            let mut side = Vec::new();
            let mut head = None;
            for (vid, ls) in vendors {
                head.get_or_insert(ls[0]);
                let qty: Qty = ls.iter().map(|l| l.qty).sum();
                let value: Paise = ls.iter().map(|l| l.taxable).sum();
                let last_bill = ls.iter().map(|l| (l.date.as_str(), l.bill_id)).max().map(|(_, b)| b).unwrap_or(0);
                let rates: Vec<Paise> = ls.iter().filter(|l| l.bill_id == last_bill).map(|l| l.rate()).collect();
                side.push(ComparedVendor {
                    vendor_id: vid,
                    vendor: ls[0].vendor.clone(),
                    qty,
                    avg_rate: rate_of(value, qty),
                    last_date: ls.iter().filter(|l| l.bill_id == last_bill).map(|l| l.date.clone()).next().unwrap_or_default(),
                    last_low: rates.iter().copied().min().unwrap_or_default(),
                    last_high: rates.iter().copied().max().unwrap_or_default(),
                    sent_back: sent_back.get(&(vid, pid)).copied().unwrap_or_default(),
                    claims: claims.get(&(vid, pid)).copied().unwrap_or(0),
                    margin_bps: self.expected_margin(&mut cache, &ls)?,
                });
            }
            side.sort_by(|a, b| a.avg_rate.cmp(&b.avg_rate).then(a.vendor.cmp(&b.vendor)));
            let (low, high) = (side[0].avg_rate, side[side.len() - 1].avg_rate);
            let h = head.expect("two or more vendors");
            out.push(ComparedItem { product_id: pid, name: h.name.clone(), brand: h.brand.clone(), metres: h.metres, gap_bps: share(high.0 - low.0, low.0).unwrap_or(0), vendors: side });
        }
        out.sort_by(|a, b| b.gap_bps.cmp(&a.gap_bps).then(a.name.cmp(&b.name)));
        Ok(out)
    }
}
