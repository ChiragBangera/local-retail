//! The shop's GST scheme (PRD §17, GST Composition module): Regular, Composition, or not
//! registered. Changing it "from the start" (the shop was always under it) turns the bills
//! already made into bills of supply and the GST already paid to vendors into stock cost, in one
//! balanced change.

use retail_domain::accounting::{Journal, acct};
use retail_domain::gst::{GstScheme, validate_gstin};
use retail_domain::{Paise, Qty};
use rusqlite::{Connection, params};

use crate::clock::today;
use crate::posting::{MovementRef, audit, load_position, post_journal, record_movement, save_position};
use crate::setup::{User, load_company, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

/// What a change of scheme did to what was there before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SchemeChange {
    /// Bills (and their credit notes) turned into bills of supply.
    pub bills: i64,
    /// GST on those bills that is now part of the sale.
    pub sales_gst: Paise,
    /// GST paid to vendors now part of the cost of stock still in the shop, and of goods sold.
    pub stock_gst: Paise,
    pub sold_gst: Paise,
}

fn balance(conn: &Connection, code: &str) -> StoreResult<i64> {
    Ok(conn.query_row("SELECT COALESCE(SUM(debit) - SUM(credit), 0) FROM journal_lines WHERE book = 'shop' AND account_code = ?1", [code], |r| r.get(0))?)
}

impl Store {
    /// Changes the shop's GST scheme (owner only). A GSTIN is needed for Regular and
    /// Composition; `gstin` is used when the shop has none yet. `from_start` (only towards a
    /// scheme without GST on bills) means the shop was always under it: bills already made
    /// become bills of supply and the GST paid on stock becomes its cost. Otherwise the change
    /// applies to bills from now on and old bills keep what they were made with.
    pub fn set_gst_scheme(&mut self, owner: &User, scheme: GstScheme, gstin: &str, from_start: bool) -> StoreResult<SchemeChange> {
        require_owner(owner)?;
        let company = load_company(self.conn())?;
        if company.scheme == scheme {
            return invalid(format!("The shop is already {}", scheme.label()));
        }
        if from_start && scheme.charges_gst() {
            return invalid("A change to Regular applies to bills from now on");
        }
        let gstin = if company.gstin.trim().is_empty() { gstin.trim().to_ascii_uppercase() } else { company.gstin.clone() };
        if scheme.registered() {
            let from = validate_gstin(&gstin).map_err(|e| StoreError::Invalid(e.to_string()))?;
            if from != company.state_code {
                return invalid(format!("The GSTIN starts with {from}, but the shop is in state {}. They must match", company.state_code));
            }
        }
        self.tx(|tx| {
            tx.execute(
                "UPDATE company SET gst_scheme = ?1, gst_registered = ?2, gstin = ?3 WHERE id = 1",
                params![scheme.as_str(), scheme.registered(), if scheme.registered() { gstin.as_str() } else { company.gstin.as_str() }],
            )?;
            let mut change = SchemeChange::default();
            if from_start {
                convert_sales(tx, owner, scheme, &mut change)?;
                convert_purchases(tx, owner, &mut change)?;
            }
            audit(
                tx,
                Some(owner.id),
                "gst.scheme",
                "company",
                Some(1),
                &format!(
                    "{} -> {}{}",
                    company.scheme.as_str(),
                    scheme.as_str(),
                    if from_start { format!(" from the start: {} bills, GST {} into sales, {} into stock, {} into goods sold", change.bills, change.sales_gst.to_plain(), change.stock_gst.to_plain(), change.sold_gst.to_plain()) } else { String::new() }
                ),
            )?;
            Ok(change)
        })
    }
}

/// Bills made with GST become bills of supply: their tax becomes part of the sale (and of
/// their credit notes), on the bills and in the books. Cancelled bills stay as they were.
fn convert_sales(tx: &Connection, owner: &User, scheme: GstScheme, change: &mut SchemeChange) -> StoreResult<()> {
    let live = "i.gst_scheme = 'regular' AND i.tailoring_book = 0 AND i.status = 'final' AND i.cancelled_at IS NULL";
    // GST on the bills' goods and stitching lines, and on their credit notes.
    let sold_tax = |service: i64| -> StoreResult<i64> {
        Ok(tx.query_row(&format!("SELECT COALESCE(SUM(l.cgst + l.sgst + l.igst), 0) FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id WHERE {live} AND l.is_service = ?1"), [service], |r| r.get(0))?)
    };
    let (goods, service) = (sold_tax(0)?, sold_tax(1)?);
    let returned: i64 = tx.query_row(
        &format!("SELECT COALESCE(SUM(r.cgst + r.sgst + r.igst), 0) FROM sales_return_lines r JOIN sales_lines l ON l.id = r.invoice_line_id JOIN sales_invoices i ON i.id = l.invoice_id WHERE {live}"),
        [],
        |r| r.get(0),
    )?;
    change.bills = tx.query_row(&format!("SELECT COUNT(*) FROM sales_invoices i WHERE {live} AND (i.cgst + i.sgst + i.igst) > 0"), [], |r| r.get(0))?;
    change.sales_gst = Paise(goods + service - returned);
    if goods + service != 0 || returned != 0 {
        // Output GST collected (less what credit notes gave back) was never the government's.
        let memo = "Bills made with GST are bills of supply (GST scheme)";
        let mut j = Journal::new();
        for code in [acct::OUTPUT_CGST, acct::OUTPUT_SGST, acct::OUTPUT_IGST] {
            let b = balance(tx, code)?;
            if b < 0 {
                j.debit(code, Paise(-b), memo);
            } else if b > 0 {
                j.credit(code, Paise(b), memo);
            }
        }
        let out_total: i64 = -[acct::OUTPUT_CGST, acct::OUTPUT_SGST, acct::OUTPUT_IGST].iter().map(|c| balance(tx, c)).sum::<StoreResult<i64>>()?;
        // The bills' GST goes to Sales and stitching income; the credit notes' to Sales
        // returns. Sales takes any difference, so the entry always balances.
        j.debit(acct::SALES_RETURNS, Paise(returned), memo);
        j.credit(acct::TAILORING_INCOME, Paise(service.max(0)), memo);
        let to_sales = out_total + returned - service.max(0);
        let _ = goods;
        if to_sales >= 0 {
            j.credit(acct::SALES, Paise(to_sales), memo);
        } else {
            j.debit(acct::SALES, Paise(-to_sales), memo);
        }
        post_journal(tx, today(), "gst_scheme", 1, memo, Some(owner.id), &j)?;
    }
    let note = format!("No GST: bill of supply ({}).", if scheme == GstScheme::Composition { "Composition Scheme" } else { "not registered" });
    tx.execute(
        &format!(
            "UPDATE sales_return_lines SET taxable = taxable + cgst + sgst + igst, cgst = 0, sgst = 0, igst = 0
             WHERE invoice_line_id IN (SELECT l.id FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id WHERE {live})"
        ),
        [],
    )?;
    tx.execute(
        &format!(
            "UPDATE sales_returns SET taxable = taxable + cgst + sgst + igst, cgst = 0, sgst = 0, igst = 0
             WHERE invoice_id IN (SELECT i.id FROM sales_invoices i WHERE {live})"
        ),
        [],
    )?;
    tx.execute(
        &format!("UPDATE sales_lines SET taxable = net, rate_bps = 0, cgst = 0, sgst = 0, igst = 0, rule_code = '', explanation = ?1 WHERE invoice_id IN (SELECT i.id FROM sales_invoices i WHERE {live})"),
        [&note],
    )?;
    tx.execute(
        &format!("UPDATE sales_invoices SET taxable = taxable + cgst + sgst + igst, cgst = 0, sgst = 0, igst = 0, gst_scheme = ?1 WHERE id IN (SELECT i.id FROM sales_invoices i WHERE {live})"),
        [scheme.as_str()],
    )?;
    Ok(())
}

/// GST paid to vendors, booked as input credit the shop cannot claim, becomes the cost of the
/// goods: the part for pieces still in the shop goes into their stock value, the rest into
/// the cost of goods already sold.
fn convert_purchases(tx: &Connection, owner: &User, change: &mut SchemeChange) -> StoreResult<()> {
    let credit: i64 = [acct::INPUT_CGST, acct::INPUT_SGST, acct::INPUT_IGST].iter().map(|c| balance(tx, c)).sum::<StoreResult<i64>>()?;
    if credit == 0 {
        return Ok(());
    }
    // GST paid and pieces bought per size, less what went back to vendors.
    let rows: Vec<(i64, i64, i64)> = {
        let mut st = tx.prepare(
            "SELECT variant_id, SUM(tax), SUM(qty) FROM (
                SELECT l.variant_id, l.tax, l.qty FROM purchase_lines l JOIN purchase_bills b ON b.id = l.bill_id WHERE b.status = 'posted'
                UNION ALL SELECT variant_id, -tax, -qty FROM purchase_return_lines)
             GROUP BY variant_id",
        )?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?
    };
    let mref = MovementRef { kind: "cost_adjustment", doc_type: "gst_scheme", doc_id: 1, user_id: Some(owner.id), reason: "GST paid to the vendor is part of the cost" };
    let mut in_stock = 0i64;
    for (vid, tax, bought) in rows {
        if tax <= 0 || bought <= 0 {
            continue;
        }
        let mut p = load_position(tx, vid)?;
        let held = p.qty.0.clamp(0, bought);
        if held == 0 {
            continue;
        }
        let part = (tax as i128 * held as i128 / bought as i128) as i64;
        if part == 0 {
            continue;
        }
        p.value = p.value + Paise(part);
        save_position(tx, vid, &p)?;
        record_movement(tx, vid, Qty::ZERO, Paise(part), &mref)?;
        in_stock += part;
    }
    let in_stock = in_stock.min(credit.max(0));
    change.stock_gst = Paise(in_stock);
    change.sold_gst = Paise(credit - in_stock);
    let memo = "GST paid to vendors is part of the cost (GST scheme)";
    let mut j = Journal::new();
    j.debit(acct::INVENTORY, Paise(in_stock), memo);
    let rest = credit - in_stock;
    if rest >= 0 {
        j.debit(acct::COGS, Paise(rest), memo);
    } else {
        j.credit(acct::COGS, Paise(-rest), memo);
    }
    for code in [acct::INPUT_CGST, acct::INPUT_SGST, acct::INPUT_IGST] {
        let b = balance(tx, code)?;
        if b > 0 {
            j.credit(code, Paise(b), memo);
        } else if b < 0 {
            j.debit(code, Paise(-b), memo);
        }
    }
    post_journal(tx, today(), "gst_scheme", 2, memo, Some(owner.id), &j)?;
    Ok(())
}

/// One quarter of a composition shop (GST Composition module, G5): its sales on bills of
/// supply less returns, the 1% due on them (CMP-08), when it is due, and whether it was paid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompositionQuarter {
    pub from: time::Date,
    pub to: time::Date,
    /// The 18th of the month after the quarter.
    pub due: time::Date,
    pub sales: Paise,
    pub returns: Paise,
    pub turnover: Paise,
    /// 0.5% each, in whole rupees, as CMP-08 takes them.
    pub cgst: Paise,
    pub sgst: Paise,
    /// Paid on, by, and the challan or reference, once paid.
    pub paid: Option<(time::Date, String, String)>,
}

impl CompositionQuarter {
    pub fn tax(&self) -> Paise {
        self.cgst + self.sgst
    }

    /// "Oct–Dec 2026".
    pub fn label(&self) -> String {
        let m = |d: time::Date| d.month().to_string()[..3].to_string();
        format!("{}–{} {}", m(self.from), m(self.to), self.to.year())
    }
}

/// The financial-year quarter `day` falls in (Apr–Jun, Jul–Sep, Oct–Dec, Jan–Mar).
pub fn quarter_of(day: time::Date) -> (time::Date, time::Date) {
    use time::{Date, Month};
    let m = day.month() as u8;
    let start = ((m - 1) / 3) * 3 + 1;
    let from = Date::from_calendar_date(day.year(), Month::try_from(start).unwrap_or(Month::January), 1).unwrap_or(day);
    let next = if start == 10 { Date::from_calendar_date(day.year() + 1, Month::January, 1) } else { Date::from_calendar_date(day.year(), Month::try_from(start + 3).unwrap_or(Month::January), 1) };
    let to = next.map(|n| n.previous_day().unwrap_or(n)).unwrap_or(day);
    (from, to)
}

/// Half a percent of `turnover`, in whole rupees (CMP-08 is paid in rupees).
fn half_percent(turnover: Paise) -> Paise {
    let half = retail_domain::gst::COMPOSITION_TAX_BPS / 2;
    let p = turnover.mul_bps(half);
    Paise(retail_domain::money::div_round(p.0 as i128, 100) * 100)
}

/// A purchase from a registered vendor for the yearly GSTR-4 (inward supplies).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InwardSupply {
    pub vendor: String,
    pub gstin: String,
    pub bill_no: String,
    pub bill_date: time::Date,
    pub value: Paise,
    pub cgst: Paise,
    pub sgst: Paise,
    pub igst: Paise,
    pub total: Paise,
}

impl Store {
    /// The quarter starting on or containing `day`, as CMP-08 needs it: sales on bills of
    /// supply made under Composition (cancelled ones left out) less their returns in the
    /// quarter, and 1% of that.
    pub fn composition_quarter(&self, day: time::Date) -> StoreResult<CompositionQuarter> {
        let (from, to) = quarter_of(day);
        let (f, t) = (crate::clock::fmt_date(from), crate::clock::fmt_date(to));
        let sales: i64 = self.conn().query_row(
            "SELECT COALESCE(SUM(taxable), 0) FROM sales_invoices WHERE gst_scheme = 'composition' AND status = 'final' AND cancelled_at IS NULL AND date BETWEEN ?1 AND ?2",
            params![f, t],
            |r| r.get(0),
        )?;
        let returns: i64 = self.conn().query_row(
            "SELECT COALESCE(SUM(r.taxable), 0) FROM sales_returns r JOIN sales_invoices i ON i.id = r.invoice_id WHERE i.gst_scheme = 'composition' AND r.date BETWEEN ?1 AND ?2",
            params![f, t],
            |r| r.get(0),
        )?;
        let turnover = Paise((sales - returns).max(0));
        let paid: Option<(String, String, String, i64, i64)> = self
            .conn()
            .query_row("SELECT paid_on, mode, reference, cgst, sgst FROM composition_payments WHERE quarter_from = ?1", [&f], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .optional_ok()?;
        let due = {
            let next = to.next_day().unwrap_or(to);
            time::Date::from_calendar_date(next.year(), next.month(), 18).unwrap_or(next)
        };
        let (cgst, sgst) = match &paid {
            Some((_, _, _, c, s)) => (Paise(*c), Paise(*s)),
            None => (half_percent(turnover), half_percent(turnover)),
        };
        Ok(CompositionQuarter {
            from,
            to,
            due,
            sales: Paise(sales),
            returns: Paise(returns),
            turnover,
            cgst,
            sgst,
            paid: paid.map(|(d, m, r, _, _)| (crate::clock::parse_date(&d).unwrap_or(from), m, r)),
        })
    }

    /// The newest quarter that has ended and is not paid, with tax to pay, if the shop is under
    /// Composition: what Home reminds about.
    pub fn composition_due(&self, today: time::Date) -> StoreResult<Option<CompositionQuarter>> {
        if load_company(self.conn())?.scheme != GstScheme::Composition {
            return Ok(None);
        }
        let (this_from, _) = quarter_of(today);
        let last = self.composition_quarter(this_from.previous_day().unwrap_or(this_from))?;
        Ok((last.paid.is_none() && last.tax().0 > 0).then_some(last))
    }

    /// The financial year's sales so far under Composition, for the ₹1.5 crore limit.
    pub fn composition_year_turnover(&self, today: time::Date) -> StoreResult<Paise> {
        let m: u8 = self.conn().query_row("SELECT fy_start_month FROM company WHERE id = 1", [], |r| r.get(0)).optional_ok()?.unwrap_or(4);
        let from = retail_domain::numbering::financial_year(today, time::Month::try_from(m).unwrap_or(time::Month::April)).1;
        let mut total = Paise::ZERO;
        let mut d = from;
        while d <= today {
            let q = self.composition_quarter(d)?;
            total += q.turnover;
            d = q.to.next_day().unwrap_or(today.next_day().unwrap_or(today));
        }
        Ok(total)
    }

    /// Records the quarter's CMP-08 payment (owner only): books the 1% as the shop's expense
    /// and pays it from cash or the bank, in one change. A quarter is paid once.
    pub fn pay_composition_tax(&mut self, owner: &User, quarter: time::Date, mode: retail_domain::accounting::PaymentMode, day: time::Date, reference: &str) -> StoreResult<CompositionQuarter> {
        require_owner(owner)?;
        let q = self.composition_quarter(quarter)?;
        if q.paid.is_some() {
            return invalid(format!("CMP-08 for {} is already paid", q.label()));
        }
        if q.tax().0 <= 0 {
            return invalid(format!("There is nothing to pay for {}: no sales under Composition", q.label()));
        }
        if day < q.to.next_day().unwrap_or(q.to) {
            return invalid(format!("CMP-08 for {} is paid after the quarter ends", q.label()));
        }
        self.tx(|tx| {
            tx.execute(
                "INSERT INTO composition_payments(quarter_from, quarter_to, turnover, cgst, sgst, paid_on, mode, reference, created_at, created_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![crate::clock::fmt_date(q.from), crate::clock::fmt_date(q.to), q.turnover.0, q.cgst.0, q.sgst.0, crate::clock::fmt_date(day), mode.as_str(), reference.trim(), crate::clock::now_string(), owner.id],
            )?;
            let id = tx.last_insert_rowid();
            let memo = format!("CMP-08 {}", q.label());
            let (account, upi) = crate::bank::money_account(tx, mode, None, false)?;
            let mut j = Journal::new();
            j.debit(acct::COMPOSITION_TAX, q.tax(), &memo);
            j.credit(&account, q.tax(), &memo);
            post_journal(tx, day, "composition_tax", id, &memo, Some(owner.id), &j)?;
            crate::bank::record_payment(
                tx,
                &crate::bank::Pay { incoming: false, party_type: "none", party_id: None, mode, account: &account, upi_id: upi, amount: q.tax(), date: day, doc_type: "composition_tax", doc_id: id, note: &memo, user_id: owner.id, utr: reference.trim() },
            )?;
            audit(tx, Some(owner.id), "gst.cmp08", "composition_payments", Some(id), &format!("{} {}", q.label(), q.tax().to_plain()))
        })?;
        self.composition_quarter(quarter)
    }

    /// Purchases from registered vendors in a period, for GSTR-4's inward supplies.
    pub fn inward_supplies(&self, from: time::Date, to: time::Date) -> StoreResult<Vec<InwardSupply>> {
        let mut st = self.conn().prepare(
            "SELECT v.name, v.gstin, b.supplier_bill_no, b.bill_date, b.taxable, b.cgst, b.sgst, b.igst, b.total
             FROM purchase_bills b JOIN vendors v ON v.id = b.vendor_id
             WHERE b.status = 'posted' AND v.gstin <> '' AND b.bill_date BETWEEN ?1 AND ?2 ORDER BY b.bill_date, b.id",
        )?;
        let rows = st.query_map(params![crate::clock::fmt_date(from), crate::clock::fmt_date(to)], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)?, r.get::<_, i64>(6)?, r.get::<_, i64>(7)?, r.get::<_, i64>(8)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (vendor, gstin, bill_no, date, value, cgst, sgst, igst, total) = row?;
            out.push(InwardSupply { vendor, gstin, bill_no, bill_date: crate::clock::parse_date(&date)?, value: Paise(value), cgst: Paise(cgst), sgst: Paise(sgst), igst: Paise(igst), total: Paise(total) });
        }
        Ok(out)
    }
}

trait OptionalOk<T> {
    fn optional_ok(self) -> StoreResult<Option<T>>;
}

impl<T> OptionalOk<T> for rusqlite::Result<T> {
    fn optional_ok(self) -> StoreResult<Option<T>> {
        match self {
            Ok(v) => Ok(Some(v)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }
}
