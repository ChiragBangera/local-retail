//! Returns insight reports (Returns PRD §16): why things come back, which items come back
//! most, refunds and credits, and the exceptions (claims after the window, returns without a
//! bill, write-offs and seconds). Vendor claims and held items have their own lists
//! ([`Store::vendor_claims`], [`Store::held_items`]).
//!
//! Returns count on their credit note's date; pieces sold count on their bill's date, with
//! cancelled bills left out.

use retail_domain::{Paise, Qty};
use rusqlite::params;
use time::Date;

use crate::clock::fmt_date;
use crate::{Store, StoreResult};

/// One reason (or condition, or responsibility) with what came back for it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReasonLine {
    pub name: String,
    pub pieces: Qty,
    /// Credit notes with this reason.
    pub returns: i64,
    /// What those credit notes came to, GST included.
    pub value: Paise,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReturnReasons {
    pub pieces: Qty,
    pub returns: i64,
    pub value: Paise,
    /// Pieces (and metres) sold on bills in the period, to set the returns against.
    pub sold: Qty,
    pub by_reason: Vec<ReasonLine>,
    pub by_condition: Vec<ReasonLine>,
    pub by_responsibility: Vec<ReasonLine>,
}

/// An item that came back, with how many sold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemReturns {
    pub product_id: i64,
    pub name: String,
    pub brand: String,
    pub sold: Qty,
    pub returned: Qty,
    /// What came back, by the customer's reason, most first.
    pub reasons: Vec<(String, Qty)>,
}

impl ItemReturns {
    /// Pieces back out of pieces sold, in basis points; `None` when none sold in the period.
    pub fn rate_bps(&self) -> Option<i64> {
        (self.sold.milli() > 0).then(|| retail_domain::money::div_round(self.returned.milli() as i128 * 10_000, self.sold.milli() as i128))
    }
}

/// How returns were settled, with no-bill credits on their own line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SettleLine {
    /// "refund cash", "refund upi", "refund card", "refund bank", "reduce_dues",
    /// "exchange_credit", or "no_bill".
    pub how: String,
    pub returns: i64,
    pub amount: Paise,
}

/// A return or decision outside the normal rules.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReturnException {
    /// "claim" after the window, "no_bill", "written_off", or "seconds".
    pub kind: String,
    pub date: String,
    pub number: String,
    /// The item or the bill it was against.
    pub what: String,
    /// The claim's kind, why it was accepted, or what happened to the piece.
    pub detail: String,
    /// Who approved or decided.
    pub by: String,
    pub amount: Paise,
}

impl Store {
    pub fn return_reasons(&self, from: Date, to: Date) -> StoreResult<ReturnReasons> {
        self.books_open()?;
        let (f, t) = (fmt_date(from), fmt_date(to));
        let c = self.conn();
        let group = |col: &str| -> StoreResult<Vec<ReasonLine>> {
            let mut st = c.prepare(&format!(
                "SELECT CASE WHEN r.{col} = '' THEN 'Not recorded' ELSE r.{col} END AS k,
                        COALESCE(SUM((SELECT SUM(l.qty) FROM sales_return_lines l WHERE l.return_id = r.id)), 0), COUNT(*), COALESCE(SUM(r.total), 0)
                 FROM sales_returns r WHERE r.date BETWEEN ?1 AND ?2 GROUP BY k ORDER BY 2 DESC, 4 DESC, k"
            ))?;
            let rows = st.query_map(params![f, t], |r| Ok(ReasonLine { name: r.get(0)?, pieces: Qty(r.get(1)?), returns: r.get(2)?, value: Paise(r.get(3)?) }))?;
            Ok(rows.collect::<Result<_, _>>()?)
        };
        let by_reason = group("reason")?;
        let pieces = by_reason.iter().map(|l| l.pieces).fold(Qty::ZERO, |a, b| a + b);
        let returns = by_reason.iter().map(|l| l.returns).sum();
        let value = by_reason.iter().map(|l| l.value).sum();
        let sold: i64 = c.query_row(
            "SELECT COALESCE(SUM(l.qty), 0) FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
             WHERE i.status = 'final' AND l.is_service = 0 AND i.date BETWEEN ?1 AND ?2",
            params![f, t],
            |r| r.get(0),
        )?;
        Ok(ReturnReasons { pieces, returns, value, sold: Qty(sold), by_reason, by_condition: group("condition")?, by_responsibility: group("responsibility")? })
    }

    /// Items that came back in the period, most pieces first, with what sold in the period.
    pub fn returns_by_item(&self, from: Date, to: Date) -> StoreResult<Vec<ItemReturns>> {
        self.books_open()?;
        let (f, t) = (fmt_date(from), fmt_date(to));
        let c = self.conn();
        let mut st = c.prepare(
            "SELECT p.id, p.name, p.brand, r.reason, SUM(l.qty)
             FROM sales_return_lines l JOIN sales_returns r ON r.id = l.return_id
             JOIN variants v ON v.id = l.variant_id JOIN products p ON p.id = v.product_id
             WHERE r.date BETWEEN ?1 AND ?2 GROUP BY p.id, r.reason",
        )?;
        let rows: Vec<(i64, String, String, String, i64)> = st.query_map(params![f, t], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<Result<_, _>>()?;
        let mut out: Vec<ItemReturns> = Vec::new();
        for (pid, name, brand, reason, qty) in rows {
            let item = match out.iter_mut().position(|x| x.product_id == pid) {
                Some(i) => &mut out[i],
                None => {
                    out.push(ItemReturns { product_id: pid, name, brand, ..Default::default() });
                    out.last_mut().expect("just pushed")
                }
            };
            item.returned = item.returned + Qty(qty);
            item.reasons.push((if reason.is_empty() { "Not recorded".into() } else { reason }, Qty(qty)));
        }
        for item in &mut out {
            item.reasons.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            let sold: i64 = c.query_row(
                "SELECT COALESCE(SUM(l.qty), 0) FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id JOIN variants v ON v.id = l.variant_id
                 WHERE i.status = 'final' AND v.product_id = ?1 AND i.date BETWEEN ?2 AND ?3",
                params![item.product_id, f, t],
                |r| r.get(0),
            )?;
            item.sold = Qty(sold);
        }
        out.sort_by(|a, b| b.returned.cmp(&a.returned).then(b.rate_bps().cmp(&a.rate_bps())).then(a.name.cmp(&b.name)));
        Ok(out)
    }

    /// How the period's returns were settled: refunds by mode, dues, exchange credit, and
    /// credit for returns without a bill.
    pub fn return_settlements(&self, from: Date, to: Date) -> StoreResult<Vec<SettleLine>> {
        self.books_open()?;
        let (f, t) = (fmt_date(from), fmt_date(to));
        // A refund or an exchange on a bill not fully paid first takes the unpaid part off the
        // customer's dues: that part is shown as taken off dues, the rest as refund or credit.
        let mut st = self.conn().prepare(
            &"SELECT how, COUNT(*), SUM(amount) FROM (
                SELECT CASE WHEN settlement = 'refund' THEN 'refund ' || refund_mode ELSE settlement END AS how, total - off AS amount FROM x WHERE settlement != 'reduce_dues' AND (total > off OR off = 0)
                UNION ALL
                SELECT 'reduce_dues', CASE WHEN settlement = 'reduce_dues' THEN total ELSE off END FROM x WHERE settlement = 'reduce_dues' OR off > 0)
             GROUP BY how
             UNION ALL
             SELECT 'no_bill', COUNT(*), COALESCE(SUM(total), 0) FROM no_bill_returns WHERE date BETWEEN ?1 AND ?2 HAVING COUNT(*) > 0
             ORDER BY 3 DESC"
                .replace("FROM x", &format!("FROM (SELECT r.settlement, r.refund_mode, r.total, {} AS off FROM sales_returns r WHERE r.date BETWEEN ?1 AND ?2)", crate::returns::off_dues_sql("r"))))?;
        let rows = st.query_map(params![f, t], |r| Ok(SettleLine { how: r.get(0)?, returns: r.get(1)?, amount: Paise(r.get(2)?) }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Claims after the window, returns without a bill, and held pieces written off or put
    /// back as seconds, newest first.
    pub fn return_exceptions(&self, from: Date, to: Date) -> StoreResult<Vec<ReturnException>> {
        self.books_open()?;
        let (f, t) = (fmt_date(from), fmt_date(to));
        let mut st = self.conn().prepare(
            "SELECT 'claim', r.date, r.number, 'against ' || i.number, r.claim_kind || ': ' || r.late_reason, COALESCE(u.name, ''), r.total, r.created_at
               FROM sales_returns r JOIN sales_invoices i ON i.id = r.invoice_id LEFT JOIN users u ON u.id = r.late_by
              WHERE r.claim_kind != '' AND r.date BETWEEN ?1 AND ?2
             UNION ALL
             SELECT 'no_bill', n.date, n.number,
                    p.name || CASE WHEN v.size != '' THEN ' · ' || v.size ELSE '' END || CASE WHEN v.color != '' THEN ' · ' || v.color ELSE '' END,
                    n.reason || ': ' || n.note, COALESCE(u.name, ''), n.total, n.created_at
               FROM no_bill_returns n JOIN variants v ON v.id = n.variant_id JOIN products p ON p.id = v.product_id LEFT JOIN users u ON u.id = n.approved_by
              WHERE n.date BETWEEN ?1 AND ?2
             UNION ALL
             SELECT m.action, substr(m.at, 1, 10), COALESCE(r.number, ''),
                    p.name || CASE WHEN v.size != '' THEN ' · ' || v.size ELSE '' END || CASE WHEN v.color != '' THEN ' · ' || v.color ELSE '' END,
                    m.note, COALESCE(u.name, ''), m.value - m.new_value, m.at
               FROM held_stock_moves m JOIN held_stock h ON h.id = m.held_id JOIN variants v ON v.id = h.variant_id JOIN products p ON p.id = v.product_id
               LEFT JOIN sales_returns r ON r.id = h.return_id LEFT JOIN users u ON u.id = m.user_id
              WHERE m.action IN ('written_off', 'seconds') AND substr(m.at, 1, 10) BETWEEN ?1 AND ?2
             ORDER BY 8 DESC",
        )?;
        let rows = st.query_map(params![f, t], |r| {
            Ok(ReturnException { kind: r.get(0)?, date: r.get(1)?, number: r.get(2)?, what: r.get(3)?, detail: r.get(4)?, by: r.get(5)?, amount: Paise(r.get(6)?) })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}
