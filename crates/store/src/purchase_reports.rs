//! Reports → Purchases (PRD §19.1 "Purchases and vendor bills", asked for by the user on
//! 2026-12-03: "purchase reports like sales"): what the shop bought, cut by any product
//! detail like Sales by item (PRD §19.5), and every vendor bill in a period.
//!
//! Vendor bills count by the vendor's bill date and goods sent back by the day they went
//! back, as Purchases by vendor counts them, so the two add up to the same value before GST
//! and GST. Drafts are left out. The old program's vendor bills have no item details and are
//! not here; Purchases by vendor shows them.

use std::collections::BTreeSet;

use retail_domain::{Paise, Qty};
use time::Date;

use crate::clock::fmt_date;
use crate::cuts::{Facts, ItemCut, Only, Tally, roll_up};
use crate::reports::{FACTS, FACT_COLUMNS, facts};
use crate::{Store, StoreResult};

/// One row of What you bought: an item, a size and colour, or a group (a brand, an item, a
/// size…), with what came in on vendor bills and what went back to vendors.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PurchaseRow {
    /// Product id for each item, variant id for each size and colour, 0 for groups.
    pub id: i64,
    /// The group's key, to list its items (`within`).
    pub key: String,
    pub name: String,
    /// Size and colour, for each size and colour.
    pub detail: String,
    /// The item's brand, shown next to its name; empty on groups.
    pub brand: String,
    /// How many products the row covers.
    pub items: i64,
    pub metres: bool,
    /// Vendor bills and vendors the row's goods came on (each counted once).
    pub bills: i64,
    pub vendors: i64,
    /// Pieces (or metres) on vendor bills, and sent back to vendors.
    pub bought: Qty,
    pub sent_back: Qty,
    /// Value before GST, GST, and the two together, less what was sent back.
    pub taxable: Paise,
    pub tax: Paise,
    pub total: Paise,
    /// What was sent back, with its GST (already taken off `total`).
    pub returned: Paise,
}

impl PurchaseRow {
    /// Pieces (or metres) kept: bought less sent back.
    pub fn kept(&self) -> Qty {
        self.bought - self.sent_back
    }

    /// What one piece (or metre) kept cost before GST, to the nearest paisa; zero when none
    /// were kept.
    pub fn average_cost(&self) -> Paise {
        let kept = self.kept();
        if !kept.is_positive() { Paise::ZERO } else { Paise(retail_domain::money::div_round(self.taxable.0 as i128 * 1000, kept.0 as i128)) }
    }
}

/// What What you bought adds up: bills and vendors are kept, so a bill with two of a group's
/// items counts once.
#[derive(Debug, Clone, Default)]
pub(crate) struct PurchaseSums {
    bills: BTreeSet<i64>,
    vendors: BTreeSet<i64>,
    bought: Qty,
    back: Qty,
    taxable: Paise,
    tax: Paise,
    total: Paise,
    returned: Paise,
}

impl Tally for PurchaseSums {
    fn add(&mut self, o: &Self) {
        self.bills.extend(o.bills.iter().copied());
        self.vendors.extend(o.vendors.iter().copied());
        self.bought = self.bought + o.bought;
        self.back = self.back + o.back;
        self.taxable = self.taxable + o.taxable;
        self.tax = self.tax + o.tax;
        self.total = self.total + o.total;
        self.returned = self.returned + o.returned;
    }
}

/// What you bought as a whole: the headline figures of Reports → Purchases.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PurchaseTotals {
    pub bills: i64,
    pub vendors: i64,
    /// Pieces and metres apart, as they cannot be added: bought, and sent back.
    pub pieces: Qty,
    pub pieces_back: Qty,
    pub metres: Qty,
    pub metres_back: Qty,
    /// Value before GST, GST, and the two together, less what was sent back.
    pub taxable: Paise,
    pub tax: Paise,
    pub total: Paise,
    /// What was sent back, with its GST.
    pub returned: Paise,
}

/// One vendor bill, or goods sent back to a vendor, on Every vendor bill.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VendorBillRow {
    /// The vendor bill's id, or the debit note's when `sent_back`.
    pub id: i64,
    /// Goods sent back to the vendor (a debit note) rather than a bill.
    pub sent_back: bool,
    /// The vendor's bill date, or the day the goods went back.
    pub date: String,
    /// The day the goods came in (bills only).
    pub received: String,
    pub vendor_id: i64,
    pub vendor: String,
    /// The vendor's own bill number, or the debit note's number.
    pub number: String,
    pub pieces: Qty,
    pub metres: Qty,
    pub taxable: Paise,
    pub tax: Paise,
    /// With GST and any rounding.
    pub total: Paise,
}

impl Store {
    /// What the shop bought in `[from, to]` (PRD §19.1), cut by `cut` (PRD §19.5), only the
    /// items in every group of `within`: posted vendor bills by bill date, less goods sent
    /// back by the day they went back. Biggest value before GST first.
    pub fn purchases_by_detail(&self, from: Date, to: Date, cut: ItemCut, within: impl Into<Only>) -> StoreResult<Vec<PurchaseRow>> {
        let within: Only = within.into();
        let rows = self.purchase_facts(from, to)?;
        let mut out: Vec<PurchaseRow> = roll_up(&rows, &cut, &within)
            .into_iter()
            .map(|g| PurchaseRow {
                id: g.id,
                key: g.key,
                name: g.name,
                detail: g.detail,
                brand: g.brand,
                items: g.items,
                metres: g.metres,
                bills: g.tally.bills.len() as i64,
                vendors: g.tally.vendors.len() as i64,
                bought: g.tally.bought,
                sent_back: g.tally.back,
                taxable: g.tally.taxable,
                tax: g.tally.tax,
                total: g.tally.total,
                returned: g.tally.returned,
            })
            .collect();
        out.sort_by(|a, b| b.taxable.cmp(&a.taxable).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then_with(|| a.detail.cmp(&b.detail)).then(a.id.cmp(&b.id)));
        Ok(out)
    }

    /// The whole of What you bought in `[from, to]` for the items in every group of
    /// `within`, with bills and vendors counted once: the report's headline figures.
    pub fn purchase_totals(&self, from: Date, to: Date, within: impl Into<Only>) -> StoreResult<PurchaseTotals> {
        let within: Only = within.into();
        let (mut all, mut pieces, mut metres) = (PurchaseSums::default(), PurchaseSums::default(), PurchaseSums::default());
        for (f, t) in self.purchase_facts(from, to)?.iter().filter(|(f, _)| within.keeps(f)) {
            all.add(t);
            if f.metres { metres.add(t) } else { pieces.add(t) }
        }
        Ok(PurchaseTotals {
            bills: all.bills.len() as i64,
            vendors: all.vendors.len() as i64,
            pieces: pieces.bought,
            pieces_back: pieces.back,
            metres: metres.bought,
            metres_back: metres.back,
            taxable: all.taxable,
            tax: all.tax,
            total: all.total,
            returned: all.returned,
        })
    }

    /// Each vendor bill line and each line sent back in `[from, to]`, with its item's details.
    fn purchase_facts(&self, from: Date, to: Date) -> StoreResult<Vec<(Facts, PurchaseSums)>> {
        self.books_open()?;
        let sql = format!(
            "SELECT {FACTS}, x.bill, x.vendor, x.bought, x.back, x.taxable, x.tax, x.total, x.returned FROM (
                SELECT l.variant_id AS vid, b.id AS bill, b.vendor_id AS vendor, l.qty AS bought, 0 AS back, l.taxable AS taxable, l.tax AS tax, l.total AS total, 0 AS returned
                FROM purchase_lines l JOIN purchase_bills b ON b.id = l.bill_id
                WHERE b.status = 'posted' AND b.bill_date BETWEEN ?1 AND ?2
                UNION ALL
                SELECT r.variant_id, NULL, pr.vendor_id, 0, r.qty, -r.taxable, -r.tax, -(r.taxable + r.tax), r.taxable + r.tax
                FROM purchase_return_lines r JOIN purchase_returns pr ON pr.id = r.return_id
                WHERE pr.date BETWEEN ?1 AND ?2) x
             LEFT JOIN variants v ON v.id = x.vid LEFT JOIN products p ON p.id = v.product_id"
        );
        let mut st = self.conn().prepare(&sql)?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| {
            let bill: Option<i64> = r.get(FACT_COLUMNS)?;
            Ok((
                facts(r)?,
                PurchaseSums {
                    bills: bill.into_iter().collect(),
                    vendors: std::iter::once(r.get(FACT_COLUMNS + 1)?).collect(),
                    bought: Qty(r.get(FACT_COLUMNS + 2)?),
                    back: Qty(r.get(FACT_COLUMNS + 3)?),
                    taxable: Paise(r.get(FACT_COLUMNS + 4)?),
                    tax: Paise(r.get(FACT_COLUMNS + 5)?),
                    total: Paise(r.get(FACT_COLUMNS + 6)?),
                    returned: Paise(r.get(FACT_COLUMNS + 7)?),
                },
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every posted vendor bill in `[from, to]` by the vendor's bill date, and every lot of
    /// goods sent back to a vendor by the day it went back, newest first (PRD §19.1).
    pub fn vendor_bill_list(&self, from: Date, to: Date) -> StoreResult<Vec<VendorBillRow>> {
        self.books_open()?;
        let mut st = self.conn().prepare(
            "SELECT 0, b.id, b.bill_date, b.received_date, b.vendor_id, v.name, b.supplier_bill_no,
                    (SELECT COALESCE(SUM(CASE WHEN UPPER(COALESCE(p.unit, '')) = 'MTR' THEN 0 ELSE l.qty END), 0) FROM purchase_lines l JOIN variants vv ON vv.id = l.variant_id JOIN products p ON p.id = vv.product_id WHERE l.bill_id = b.id),
                    (SELECT COALESCE(SUM(CASE WHEN UPPER(COALESCE(p.unit, '')) = 'MTR' THEN l.qty ELSE 0 END), 0) FROM purchase_lines l JOIN variants vv ON vv.id = l.variant_id JOIN products p ON p.id = vv.product_id WHERE l.bill_id = b.id),
                    b.taxable, b.cgst + b.sgst + b.igst, b.total
             FROM purchase_bills b JOIN vendors v ON v.id = b.vendor_id
             WHERE b.status = 'posted' AND b.bill_date BETWEEN ?1 AND ?2
             UNION ALL
             SELECT 1, r.id, r.date, '', r.vendor_id, v.name, r.number,
                    (SELECT COALESCE(SUM(CASE WHEN UPPER(COALESCE(p.unit, '')) = 'MTR' THEN 0 ELSE l.qty END), 0) FROM purchase_return_lines l JOIN variants vv ON vv.id = l.variant_id JOIN products p ON p.id = vv.product_id WHERE l.return_id = r.id),
                    (SELECT COALESCE(SUM(CASE WHEN UPPER(COALESCE(p.unit, '')) = 'MTR' THEN l.qty ELSE 0 END), 0) FROM purchase_return_lines l JOIN variants vv ON vv.id = l.variant_id JOIN products p ON p.id = vv.product_id WHERE l.return_id = r.id),
                    r.taxable, r.cgst + r.sgst + r.igst, r.total
             FROM purchase_returns r JOIN vendors v ON v.id = r.vendor_id
             WHERE r.date BETWEEN ?1 AND ?2
             ORDER BY 3 DESC, 1, 2 DESC",
        )?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| {
            Ok(VendorBillRow {
                sent_back: r.get::<_, i64>(0)? == 1,
                id: r.get(1)?,
                date: r.get(2)?,
                received: r.get(3)?,
                vendor_id: r.get(4)?,
                vendor: r.get(5)?,
                number: r.get(6)?,
                pieces: Qty(r.get(7)?),
                metres: Qty(r.get(8)?),
                taxable: Paise(r.get(9)?),
                tax: Paise(r.get(10)?),
                total: Paise(r.get(11)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
