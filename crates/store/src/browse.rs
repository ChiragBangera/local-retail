//! Reading the shop a little at a time, for the owner's phone (PRD §24 Phase 5): the bills of
//! the days asked, a page at a time, and the products of a brand, item or sub-item. Nothing
//! here changes anything.

use rusqlite::params;
use time::Date;

use retail_domain::Paise;

use crate::catalog::{ProductSummary, search_hits};
use crate::clock::fmt_date;
use crate::sales::{InvoiceSummary, bill_search, invoice_rows, returned_in_full};
use crate::{Store, StoreResult};

/// Some of the bills asked for, newest first.
#[derive(Debug, Default)]
pub struct BillsPage {
    pub bills: Vec<InvoiceSummary>,
    /// Pass it as `before` for the next page; `None` on the last one.
    pub older: Option<i64>,
}

/// What the bills asked for came to: the ones that are still sales, less what came back.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct BillsSum {
    pub count: i64,
    pub total: Paise,
}

/// What to look for among the products; an empty field is any.
#[derive(Debug, Default, Clone)]
pub struct Pick {
    pub brand: String,
    pub item: String,
    pub sub_item: String,
    pub search: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Facet {
    Brand,
    Item,
    SubItem,
}

impl Facet {
    fn column(self) -> &'static str {
        match self {
            Facet::Brand => "brand",
            Facet::Item => "item",
            Facet::SubItem => "sub_item",
        }
    }
}

#[derive(Debug, Default)]
pub struct ShelfPage {
    pub products: Vec<ProductSummary>,
    /// All that match, not only this page.
    pub count: i64,
}

impl Pick {
    /// The search's `WITH`, the condition on products `p`, and the values of its parameters.
    /// `except` leaves its own column free, so a list offers what could be chosen instead.
    fn sql(&self, except: Option<Facet>) -> (String, String, Vec<String>) {
        let (with, mut values) = if self.search.trim().is_empty() { Default::default() } else { search_hits(&self.search) };
        let mut cond = String::from("p.active = 1");
        if !with.is_empty() {
            cond.push_str(" AND p.id IN (SELECT hv.product_id FROM hits JOIN variants hv ON hv.id = hits.vid)");
        }
        for (facet, value) in [(Facet::Brand, &self.brand), (Facet::Item, &self.item), (Facet::SubItem, &self.sub_item)] {
            if !value.is_empty() && except != Some(facet) {
                values.push(value.clone());
                cond.push_str(&format!(" AND p.{} = ?{}", facet.column(), values.len()));
            }
        }
        (with, cond, values)
    }
}

impl Store {
    /// The shop's bills between two days (`None` is no limit), or found by number, customer or
    /// mobile, newest first; `before` continues after an earlier page.
    pub fn bills_page(&self, search: &str, from: Option<Date>, to: Option<Date>, before: Option<i64>, limit: i64) -> StoreResult<BillsPage> {
        let limit = limit.clamp(1, 200);
        let mut bills = invoice_rows(self.conn(), search, from, to, limit + 1, None, false, None, before)?;
        let more = bills.len() as i64 > limit;
        bills.truncate(limit as usize);
        Ok(BillsPage { older: bills.last().filter(|_| more).map(|b| b.id), bills })
    }

    /// What all the bills of [`Store::bills_page`] came to, over every page.
    pub fn bills_sum(&self, search: &str, from: Option<Date>, to: Option<Date>) -> StoreResult<BillsSum> {
        let (like, typed) = bill_search(search);
        Ok(self.conn().query_row(
            &format!(
                "SELECT COUNT(*) FILTER (WHERE NOT {full}),
                        COALESCE(SUM(i.total - (SELECT COALESCE(SUM(r.total), 0) FROM sales_returns r WHERE r.invoice_id = i.id)), 0)
                 FROM sales_invoices i
                 WHERE i.edited_into IS NULL AND i.tailoring_order_id IS NULL AND i.status = 'final'
                   AND (lower(i.number || ' ' || i.customer_name || ' ' || i.customer_phone) LIKE ?1
                        OR lower(i.number || ' ' || i.customer_name || ' ' || i.customer_phone) LIKE ?4)
                   AND (?2 IS NULL OR i.date >= ?2) AND (?3 IS NULL OR i.date <= ?3)",
                full = returned_in_full("i")
            ),
            params![like, from.map(fmt_date), to.map(fmt_date), typed],
            |r| Ok(BillsSum { count: r.get(0)?, total: Paise(r.get(1)?) }),
        )?)
    }

    /// The shop bill with exactly this number, as it is now.
    pub fn bill_numbered(&self, number: &str) -> StoreResult<Option<InvoiceSummary>> {
        if number.is_empty() {
            return Ok(None);
        }
        Ok(invoice_rows(self.conn(), number, None, None, -1, None, false, None, None)?.into_iter().find(|b| b.number == number))
    }

    /// The brands, items or sub-items of the products `pick` finds, with how many each has.
    /// The one already chosen does not narrow its own list.
    pub fn shelf_choices(&self, facet: Facet, pick: &Pick) -> StoreResult<Vec<(String, i64)>> {
        let (with, cond, values) = pick.sql(Some(facet));
        let col = facet.column();
        let mut st = self.conn().prepare(&format!("{with} SELECT p.{col}, COUNT(*) FROM products p WHERE {cond} AND trim(p.{col}) <> '' GROUP BY p.{col} ORDER BY lower(p.{col})"))?;
        let rows = st.query_map(rusqlite::params_from_iter(values.iter()), |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The products `pick` finds, by name, from the `skip`th on.
    pub fn shelf(&self, pick: &Pick, skip: i64, limit: i64) -> StoreResult<ShelfPage> {
        let (with, cond, values) = pick.sql(None);
        let ids: Vec<i64> = {
            let mut st = self.conn().prepare(&format!("{with} SELECT p.id FROM products p WHERE {cond} ORDER BY p.name, p.id"))?;
            let rows = st.query_map(rusqlite::params_from_iter(values.iter()), |r| r.get(0))?;
            rows.collect::<Result<_, _>>()?
        };
        let page = ids.iter().skip(skip.max(0) as usize).take(limit.clamp(1, 200) as usize);
        let mut products = Vec::new();
        for id in page {
            products.extend(self.product_summary(*id)?);
        }
        Ok(ShelfPage { products, count: ids.len() as i64 })
    }
}
