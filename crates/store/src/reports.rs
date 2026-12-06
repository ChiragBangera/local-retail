//! Prebuilt reports (PRD §19): today at a glance, stock, GST summary, and account balances.

use retail_domain::accounting::AccountKind;
use retail_domain::{Paise, Qty};
use time::Date;

use crate::clock::{fmt_date, today};
use crate::cuts::{Facts, ItemCut, Only, Rolled, Tally, roll_up};
use crate::tailoring_money::TAILORING_PAYMENT;
use crate::{Store, StoreResult};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DaySummary {
    pub bills: i64,
    pub sales_total: Paise,
    pub cash: Paise,
    pub upi: Paise,
    pub card: Paise,
    pub bank: Paise,
    pub due_created: Paise,
    pub due_collected: Paise,
    pub discount: Paise,
    /// Not ready yet and promised for today (Home: "check they are back from the tailor").
    pub tailoring_due_today: i64,
    /// Ready and promised for today; Tailoring's "due today" counts these too.
    pub tailoring_ready_today: i64,
    pub tailoring_overdue: i64,
    pub tailoring_ready: i64,
    pub low_stock: i64,
    pub negative_stock: i64,
    pub purchase_drafts: i64,
    pub customer_dues: Paise,
    pub vendor_dues: Paise,
    /// Credit notes made today against the shop's bills (returns and exchanges): taken off
    /// the day's sales (the owner, 2026-11-26: a returned bill is not a sale).
    pub returns_total: Paise,
    /// Bills whose last item came back today: not counted as bills (the user, 2026-11-27).
    pub bills_returned_in_full: i64,
}

impl DaySummary {
    /// The day's bills less what came back on credit notes.
    pub fn net_sales(&self) -> Paise {
        self.sales_total - self.returns_total
    }

    /// The day's bills less those returned in full today: the bills that are sales.
    pub fn bills_kept(&self) -> i64 {
        self.bills - self.bills_returned_in_full
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockRow {
    pub variant_id: i64,
    pub name: String,
    /// Shown next to the name (PRD §19.5).
    pub brand: String,
    pub size: String,
    pub color: String,
    pub sku: String,
    pub on_hand: Qty,
    pub value: Paise,
    pub price: Paise,
    pub reorder_level: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GstRow {
    pub rate_bps: i64,
    pub taxable: Paise,
    pub cgst: Paise,
    pub sgst: Paise,
    pub igst: Paise,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HsnRow {
    pub hsn: String,
    pub rate_bps: i64,
    pub qty: Qty,
    pub taxable: Paise,
    pub cgst: Paise,
    pub sgst: Paise,
    pub igst: Paise,
}

/// One numbered series of documents issued in a period (GSTR-1 table 13).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocSeries {
    /// "Bills" or "Credit notes".
    pub kind: &'static str,
    pub first: String,
    pub last: String,
    pub issued: i64,
    pub cancelled: i64,
}

/// Bills on one day, the old program's included (switch-over module §4): they count in
/// bills, discount, tax, total, and sales before GST, and are counted apart in `old_bills`
/// and `old_taxable`, because the old program kept no cost and no profit can be worked out
/// for them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DaySales {
    pub date: String,
    pub bills: i64,
    pub discount: Paise,
    pub tax: Paise,
    pub total: Paise,
    pub taxable: Paise,
    /// What the goods on this app's bills cost the shop.
    pub cost: Paise,
    pub old_bills: i64,
    pub old_taxable: Paise,
    /// Bills whose last item came back that day (already taken off `bills`).
    pub bills_back: i64,
}

impl DaySales {
    /// This app's sales before GST less what the goods cost the shop; old bills have no cost.
    pub fn profit(&self) -> Paise {
        self.taxable - self.old_taxable - self.cost
    }
}

/// Bills in one calendar month (PRD §19.3 seasonal apparel trends): the same sums as
/// [`Store::sales_by_day`] gives for the month's days.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MonthSales {
    pub year: i32,
    /// 1 for January.
    pub month: u8,
    pub bills: i64,
    pub discount: Paise,
    pub tax: Paise,
    pub total: Paise,
    pub taxable: Paise,
    pub cost: Paise,
    /// The old program's bills in the month, and their sales before GST (see [`DaySales`]).
    pub old_bills: i64,
    pub old_taxable: Paise,
}

impl MonthSales {
    /// This app's sales before GST less what the goods cost the shop; old bills have no cost.
    pub fn profit(&self) -> Paise {
        self.taxable - self.old_taxable - self.cost
    }
}

/// Each finalized bill between ?1 and ?2 as one row: day, discount, tax, total, sales before
/// GST, cost of goods, 0 (not an old bill), and 1 (a bill); then each credit note (return or
/// exchange) the same way, taken off on the day it was made (the owner, 2026-11-26: a
/// returned bill is not a sale), with the discount the returned pieces had. The credit note
/// that brings the last item of a bill back counts -1 bill, so a bill returned in full is
/// not counted (the user, 2026-11-27). Each bill's cost comes from its own lines (2026-11-28:
/// summing every bill's lines first made a one-day report read the whole year's).
fn app_bills() -> String {
    format!(
        "SELECT i.date AS date, i.discount AS discount, i.cgst + i.sgst + i.igst AS tax, i.total AS total, i.taxable AS taxable,
           COALESCE((SELECT SUM(l.cost) FROM sales_lines l WHERE l.invoice_id = i.id), 0) AS cost, 0 AS old, 1 AS bill
    FROM sales_invoices i
    WHERE i.status = 'final' AND i.tailoring_order_id IS NULL AND i.date BETWEEN ?1 AND ?2
    UNION ALL
    SELECT r.date,
           -COALESCE((SELECT CAST(ROUND(SUM(1.0 * (l.line_discount + l.bill_share) * rl.qty / l.qty)) AS INTEGER)
                      FROM sales_return_lines rl JOIN sales_lines l ON l.id = rl.invoice_line_id WHERE rl.return_id = r.id AND l.qty > 0), 0),
           -(r.cgst + r.sgst + r.igst), -r.total, -r.taxable, -r.cost, 0,
           CASE WHEN {full} THEN -1 ELSE 0 END
    FROM sales_returns r JOIN sales_invoices ri ON ri.id = r.invoice_id
    WHERE ri.tailoring_order_id IS NULL AND r.date BETWEEN ?1 AND ?2",
        full = crate::sales::full_return_event("r", "ri")
    )
}

/// The old program's bills between ?1 and ?2 in the same shape, with 1 for an old bill
/// (switch-over module §4). Its sales before GST are its total less the tax it recorded; it
/// kept no cost.
const OLD_BILLS: &str = "SELECT date, discount, tax, total, total - tax, 0, 1, 1 FROM old_bills WHERE date BETWEEN ?1 AND ?2";

fn bill_rows(old: bool) -> String {
    if old { format!("{} UNION ALL {OLD_BILLS}", app_bills()) } else { app_bills() }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountBalance {
    pub code: String,
    pub name: String,
    pub kind: AccountKind,
    /// Debit minus credit.
    pub balance: Paise,
}

/// One account on a statement, in its usual direction (income and liabilities as credits,
/// assets and expenses as debits). Sales returns show as negative income; drawings as
/// negative equity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatementLine {
    pub code: String,
    pub name: String,
    pub amount: Paise,
}

/// Profit and loss for a period (PRD §19.2), straight from the journals.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfitLoss {
    pub income: Vec<StatementLine>,
    pub expenses: Vec<StatementLine>,
    pub total_income: Paise,
    pub total_expenses: Paise,
    /// Income minus expenses; negative is a loss.
    pub profit: Paise,
}

/// Balance sheet as of a date (PRD §19.2). Profit has no year-end closing entry yet, so
/// all profit to date is shown as its own line under the owner's side.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BalanceSheet {
    pub assets: Vec<StatementLine>,
    pub liabilities: Vec<StatementLine>,
    pub equity: Vec<StatementLine>,
    pub profit_to_date: Paise,
    pub total_assets: Paise,
    pub total_liabilities: Paise,
    /// Equity accounts plus profit to date.
    pub total_equity: Paise,
}

impl BalanceSheet {
    /// Assets equal liabilities plus the owner's side.
    pub fn balances(&self) -> bool {
        self.total_assets == self.total_liabilities + self.total_equity
    }
}

/// One stock movement of an item (PRD §10.1), oldest first, with the stock after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockMove {
    pub id: i64,
    /// Local timestamp, `YYYY-MM-DD HH:MM:SS`.
    pub at: String,
    pub kind: String,
    pub doc_type: String,
    pub doc_id: i64,
    /// Bill, credit note, or document number; the vendor's bill number for vendor bills.
    pub doc_number: String,
    /// Customer or vendor name when the document has one.
    pub party: String,
    /// Signed: positive came in, negative went out.
    pub qty: Qty,
    /// Signed value at cost.
    pub value: Paise,
    /// Stock on hand after this movement.
    pub balance: Qty,
    pub user: String,
    pub reason: String,
}

/// One journal in the day book: what happened, and every account it touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayBookEntry {
    pub id: i64,
    pub date: String,
    pub doc_type: String,
    pub doc_id: i64,
    pub narration: String,
    pub user: String,
    /// Total of the debits (equal to the credits).
    pub amount: Paise,
    /// (account name, debit, credit).
    pub lines: Vec<(String, Paise, Paise)>,
}

/// One account on the trial balance (PRD §19.2): its balance in the debit or credit column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrialLine {
    pub code: String,
    pub name: String,
    pub kind: AccountKind,
    pub debit: Paise,
    pub credit: Paise,
}

/// One entry in an account's ledger (PRD §19.2), one per journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LedgerLine {
    pub date: String,
    pub doc_type: String,
    pub doc_id: i64,
    /// Bill, return, or document number when there is one.
    pub number: String,
    pub narration: String,
    pub user: String,
    pub debit: Paise,
    pub credit: Paise,
    /// Debits less credits after this entry (negative for a credit balance).
    pub balance: Paise,
}

/// One movement on a cash or bank account, with the balance after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookLine {
    pub date: String,
    pub doc_type: String,
    pub narration: String,
    pub money_in: Paise,
    pub money_out: Paise,
    pub balance: Paise,
}

/// Dues of one customer or vendor split by how old the unpaid bills are (PRD §19.2).
/// Payments are set against the oldest bills first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgeingRow {
    pub party_id: i64,
    pub name: String,
    pub phone: String,
    pub total: Paise,
    /// 0–30, 31–60, 61–90, and over 90 days old.
    pub buckets: [Paise; 4],
    /// Date of the oldest bill still (partly) unpaid.
    pub oldest: String,
    pub oldest_days: i64,
}

/// Bucket index for a bill this many days old.
pub fn age_bucket(days: i64) -> usize {
    match days {
        ..=30 => 0,
        31..=60 => 1,
        61..=90 => 2,
        _ => 3,
    }
}

/// Sales of one item, one size and colour, or one group of items (PRD §19.5) in a period,
/// after customer returns (PRD §19.1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemSales {
    /// Product id, or variant id for each size and colour; 0 for groups and service lines.
    pub id: i64,
    /// The group's key, to list its items ([`Store::item_sales`] `within`).
    pub key: String,
    /// The item, or the group ("Biba", "No brand", "Stitching and services").
    pub name: String,
    /// Size and colour, for each size and colour.
    pub detail: String,
    /// The item's brand, shown next to its name; empty on groups.
    pub brand: String,
    /// How many products the row covers: 1 for an item, more for a group.
    pub items: i64,
    /// Sold by the metre rather than by the piece.
    pub metres: bool,
    pub sold: Qty,
    pub returned: Qty,
    /// At the price on the tag, before discount, less what came back (with GST for a shop
    /// that charges it).
    pub gross: Paise,
    /// Discount given on bills, less the share of it on pieces that came back, so a returned
    /// piece's discount is not counted (PRD §19.1).
    pub discount: Paise,
    /// Before GST, after discount, less returns.
    pub sales: Paise,
    /// Cost of what was sold, less the cost of what came back.
    pub cost: Paise,
}

impl ItemSales {
    /// Gross profit as a share of sales, in hundredths of a percent; None with no sales.
    pub fn margin_bps(&self) -> Option<i64> {
        (self.sales.0 > 0).then(|| retail_domain::money::div_round(self.profit().0 as i128 * 10_000, self.sales.0 as i128))
    }

    /// Discount as a share of the price on the tag, in hundredths of a percent; None when
    /// nothing was sold at a price.
    pub fn discount_bps(&self) -> Option<i64> {
        (self.gross.0 > 0).then(|| retail_domain::money::div_round(self.discount.0 as i128 * 10_000, self.gross.0 as i128))
    }

    /// Whether this is the row of stitching and other services, which are not goods.
    pub fn is_services(&self) -> bool {
        self.key == crate::cuts::SERVICES
    }

    pub fn net_qty(&self) -> Qty {
        self.sold - self.returned
    }

    pub fn profit(&self) -> Paise {
        self.sales - self.cost
    }
}

/// What came in from vendors against what went out to customers, for one item, one size and
/// colour, or one group of items (PRD §19.5) in a period (PRD §19.3 purchase-versus-sale
/// analysis and sell-through).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BoughtSold {
    /// Product id, or variant id for each size and colour; 0 for groups (PRD §19.5).
    pub id: i64,
    /// The group's key, to list its items ([`Store::bought_against_sold`] `within`).
    pub key: String,
    /// The item, or the group ("Biba", "No brand").
    pub name: String,
    /// Size and colour, for each size and colour.
    pub detail: String,
    /// The item's brand, shown next to its name; empty on groups.
    pub brand: String,
    /// How many products the row covers: 1 for an item, more for a group.
    pub items: i64,
    pub metres: bool,
    /// On posted vendor bills dated in the period.
    pub bought: Qty,
    /// Sent back to vendors in the period.
    pub sent_back: Qty,
    /// On bills in the period that were not cancelled.
    pub sold: Qty,
    /// Brought back by customers in the period, whatever the bill's date.
    pub returned: Qty,
    /// In the shop now, not at the end of the period.
    pub on_hand: Qty,
}

impl BoughtSold {
    /// Bought, less what went back to vendors.
    pub fn kept(&self) -> Qty {
        self.bought - self.sent_back
    }

    /// Sold, less what customers brought back.
    pub fn net_sold(&self) -> Qty {
        self.sold - self.returned
    }

    /// Sell-through in hundredths of a percent: what sold (less customer returns) out of what
    /// was bought (less what went back to vendors). None when nothing bought was kept, as
    /// when everything sold came from older stock.
    pub fn sell_through_bps(&self) -> Option<i64> {
        let kept = self.kept();
        kept.is_positive().then(|| retail_domain::money::div_round(self.net_sold().0 as i128 * 10_000, kept.0 as i128))
    }
}

/// Vendor bills and debit notes for one vendor in a period (PRD §19.1, §19.2 GST purchase
/// summary). Bills count by bill date, debit notes and payments by their own date.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VendorPurchases {
    pub vendor_id: i64,
    pub name: String,
    pub gstin: String,
    pub bills: i64,
    /// Value before GST, less goods sent back.
    pub taxable: Paise,
    /// Input GST, less GST on goods sent back.
    pub tax: Paise,
    /// Bill totals less debit note totals.
    pub total: Paise,
    /// Debit note totals (included above as reductions).
    pub returned: Paise,
    pub paid: Paise,
}

/// A customer return set against dues is stored as a due receipt (doc_id = the return's
/// id) so the customer's dues go down, but no money moved. A real due receipt has its own
/// "due_receipt" journal (doc_id = the payment's id); the return's journal is a sales return.
/// Use with the payments table aliased as `p`.
pub(crate) const SET_AGAINST_DUES: &str =
    "(p.doc_type = 'due_receipt' AND NOT EXISTS (SELECT 1 FROM journals jx WHERE jx.doc_type = 'due_receipt' AND jx.doc_id = p.id))";

/// One line on a customer's or vendor's statement (PRD §19.1 dues and payment history).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartyEntry {
    pub date: String,
    /// "opening", "bill", "payment", or "return".
    pub kind: String,
    pub number: String,
    pub detail: String,
    /// What this added to the amount owed (the bill total, or old dues).
    pub charged: Paise,
    /// What this took off (paid at the counter or later, or a return set against it).
    pub paid: Paise,
    /// Amount owed after this line.
    pub balance: Paise,
    /// The vendor bill's or the customer bill's id on a "bill" line; 0 on others.
    pub doc_id: i64,
}

/// A customer's dues or a vendor's payable over a period.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartyStatement {
    /// Owed at the start of the period.
    pub opening: Paise,
    pub entries: Vec<PartyEntry>,
    /// Owed at the end of the period.
    pub closing: Paise,
}

/// One vendor bill line for an item: what was paid for it, and to whom (PRD §19.1
/// vendor-wise product cost history).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorCost {
    pub vendor_id: i64,
    pub vendor: String,
    pub bill_date: String,
    pub supplier_bill_no: String,
    pub qty: Qty,
    /// Rate on the vendor's bill, before discount and GST.
    pub rate: Paise,
    pub discount_bps: i64,
    /// What one piece (or metre) really cost after discount, before GST.
    pub net_rate: Paise,
    pub gst_rate_bps: i64,
    /// What it cost the shop: with that GST when the shop cannot claim it back.
    pub our_cost: Paise,
}

/// One stock correction or own-use/gift/sample document (PRD §19.1 stock adjustments).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockWriteOff {
    /// "count", "lost", "damaged", "own_use", "gift", or "sample".
    pub kind: String,
    pub date: String,
    pub number: String,
    pub note: String,
    /// Each item with its change in stock (negative when it went down).
    pub items: Vec<(String, Qty)>,
    /// Cost of the stock that went out.
    pub value_down: Paise,
    /// Cost of the stock that was found on a shelf count.
    pub value_up: Paise,
    /// Purchase GST attached to the items that went out, for the accountant.
    pub itc_to_reverse: Paise,
    pub user: String,
}

impl StockWriteOff {
    pub fn is_correction(&self) -> bool {
        matches!(self.kind.as_str(), "count" | "lost" | "damaged")
    }
}

/// A customer return, exchange, cancelled bill, or goods sent back to a vendor (PRD §19.1).
/// These are separate business events from discounts and are listed apart from them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnEvent {
    /// "return", "exchange", "cancel", or "vendor_return".
    pub kind: String,
    pub date: String,
    /// Credit note, bill, or debit note number.
    pub number: String,
    /// The original bill number for customer returns.
    pub against: String,
    /// Customer or vendor name.
    pub party: String,
    pub reason: String,
    /// How it was settled: refund, reduce_dues, exchange_credit, reduce_payable, or the
    /// refund mode for cancelled bills.
    pub settlement: String,
    pub amount: Paise,
    pub user: String,
}

/// Money in and out by one payment mode in a period (PRD §19.1 payments by mode).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModeTotals {
    /// cash, upi, card, or bank.
    pub mode: String,
    /// For UPI and bank transfers, the account the money went to or came from, when the
    /// shop has UPI IDs or more than one bank account set up (UPI QR PRD §8); else empty.
    pub account: String,
    pub money_in: Paise,
    pub money_out: Paise,
    /// (payment doc_type, direction, amount), biggest first.
    pub parts: Vec<(String, String, Paise)>,
}

/// One size/colour on the stock valuation (PRD §19.2): what was on hand at the end of a day
/// and its value at weighted-average cost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValuationRow {
    pub variant_id: i64,
    pub product_id: i64,
    pub name: String,
    /// Shown next to the name (PRD §19.5).
    pub brand: String,
    pub size: String,
    pub color: String,
    pub sku: String,
    /// The group it is listed under on the statement ("Womenswear", "No section"); empty
    /// when the statement is not grouped.
    pub group: String,
    /// True for fabric and other goods sold by the metre.
    pub metres: bool,
    pub qty: Qty,
    pub value: Paise,
}

impl ValuationRow {
    /// Value of one piece or metre, to the nearest paisa; zero when none were on hand.
    pub fn average_cost(&self) -> Paise {
        let (v, q) = (self.value.0 as i128 * 1000, self.qty.0 as i128);
        if q == 0 {
            return Paise::ZERO;
        }
        let sign = v.signum() * q.signum();
        Paise((sign * ((2 * v.abs() + q.abs()) / (2 * q.abs()))) as i64)
    }
}

/// Stock at cost at the end of a day (PRD §19.2 financial-year stock valuation), cut by a
/// product detail (PRD §19.5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StockValuation {
    /// Each size and colour on hand (only the opened group's, when one is), under its group
    /// for the printed statement: groups biggest value first, then items by name. The group
    /// is empty when the cut is each item or each size and colour.
    pub rows: Vec<ValuationRow>,
    /// The rows on screen: each size and colour, each item, or each group, as cut.
    pub lines: Vec<StockLine>,
    /// All stock, whatever group is opened.
    pub total: Paise,
    /// The Inventory (stock value) account on the same day. Equal to `total` when the stock
    /// ledger and the books agree.
    pub books: Paise,
    /// Customer returns held out of sale for checking on that day, at cost. They are in their
    /// own account, not in stock, so they are not in `rows` or `total`.
    pub held: Paise,
}

/// Subtotal of one department or kind on the stock valuation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ValuationGroup {
    pub name: String,
    /// Sizes and colours (rows) in the group.
    pub items: usize,
    /// Products the rows belong to.
    pub products: usize,
    pub pieces: Qty,
    pub metres: Qty,
    pub value: Paise,
}

impl StockValuation {
    pub fn matches_books(&self) -> bool {
        self.total == self.books
    }

    /// How many products the rows belong to.
    pub fn products(&self) -> usize {
        let mut ids: Vec<i64> = self.rows.iter().map(|r| r.product_id).collect();
        ids.sort_unstable();
        ids.dedup();
        ids.len()
    }

    /// Subtotals in the order the groups appear in `rows`.
    pub fn groups(&self) -> Vec<ValuationGroup> {
        let mut out: Vec<ValuationGroup> = Vec::new();
        let mut seen: Vec<(usize, i64)> = Vec::new();
        for r in &self.rows {
            if out.last().is_none_or(|g| g.name != r.group) {
                out.push(ValuationGroup { name: r.group.clone(), ..Default::default() });
            }
            let at = out.len();
            let g = out.last_mut().expect("pushed above");
            g.items += 1;
            if !seen.contains(&(at, r.product_id)) {
                seen.push((at, r.product_id));
                g.products += 1;
            }
            if r.metres {
                g.metres += r.qty;
            } else {
                g.pieces += r.qty;
            }
            g.value += r.value;
        }
        out
    }
}

/// A size or colour that is in the shop but has not sold for a while (PRD §19.3 slow-moving
/// stock, §19.4 Slow Stock), for clearance decisions, or an item or group of them (PRD
/// §19.5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SlowItem {
    /// Variant id for each size and colour, product id for each item, 0 for a group.
    pub id: i64,
    /// The group's key, to list its items ([`Store::slow_stock_by`] `within`).
    pub key: String,
    /// The item, or the group ("Biba", "No brand").
    pub name: String,
    /// How many products the row covers.
    pub items: i64,
    /// Shown next to the name (PRD §19.5).
    pub brand: String,
    pub size: String,
    pub color: String,
    pub sku: String,
    /// False when the owner stopped selling the item or its product (every one of them, for
    /// a group).
    pub on_sale: bool,
    pub metres: bool,
    pub qty: Qty,
    /// Value at cost of what is on hand now.
    pub value: Paise,
    /// Last bill (not cancelled) with this item, `YYYY-MM-DD`; None if it never sold. For
    /// an item or group, the latest of its sizes and colours.
    pub last_sold: Option<String>,
    /// First and last time it came in from a vendor bill or opening stock (bill dates).
    pub first_in: Option<String>,
    pub last_in: Option<String>,
    /// Days since the last sale, or since it first came in when it never sold; for an item
    /// or group, the fewest of its sizes and colours.
    pub days_unsold: i64,
}

impl Tally for SlowItem {
    fn add(&mut self, o: &Self) {
        // Slow items are always on hand, so nothing in stock means nothing added yet.
        let first = self.qty.is_zero();
        self.days_unsold = if first { o.days_unsold } else { self.days_unsold.min(o.days_unsold) };
        self.on_sale = self.on_sale || o.on_sale;
        self.qty = self.qty + o.qty;
        self.value = self.value + o.value;
        self.last_sold = self.last_sold.clone().max(o.last_sold.clone());
        self.last_in = self.last_in.clone().max(o.last_in.clone());
        self.first_in = match (&self.first_in, &o.first_in) {
            (Some(a), Some(b)) => Some(a.min(b).clone()),
            (a, b) => a.clone().or_else(|| b.clone()),
        };
    }
}

/// One row of a stock report (PRD §19.5): a size and colour, an item (all its sizes and
/// colours), or a group of items, with what is on hand.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StockLine {
    /// Variant id for each size and colour, product id for each item, 0 for a group.
    pub id: i64,
    /// The group's key, to list its items (`within`).
    pub key: String,
    /// The item, or the group ("Biba", "No brand").
    pub name: String,
    /// Size, colour, and item code, for each size and colour.
    pub size: String,
    pub colour: String,
    pub sku: String,
    /// The item's brand, shown next to its name; empty on groups.
    pub brand: String,
    /// How many products the row covers.
    pub items: i64,
    pub metres: bool,
    pub qty: Qty,
    /// At weighted-average cost, before GST.
    pub value: Paise,
    /// The selling price, GST included, for each size and colour; zero otherwise.
    pub price: Paise,
    /// What the stock would sell for at today's selling prices, GST included.
    pub at_price: Paise,
}

impl StockLine {
    /// Value of one piece or metre, to the nearest paisa; zero when none are on hand.
    pub fn average_cost(&self) -> Paise {
        if self.qty.is_zero() { Paise::ZERO } else { Paise(retail_domain::money::div_round(self.value.0 as i128 * 1000, self.qty.0 as i128)) }
    }
}

/// What a stock report adds up.
#[derive(Debug, Clone, Default)]
pub(crate) struct StockSums {
    qty: Qty,
    value: Paise,
    at_price: Paise,
}

impl StockSums {
    fn new(f: &Facts, qty: Qty, value: Paise) -> StockSums {
        StockSums { qty, value, at_price: Paise(retail_domain::money::div_round(qty.0 as i128 * f.price.0 as i128, 1000)) }
    }
}

impl Tally for StockSums {
    fn add(&mut self, o: &Self) {
        self.qty = self.qty + o.qty;
        self.value = self.value + o.value;
        self.at_price = self.at_price + o.at_price;
    }
}

/// A stock report row from a cut's row: the size, colour, item code, and price only for each
/// size and colour.
fn stock_line(g: Rolled<StockSums>, cut: &ItemCut) -> StockLine {
    let each = *cut == ItemCut::Variant;
    let pick = |s: &str| if each { s.trim().to_string() } else { String::new() };
    StockLine {
        id: g.id,
        size: pick(&g.facts.size),
        colour: pick(&g.facts.colour),
        sku: pick(&g.facts.sku),
        price: if each { g.facts.price } else { Paise::ZERO },
        key: g.key,
        name: g.name,
        brand: g.brand,
        items: g.items,
        metres: g.metres,
        qty: g.tally.qty,
        value: g.tally.value,
        at_price: g.tally.at_price,
    }
}

/// Stock rows in report order: items by name, then size and colour; groups biggest value at
/// cost first.
fn sort_stock(lines: &mut [StockLine], groups: bool) {
    lines.sort_by(|a, b| {
        let by_value = if groups { b.value.cmp(&a.value) } else { std::cmp::Ordering::Equal };
        by_value.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then_with(|| a.size.cmp(&b.size)).then_with(|| a.colour.cmp(&b.colour)).then(a.id.cmp(&b.id))
    });
}

/// The columns [`facts`] reads, first in a report's SELECT, for one size and colour (or a
/// service line, with no variant) and its product.
pub(crate) const FACTS: &str = "COALESCE(v.id, 0), COALESCE(p.id, 0), COALESCE(p.name, 'Stitching and services'), COALESCE(p.brand, ''), COALESCE(p.department, ''),
    COALESCE(p.category, ''), COALESCE(p.kind, ''), COALESCE(v.size, ''), COALESCE(v.color, ''), COALESCE(v.price, 0), COALESCE(p.unit, ''), COALESCE(v.sku, ''),
    COALESCE(p.item, ''), COALESCE(p.model, ''), COALESCE(p.attributes, ''), COALESCE(p.sub_item, ''),
    COALESCE(v.newer_id IS NOT NULL OR EXISTS(SELECT 1 FROM variants w WHERE w.newer_id = v.id), 0)";
/// How many columns [`FACTS`] has.
pub(crate) const FACT_COLUMNS: usize = 17;

/// One size and colour's details from the [`FACTS`] columns.
pub(crate) fn facts(r: &rusqlite::Row) -> rusqlite::Result<Facts> {
    Ok(Facts {
        vid: r.get(0)?,
        pid: r.get(1)?,
        name: r.get(2)?,
        brand: r.get(3)?,
        section: r.get(4)?,
        category: r.get(5)?,
        kind: r.get(6)?,
        size: r.get(7)?,
        colour: r.get(8)?,
        price: Paise(r.get(9)?),
        metres: r.get::<_, String>(10)?.eq_ignore_ascii_case("MTR"),
        sku: r.get(11)?,
        item: r.get(12)?,
        model: r.get(13)?,
        others: other_details(&r.get::<_, String>(14)?),
        sub_item: r.get(15)?,
        other_prices: r.get(16)?,
    })
}

/// The details a product's `attributes` keep (Fabric, Weave…), each by its key as
/// [`crate::cuts::detail_key`] makes it, with values that are text.
fn other_details(attributes: &str) -> Vec<(String, String)> {
    match serde_json::from_str::<serde_json::Value>(attributes) {
        Ok(serde_json::Value::Object(map)) => map
            .into_iter()
            .filter_map(|(k, v)| match v {
                serde_json::Value::String(s) => Some((crate::cuts::detail_key(&k), s)),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// How Discount Watch groups bill lines: by the reason on the bill, by who made it, or by a
/// product detail (PRD §19.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscountGroup {
    Reason,
    Cashier,
    Cut(ItemCut),
}

impl DiscountGroup {
    /// The choice at position `i` of Discount Watch's Group by menu: Reason, Cashier, then
    /// each cut in [`ItemCut::menu`]'s order for a shop with the details `kinds`.
    pub fn at(i: i32, kinds: &[String]) -> DiscountGroup {
        match i {
            1 => DiscountGroup::Cashier,
            i if i >= 2 => DiscountGroup::Cut(ItemCut::at(i - 2, kinds)),
            _ => DiscountGroup::Reason,
        }
    }
}

/// One group in Discount Watch (PRD §12). Covers every line on finalized bills in the
/// period, discounted or not, so the rate is discount over gross sales in that group.
/// Cancelled bills are left out; returns are their own event and are not netted here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscountRow {
    /// By a product detail: product id for each item, variant id for each size and colour, 0
    /// for groups. Zero by reason or cashier.
    pub id: i64,
    /// The group's key, to list its items (`within`); empty by reason or cashier.
    pub key: String,
    /// The reason, cashier, item, or group ("Biba", "No brand", "Stitching and services").
    pub label: String,
    /// Size and colour, for each size and colour.
    pub detail: String,
    /// The item's brand, shown next to its name; empty on groups.
    pub brand: String,
    /// How many products the row covers, by a product detail.
    pub items: i64,
    pub metres: bool,
    /// Pieces (or metres) on the bills, by a product detail; zero by reason or cashier.
    pub qty: Qty,
    pub bills: i64,
    /// Listed selling price times quantity, before any discount (GST included).
    pub gross: Paise,
    /// Line discounts plus each line's share of bill discounts.
    pub discount: Paise,
    /// After discount, before GST.
    pub taxable: Paise,
    /// Cost of the goods at the time of sale.
    pub cost: Paise,
}

/// What Discount Watch adds up by a product detail: the bills are kept, so a bill with two
/// of a group's items counts once.
#[derive(Debug, Clone, Default)]
pub(crate) struct DiscountSums {
    bills: std::collections::BTreeSet<i64>,
    qty: Qty,
    gross: Paise,
    discount: Paise,
    taxable: Paise,
    cost: Paise,
}

impl Tally for DiscountSums {
    fn add(&mut self, o: &Self) {
        self.bills.extend(o.bills.iter().copied());
        self.qty = self.qty + o.qty;
        self.gross = self.gross + o.gross;
        self.discount = self.discount + o.discount;
        self.taxable = self.taxable + o.taxable;
        self.cost = self.cost + o.cost;
    }
}

impl DiscountRow {
    /// Whether this is the row of stitching and other services, which are not goods.
    pub fn is_services(&self) -> bool {
        self.key == crate::cuts::SERVICES
    }

    /// Discount as basis points of gross sales.
    pub fn rate_bps(&self) -> i64 {
        if self.gross.0 <= 0 { 0 } else { (self.discount.0 as i128 * 10_000 / self.gross.0 as i128) as i64 }
    }

    /// Gross profit after discount: sales before GST less cost.
    pub fn profit(&self) -> Paise {
        self.taxable - self.cost
    }
}

/// Bill lines added up into Discount Watch rows by `cut`, only those in every group of
/// `within`, biggest discount first.
fn discount_rows(rows: &[(Facts, DiscountSums)], cut: &ItemCut, within: &Only) -> Vec<DiscountRow> {
    let mut out: Vec<DiscountRow> = roll_up(rows, cut, within)
        .into_iter()
        .map(|g| DiscountRow {
            id: g.id,
            key: g.key,
            label: g.name,
            detail: g.detail,
            brand: g.brand,
            items: g.items,
            metres: g.metres,
            qty: g.tally.qty,
            bills: g.tally.bills.len() as i64,
            gross: g.tally.gross,
            discount: g.tally.discount,
            taxable: g.tally.taxable,
            cost: g.tally.cost,
        })
        .collect();
    out.sort_by(|a, b| b.discount.cmp(&a.discount).then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase())).then_with(|| a.detail.cmp(&b.detail)).then(a.id.cmp(&b.id)));
    out
}

/// Discount Watch's headline figures (the user, 2026-12-03): how much discount, on how many
/// bills, and where it came from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscountFigures {
    /// Finalized bills with the items kept, and those with any discount on them.
    pub bills: i64,
    pub discounted_bills: i64,
    /// Listed selling price times quantity, before any discount (GST included).
    pub gross: Paise,
    pub discount: Paise,
    /// The discount's three parts, which add up to it: typed at the counter (on a line or the
    /// whole bill), from a scheduled sale or combo, and from a customer's price list.
    pub counter: Paise,
    pub sale: Paise,
    pub price_list: Paise,
    /// After discount, before GST, and the goods' cost.
    pub taxable: Paise,
    pub cost: Paise,
}

impl DiscountFigures {
    /// Discount as basis points of the listed price.
    pub fn rate_bps(&self) -> i64 {
        if self.gross.0 <= 0 { 0 } else { (self.discount.0 as i128 * 10_000 / self.gross.0 as i128) as i64 }
    }

    /// Gross profit after discount: sales before GST less cost.
    pub fn profit(&self) -> Paise {
        self.taxable - self.cost
    }
}

impl Store {
    /// Expenses recorded in `[from, to]` by head: (account name, entries, amount), biggest first.
    pub fn expenses_by_head(&self, from: Date, to: Date) -> StoreResult<Vec<(String, i64, Paise)>> {
        self.books_open()?;
        let mut st = self.conn().prepare(
            "SELECT a.name, COUNT(DISTINCT j.id), SUM(l.debit) - SUM(l.credit)
             FROM journals j JOIN journal_lines l ON l.journal_id = j.id JOIN accounts a ON a.code = l.account_code
             WHERE j.book = 'shop' AND j.doc_type = 'expense' AND a.kind = 'expense' AND j.date BETWEEN ?1 AND ?2
             GROUP BY a.code ORDER BY 3 DESC, 1",
        )?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| Ok((r.get(0)?, r.get(1)?, Paise(r.get(2)?))))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Money that actually moved, by mode, in `[from, to]`. Customer returns set against
    /// dues are left out because no money moved (see [`SET_AGAINST_DUES`]).
    pub fn payments_by_mode(&self, from: Date, to: Date) -> StoreResult<Vec<ModeTotals>> {
        self.books_open()?;
        let c = self.conn();
        let banks: i64 = c.query_row("SELECT COUNT(*) FROM bank_accounts WHERE active = 1", [], |r| r.get(0))?;
        let any_upi: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM upi_ids)", [], |r| r.get(0))?;
        let split = banks > 1 || any_upi;
        let mut st = c.prepare(&format!(
            "SELECT p.mode, COALESCE(a.name, ''), p.doc_type, p.direction, SUM(p.amount) FROM payments p LEFT JOIN accounts a ON a.code = p.account_code
             WHERE p.date BETWEEN ?1 AND ?2 AND NOT {SET_AGAINST_DUES} AND NOT {TAILORING_PAYMENT}
             GROUP BY p.mode, p.account_code, p.doc_type, p.direction ORDER BY SUM(p.amount) DESC"
        ))?;
        let rows: Vec<(String, String, String, String, i64)> =
            st.query_map([fmt_date(from), fmt_date(to)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<Result<_, _>>()?;
        let order = ["cash", "upi", "card", "bank"];
        let mut out: Vec<ModeTotals> = Vec::new();
        for (mode, account, doc, dir, amount) in rows {
            let account = if split && (mode == "upi" || mode == "bank") { account } else { String::new() };
            let i = match out.iter().position(|m| m.mode == mode && m.account == account) {
                Some(i) => i,
                None => {
                    out.push(ModeTotals { mode: mode.clone(), account, ..Default::default() });
                    out.len() - 1
                }
            };
            let m = &mut out[i];
            if dir == "in" { m.money_in += Paise(amount) } else { m.money_out += Paise(amount) }
            m.parts.push((doc, dir, Paise(amount)));
        }
        out.sort_by(|a, b| {
            let rank = |m: &ModeTotals| order.iter().position(|o| *o == m.mode).unwrap_or(order.len());
            rank(a).cmp(&rank(b)).then(a.account.cmp(&b.account))
        });
        Ok(out)
    }

    /// Customer returns, exchanges, cancelled bills, and returns to vendors in `[from, to]`,
    /// newest first.
    pub fn returns_and_cancellations(&self, from: Date, to: Date) -> StoreResult<Vec<ReturnEvent>> {
        self.books_open()?;
        let mut st = self.conn().prepare(
            "SELECT * FROM (
                SELECT r.kind, r.date, r.number, i.number, i.customer_name, r.reason, r.settlement, r.total, COALESCE(u.name, ''), r.created_at
                FROM sales_returns r JOIN sales_invoices i ON i.id = r.invoice_id LEFT JOIN users u ON u.id = r.created_by
                WHERE r.date BETWEEN ?1 AND ?2 AND r.undone_at IS NULL
                UNION ALL
                SELECT 'cancel', substr(i.cancelled_at, 1, 10), i.number, '', i.customer_name, i.cancel_reason,
                       COALESCE((SELECT group_concat(mode, ', ') FROM payments WHERE doc_type = 'sale_cancel' AND doc_id = i.id), ''),
                       i.total, COALESCE(u.name, ''), i.cancelled_at
                FROM sales_invoices i LEFT JOIN users u ON u.id = i.cancelled_by
                WHERE i.status = 'cancelled' AND i.edited_into IS NULL AND i.tailoring_order_id IS NULL AND substr(i.cancelled_at, 1, 10) BETWEEN ?1 AND ?2
                UNION ALL
                SELECT 'vendor_return', r.date, r.number, '', v.name, r.reason, r.settlement, r.total, COALESCE(u.name, ''), r.created_at
                FROM purchase_returns r JOIN vendors v ON v.id = r.vendor_id LEFT JOIN users u ON u.id = r.created_by
                WHERE r.date BETWEEN ?1 AND ?2)
             ORDER BY 10 DESC",
        )?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| {
            Ok(ReturnEvent {
                kind: r.get(0)?,
                date: r.get(1)?,
                number: r.get(2)?,
                against: r.get(3)?,
                party: r.get(4)?,
                reason: r.get(5)?,
                settlement: r.get(6)?,
                amount: Paise(r.get(7)?),
                user: r.get(8)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Statement of a customer's dues (`vendor` false) or what the shop owes a vendor
    /// (`vendor` true), in date order with a running balance. Lines before `from` are
    /// added into the opening balance. The closing balance matches the party's dues.
    pub fn party_statement(&self, vendor: bool, party_id: i64, from: Date, to: Date) -> StoreResult<PartyStatement> {
        let sql = if vendor {
            "SELECT * FROM (
                SELECT o.date AS d, 'opening' AS k, '' AS n, o.note, o.amount AS ch, 0 AS pd, o.created_at AS at, 0 AS doc
                FROM opening_balances o WHERE o.party_type = 'vendor' AND o.party_id = ?1
                UNION ALL
                SELECT b.bill_date, 'bill', b.supplier_bill_no, '', b.total, 0, COALESCE(b.posted_at, b.created_at), b.id
                FROM purchase_bills b WHERE b.vendor_id = ?1 AND b.status = 'posted'
                UNION ALL
                SELECT p.date, 'payment',
                       CASE WHEN p.doc_type = 'purchase_bill' THEN COALESCE((SELECT supplier_bill_no FROM purchase_bills WHERE id = p.doc_id), '') ELSE '' END,
                       p.mode || CASE WHEN p.note <> '' AND p.doc_type <> 'purchase_bill' THEN ' · ' || p.note ELSE '' END, 0, p.amount, p.created_at, 0
                FROM payments p WHERE p.party_type = 'vendor' AND p.party_id = ?1 AND p.direction = 'out'
                UNION ALL
                SELECT r.date, 'return', r.number, r.reason, 0, r.total, r.created_at, 0
                FROM purchase_returns r WHERE r.vendor_id = ?1 AND r.settlement = 'reduce_payable'
                UNION ALL
                SELECT f.date, 'sale_support', f.number, COALESCE((SELECT name FROM sales_campaigns WHERE id = f.campaign_id), ''), 0, f.amount, f.created_at, 0
                FROM sale_funding_claims f WHERE f.vendor_id = ?1)
             ORDER BY d, k <> 'opening', at"
                .to_string()
        } else {
            format!(
                "SELECT * FROM (
                SELECT o.date AS d, 'opening' AS k, '' AS n, o.note, o.amount AS ch, 0 AS pd, o.created_at AS at, 0 AS doc
                FROM opening_balances o WHERE o.party_type = 'customer' AND o.party_id = ?1
                UNION ALL
                SELECT i.date, 'bill', i.number,
                       COALESCE((SELECT group_concat(mode, ', ') FROM payments WHERE doc_type = 'sale' AND doc_id = i.id), '')
                         || CASE WHEN i.advance_applied > 0 THEN ' · stitching advance' ELSE '' END,
                       i.total, i.total - i.due, i.created_at, i.id
                FROM sales_invoices i WHERE i.customer_id = ?1 AND i.status = 'final' AND i.tailoring_book = 0
                UNION ALL
                SELECT p.date, CASE WHEN {SET_AGAINST_DUES} THEN 'return' ELSE 'payment' END,
                       CASE WHEN {SET_AGAINST_DUES} THEN COALESCE((SELECT number FROM sales_returns WHERE id = p.doc_id), '') ELSE '' END,
                       CASE WHEN {SET_AGAINST_DUES} THEN 'set against dues' ELSE p.mode || CASE WHEN p.note <> '' THEN ' · ' || p.note ELSE '' END END,
                       0, p.amount, p.created_at, 0
                FROM payments p WHERE p.party_type = 'customer' AND p.party_id = ?1 AND p.doc_type = 'due_receipt')
             ORDER BY d, k <> 'opening', at"
            )
        };
        let mut st = self.conn().prepare(&sql)?;
        let all = st
            .query_map([party_id], |r| {
                Ok(PartyEntry {
                    date: r.get(0)?,
                    kind: r.get(1)?,
                    number: r.get(2)?,
                    detail: r.get(3)?,
                    charged: Paise(r.get(4)?),
                    paid: Paise(r.get(5)?),
                    balance: Paise::ZERO,
                    doc_id: r.get(7)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let (from, to) = (fmt_date(from), fmt_date(to));
        let mut out = PartyStatement::default();
        let mut bal = Paise::ZERO;
        for mut e in all {
            if e.date.as_str() > to.as_str() {
                break;
            }
            bal = bal + e.charged - e.paid;
            if e.date < from {
                out.opening = bal;
                continue;
            }
            e.balance = bal;
            out.entries.push(e);
        }
        out.closing = bal;
        Ok(out)
    }

    /// Every posted vendor bill line for one size/colour, newest first.
    pub fn vendor_cost_history(&self, variant_id: i64) -> StoreResult<Vec<VendorCost>> {
        self.books_open()?;
        let claims = crate::setup::load_company(self.conn())?.scheme.charges_gst();
        let mut st = self.conn().prepare(
            "SELECT v.id, v.name, b.bill_date, b.supplier_bill_no, l.qty, l.rate, l.discount_bps, l.taxable, l.gst_rate_bps
             FROM purchase_lines l JOIN purchase_bills b ON b.id = l.bill_id JOIN vendors v ON v.id = b.vendor_id
             WHERE l.variant_id = ?1 AND b.status = 'posted' AND l.qty > 0
             ORDER BY b.bill_date DESC, b.id DESC, l.line_no",
        )?;
        let rows = st.query_map([variant_id], |r| {
            let qty: i64 = r.get(4)?;
            let taxable: i64 = r.get(7)?;
            // Taxable value per whole unit, rounded to the nearest paisa. Qty is in thousandths.
            let net = (taxable as i128 * 1000 * 2 + qty as i128) / (qty as i128 * 2);
            Ok(VendorCost {
                vendor_id: r.get(0)?,
                vendor: r.get(1)?,
                bill_date: r.get(2)?,
                supplier_bill_no: r.get(3)?,
                qty: Qty(qty),
                rate: Paise(r.get(5)?),
                discount_bps: r.get(6)?,
                net_rate: Paise(net as i64),
                gst_rate_bps: r.get(8)?,
                our_cost: retail_domain::purchase::piece_cost(Paise(net as i64), 0, r.get(8)?, claims),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Stock corrections and own-use, gift, and sample documents in `[from, to]`, newest first.
    pub fn stock_write_offs(&self, from: Date, to: Date) -> StoreResult<Vec<StockWriteOff>> {
        self.books_open()?;
        let c = self.conn();
        let mut st = c.prepare(
            "SELECT * FROM (
                SELECT 'adj' AS src, a.id, a.reason, a.date, a.number, a.note, a.value_down, a.value_up, a.itc_to_reverse, COALESCE(u.name, ''), a.created_at
                FROM stock_adjustments a LEFT JOIN users u ON u.id = a.created_by WHERE a.date BETWEEN ?1 AND ?2
                UNION ALL
                SELECT 'own', o.id, o.reason, o.date, o.number, o.note, o.total_cost, 0, o.itc_to_reverse, COALESCE(u.name, ''), o.created_at
                FROM own_use_docs o LEFT JOIN users u ON u.id = o.created_by WHERE o.date BETWEEN ?1 AND ?2)
             ORDER BY 11 DESC, 2 DESC",
        )?;
        let docs = st
            .query_map([fmt_date(from), fmt_date(to)], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    StockWriteOff {
                        kind: r.get(2)?,
                        date: r.get(3)?,
                        number: r.get(4)?,
                        note: r.get(5)?,
                        items: Vec::new(),
                        value_down: Paise(r.get(6)?),
                        value_up: Paise(r.get(7)?),
                        itc_to_reverse: Paise(r.get(8)?),
                        user: r.get(9)?,
                    },
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let name = "p.name || CASE WHEN v.size <> '' THEN ' · ' || v.size ELSE '' END || CASE WHEN v.color <> '' THEN ' · ' || v.color ELSE '' END";
        let mut adj = c.prepare(&format!(
            "SELECT {name}, l.counted - l.expected FROM stock_adjustment_lines l JOIN variants v ON v.id = l.variant_id JOIN products p ON p.id = v.product_id
             WHERE l.adjustment_id = ?1 AND l.counted <> l.expected ORDER BY l.id"
        ))?;
        let mut own = c.prepare(&format!(
            "SELECT {name}, -l.qty FROM own_use_lines l JOIN variants v ON v.id = l.variant_id JOIN products p ON p.id = v.product_id WHERE l.doc_id = ?1 ORDER BY l.id"
        ))?;
        let mut out = Vec::with_capacity(docs.len());
        for (src, id, mut d) in docs {
            let st = if src == "adj" { &mut adj } else { &mut own };
            d.items = st.query_map([id], |r| Ok((r.get(0)?, Qty(r.get(1)?))))?.collect::<Result<_, _>>()?;
            out.push(d);
        }
        Ok(out)
    }

    /// Purchases per vendor in `[from, to]`, biggest first. Posted bills only.
    pub fn purchases_by_vendor(&self, from: Date, to: Date) -> StoreResult<Vec<VendorPurchases>> {
        self.books_open()?;
        let mut st = self.conn().prepare(
            "SELECT v.id, v.name, v.gstin, SUM(x.bills), SUM(x.taxable), SUM(x.tax), SUM(x.total), SUM(x.returned), SUM(x.paid) FROM (
                SELECT vendor_id AS vid, 1 AS bills, taxable, cgst + sgst + igst AS tax, total, 0 AS returned, 0 AS paid
                FROM purchase_bills WHERE status = 'posted' AND bill_date BETWEEN ?1 AND ?2
                UNION ALL
                SELECT vendor_id, 0, -taxable, -(cgst + sgst + igst), -total, total, 0 FROM purchase_returns WHERE date BETWEEN ?1 AND ?2
                UNION ALL
                SELECT party_id, 0, 0, 0, 0, 0, amount FROM payments WHERE party_type = 'vendor' AND direction = 'out' AND date BETWEEN ?1 AND ?2) x
             JOIN vendors v ON v.id = x.vid
             GROUP BY v.id ORDER BY SUM(x.total) DESC, v.name",
        )?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| {
            Ok(VendorPurchases {
                vendor_id: r.get(0)?,
                name: r.get(1)?,
                gstin: r.get(2)?,
                bills: r.get(3)?,
                taxable: Paise(r.get(4)?),
                tax: Paise(r.get(5)?),
                total: Paise(r.get(6)?),
                returned: Paise(r.get(7)?),
                paid: Paise(r.get(8)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Item sales in `[from, to]`: bills by bill date, returns by return date, cut by `cut`
    /// (PRD §19.5), only the items in every group of `within`.
    /// Sorted by sales before GST, best first. Stitching and other service lines are one row
    /// in every cut.
    pub fn item_sales(&self, from: Date, to: Date, cut: ItemCut, within: impl Into<Only>) -> StoreResult<Vec<ItemSales>> {
        let within: Only = within.into();
        self.books_open()?;
        let sql = format!(
            "SELECT {FACTS}, SUM(sold), SUM(ret), SUM(taxable), SUM(cost), SUM(gross), SUM(discount) FROM (
                SELECT l.variant_id AS vid, l.qty AS sold, 0 AS ret, l.taxable AS taxable, l.cost AS cost, l.gross AS gross, l.line_discount + l.bill_share AS discount
                FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
                WHERE i.status = 'final' AND i.tailoring_order_id IS NULL AND i.date BETWEEN ?1 AND ?2
                UNION ALL
                SELECT l.variant_id, 0, r.qty, -r.taxable, -r.cost,
                       -CAST(ROUND(1.0 * l.gross * r.qty / l.qty) AS INTEGER),
                       -CAST(ROUND(1.0 * (l.line_discount + l.bill_share) * r.qty / l.qty) AS INTEGER)
                FROM sales_return_lines r JOIN sales_lines l ON l.id = r.invoice_line_id JOIN sales_returns sr ON sr.id = r.return_id
                WHERE sr.date BETWEEN ?1 AND ?2 AND l.qty > 0) x
             LEFT JOIN variants v ON v.id = x.vid LEFT JOIN products p ON p.id = v.product_id
             GROUP BY COALESCE(v.id, 0)"
        );
        let mut st = self.conn().prepare(&sql)?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| {
            Ok((
                facts(r)?,
                ItemSales {
                    sold: Qty(r.get(FACT_COLUMNS)?),
                    returned: Qty(r.get(FACT_COLUMNS + 1)?),
                    sales: Paise(r.get(FACT_COLUMNS + 2)?),
                    cost: Paise(r.get(FACT_COLUMNS + 3)?),
                    gross: Paise(r.get(FACT_COLUMNS + 4)?),
                    discount: Paise(r.get(FACT_COLUMNS + 5)?),
                    ..Default::default()
                },
            ))
        })?;
        let rows: Vec<(Facts, ItemSales)> = rows.collect::<Result<_, _>>()?;
        let mut out: Vec<ItemSales> = roll_up(&rows, &cut, &within)
            .into_iter()
            .map(|g| ItemSales { id: g.id, key: g.key, name: g.name, detail: g.detail, brand: g.brand, items: g.items, metres: g.metres, ..g.tally })
            .collect();
        out.sort_by(|a, b| b.sales.cmp(&a.sales).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())).then_with(|| a.detail.cmp(&b.detail)).then(a.id.cmp(&b.id)));
        Ok(out)
    }

    /// Bought against sold in `[from, to]` (PRD §19.3), cut by `cut` (PRD §19.5), only the
    /// items in every group of `within`: vendor bills by bill
    /// date, returns to vendors, bills (not cancelled), and customer returns each by their own
    /// date. Only items with one of these in the period are listed, lowest sell-through
    /// first; rows with nothing bought and kept come last, most sold first. Stitching and
    /// other services are left out. On hand is today's stock: all of an item's sizes and
    /// colours for cuts by product, only the sizes and colours listed for cuts by size,
    /// colour, or price range.
    pub fn bought_against_sold(&self, from: Date, to: Date, cut: ItemCut, within: impl Into<Only>) -> StoreResult<Vec<BoughtSold>> {
        let within: Only = within.into();
        self.books_open()?;
        let sql = format!(
            "SELECT {FACTS}, SUM(x.bought), SUM(x.back), SUM(x.sold), SUM(x.ret),
                (SELECT COALESCE(SUM(b.qty), 0) FROM stock_balances b WHERE b.variant_id = v.id),
                (SELECT COALESCE(SUM(b.qty), 0) FROM stock_balances b JOIN variants vv ON vv.id = b.variant_id WHERE vv.product_id = p.id)
             FROM (
                SELECT l.variant_id AS vid, l.qty AS bought, 0 AS back, 0 AS sold, 0 AS ret
                FROM purchase_lines l JOIN purchase_bills b ON b.id = l.bill_id
                WHERE b.status = 'posted' AND b.bill_date BETWEEN ?1 AND ?2
                UNION ALL
                SELECT l.variant_id, 0, l.qty, 0, 0
                FROM purchase_return_lines l JOIN purchase_returns r ON r.id = l.return_id
                WHERE r.date BETWEEN ?1 AND ?2
                UNION ALL
                SELECT l.variant_id, 0, 0, l.qty, 0
                FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
                WHERE i.status = 'final' AND l.variant_id IS NOT NULL AND i.date BETWEEN ?1 AND ?2
                UNION ALL
                SELECT l.variant_id, 0, 0, 0, r.qty
                FROM sales_return_lines r JOIN sales_lines l ON l.id = r.invoice_line_id JOIN sales_returns sr ON sr.id = r.return_id
                WHERE l.variant_id IS NOT NULL AND sr.date BETWEEN ?1 AND ?2) x
             JOIN variants v ON v.id = x.vid JOIN products p ON p.id = v.product_id
             GROUP BY v.id ORDER BY v.id"
        );
        // Cuts by product, kept only by product details, count each item's whole stock once; the
        // others (or any kept by size, colour, or price range) count each size and
        // colour listed.
        let by_product = cut.by_product() && within.by_product();
        let mut st = self.conn().prepare(&sql)?;
        let mut counted: Vec<i64> = Vec::new();
        let mut rows: Vec<(Facts, BoughtSold)> = Vec::new();
        let mut q = st.query([fmt_date(from), fmt_date(to)])?;
        while let Some(r) = q.next()? {
            let f = facts(r)?;
            let on_hand = if !by_product {
                r.get(FACT_COLUMNS + 4)?
            } else if counted.contains(&f.pid) {
                0
            } else {
                counted.push(f.pid);
                r.get(FACT_COLUMNS + 5)?
            };
            let b = BoughtSold {
                metres: f.metres,
                bought: Qty(r.get(FACT_COLUMNS)?),
                sent_back: Qty(r.get(FACT_COLUMNS + 1)?),
                sold: Qty(r.get(FACT_COLUMNS + 2)?),
                returned: Qty(r.get(FACT_COLUMNS + 3)?),
                on_hand: Qty(on_hand),
                ..Default::default()
            };
            rows.push((f, b));
        }
        let mut out: Vec<BoughtSold> = roll_up(&rows, &cut, &within)
            .into_iter()
            .map(|g| BoughtSold { id: g.id, key: g.key, name: g.name, detail: g.detail, brand: g.brand, items: g.items, metres: g.metres, ..g.tally })
            .collect();
        out.sort_by(|a, b| match (a.sell_through_bps(), b.sell_through_bps()) {
            (Some(x), Some(y)) => x.cmp(&y).then(b.kept().cmp(&a.kept())),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => b.net_sold().cmp(&a.net_sold()),
        }
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.detail.cmp(&b.detail))
        .then(a.id.cmp(&b.id)));
        Ok(out)
    }

    /// Customer dues (or vendor dues when `vendors`) by age at the end of `as_of`, oldest
    /// first. Only bills, old dues, payments, and returns dated on or before that day count,
    /// so a past day's totals equal the dues accounts on that day (PRD §19.2 year end).
    pub fn dues_ageing(&self, vendors: bool, as_of: Date) -> StoreResult<Vec<AgeingRow>> {
        self.books_open()?;
        let c = self.conn();
        let (charges_sql, credits_sql, names_sql) = if vendors {
            (
                "SELECT vendor_id, bill_date, total FROM purchase_bills WHERE status = 'posted' AND bill_date <= ?1
                 UNION ALL SELECT party_id, date, amount FROM opening_balances WHERE party_type = 'vendor' AND date <= ?1
                 ORDER BY 2",
                "SELECT pid, SUM(a) FROM (
                    SELECT party_id AS pid, amount AS a FROM payments WHERE party_type = 'vendor' AND date <= ?1
                    UNION ALL SELECT vendor_id, total FROM purchase_returns WHERE settlement = 'reduce_payable' AND date <= ?1
                    UNION ALL SELECT vendor_id, amount FROM sale_funding_claims WHERE date <= ?1)
                 GROUP BY pid",
                "SELECT id, name, phone FROM vendors",
            )
        } else {
            (
                "SELECT customer_id, date, due FROM sales_invoices WHERE status = 'final' AND tailoring_book = 0 AND due > 0 AND customer_id IS NOT NULL AND date <= ?1
                 UNION ALL SELECT party_id, date, amount FROM opening_balances WHERE party_type = 'customer' AND date <= ?1
                 ORDER BY 2",
                "SELECT party_id, SUM(amount) FROM payments WHERE party_type = 'customer' AND doc_type = 'due_receipt' AND date <= ?1 GROUP BY party_id",
                "SELECT id, name, COALESCE(phone, '') FROM customers",
            )
        };
        let day = fmt_date(as_of);
        let mut credits: std::collections::HashMap<i64, i64> = c.prepare(credits_sql)?.query_map([&day], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        let names: std::collections::HashMap<i64, (String, String)> = c.prepare(names_sql)?.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?.collect::<Result<_, _>>()?;
        let charges: Vec<(i64, String, i64)> = c.prepare(charges_sql)?.query_map([&day], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
        let mut rows: std::collections::HashMap<i64, AgeingRow> = std::collections::HashMap::new();
        for (pid, date, amount) in charges {
            // Payments clear the oldest bills first.
            let credit = credits.entry(pid).or_insert(0);
            let used = (*credit).min(amount).max(0);
            *credit -= used;
            let left = amount - used;
            if left <= 0 {
                continue;
            }
            let days = crate::clock::parse_date(&date).map(|d| (as_of - d).whole_days()).unwrap_or(0).max(0);
            let row = rows.entry(pid).or_insert_with(|| {
                let (name, phone) = names.get(&pid).cloned().unwrap_or_default();
                AgeingRow { party_id: pid, name, phone, oldest: date.clone(), oldest_days: days, ..Default::default() }
            });
            row.total += Paise(left);
            row.buckets[age_bucket(days)] += Paise(left);
        }
        let mut out: Vec<AgeingRow> = rows.into_values().collect();
        out.sort_by(|a, b| b.oldest_days.cmp(&a.oldest_days).then(b.total.cmp(&a.total)).then(a.name.cmp(&b.name)));
        Ok(out)
    }

    /// Every journal dated in `[from, to]`, oldest first (PRD §19.2 day book).
    pub fn day_book(&self, from: Date, to: Date) -> StoreResult<Vec<DayBookEntry>> {
        self.books_open()?;
        let c = self.conn();
        let mut st = c.prepare(
            "SELECT j.id, j.date, j.doc_type, j.doc_id, j.narration, COALESCE(u.name, ''), COALESCE((SELECT SUM(debit) FROM journal_lines WHERE journal_id = j.id), 0)
             FROM journals j LEFT JOIN users u ON u.id = j.created_by
             WHERE j.book = 'shop' AND j.date BETWEEN ?1 AND ?2 ORDER BY j.date, j.id",
        )?;
        let mut out: Vec<DayBookEntry> = st
            .query_map([fmt_date(from), fmt_date(to)], |r| {
                Ok(DayBookEntry { id: r.get(0)?, date: r.get(1)?, doc_type: r.get(2)?, doc_id: r.get(3)?, narration: r.get(4)?, user: r.get(5)?, amount: Paise(r.get(6)?), lines: Vec::new() })
            })?
            .collect::<Result<_, _>>()?;
        let mut lines = c.prepare("SELECT a.name, l.debit, l.credit FROM journal_lines l JOIN accounts a ON a.code = l.account_code WHERE l.journal_id = ?1 ORDER BY l.credit > 0, l.id")?;
        for e in &mut out {
            e.lines = lines.query_map([e.id], |r| Ok((r.get(0)?, Paise(r.get(1)?), Paise(r.get(2)?))))?.collect::<Result<_, _>>()?;
        }
        Ok(out)
    }

    /// Money in and out of one cash or bank account in `[from, to]`, oldest first, with the
    /// balance before the period and after each line (PRD §19.2 cash book and bank book).
    pub fn cash_book(&self, account: &str, from: Date, to: Date) -> StoreResult<(Paise, Vec<BookLine>)> {
        self.books_open()?;
        let (opening, lines) = self.account_ledger(account, from, to)?;
        let out = lines
            .into_iter()
            .map(|l| {
                let net = l.debit - l.credit;
                BookLine { date: l.date, doc_type: l.doc_type, narration: l.narration, money_in: net.max(Paise::ZERO), money_out: (-net).max(Paise::ZERO), balance: l.balance }
            })
            .collect();
        Ok((opening, out))
    }

    /// Every entry to one account in `[from, to]`, oldest first, one line per journal, with
    /// the balance before the period and after each entry (debits less credits). Journals that
    /// net to nothing on this account are left out. The last balance equals the account balance
    /// as of `to`.
    pub fn account_ledger(&self, code: &str, from: Date, to: Date) -> StoreResult<(Paise, Vec<LedgerLine>)> {
        self.books_open()?;
        let (f, t) = (fmt_date(from), fmt_date(to));
        let c = self.conn();
        let opening: i64 = c.query_row(
            "SELECT COALESCE(SUM(l.debit) - SUM(l.credit), 0) FROM journal_lines l JOIN journals j ON j.id = l.journal_id WHERE l.book = 'shop' AND l.account_code = ?1 AND j.date < ?2",
            [code, &f],
            |r| r.get(0),
        )?;
        let mut st = c.prepare(
            "SELECT j.date, j.doc_type, j.doc_id,
                    COALESCE(CASE j.doc_type
                        WHEN 'sale' THEN (SELECT number FROM sales_invoices WHERE id = j.doc_id)
                        WHEN 'sale_cancel' THEN (SELECT number FROM sales_invoices WHERE id = j.doc_id)
                        WHEN 'sales_return' THEN (SELECT number FROM sales_returns WHERE id = j.doc_id)
                        WHEN 'purchase_bill' THEN (SELECT supplier_bill_no FROM purchase_bills WHERE id = j.doc_id)
                        WHEN 'purchase_return' THEN (SELECT number FROM purchase_returns WHERE id = j.doc_id)
                        WHEN 'stock_adjustment' THEN (SELECT number FROM stock_adjustments WHERE id = j.doc_id)
                        WHEN 'own_use' THEN (SELECT number FROM own_use_docs WHERE id = j.doc_id)
                        WHEN 'opening_voucher' THEN (SELECT number FROM opening_vouchers WHERE id = j.doc_id)
                        WHEN 'sale_funding' THEN (SELECT number FROM sale_funding_claims WHERE id = j.doc_id)
                    END, ''),
                    j.narration, COALESCE(u.name, ''), SUM(l.debit), SUM(l.credit)
             FROM journal_lines l JOIN journals j ON j.id = l.journal_id LEFT JOIN users u ON u.id = j.created_by
             WHERE l.book = 'shop' AND l.account_code = ?1 AND j.date BETWEEN ?2 AND ?3
             GROUP BY j.id HAVING SUM(l.debit) != SUM(l.credit) ORDER BY j.date, j.id",
        )?;
        let mut balance = opening;
        let rows = st.query_map(rusqlite::params![code, f, t], |r| {
            Ok(LedgerLine {
                date: r.get(0)?,
                doc_type: r.get(1)?,
                doc_id: r.get(2)?,
                number: r.get(3)?,
                narration: r.get(4)?,
                user: r.get(5)?,
                debit: Paise(r.get(6)?),
                credit: Paise(r.get(7)?),
                balance: Paise::ZERO,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            let mut l = row?;
            balance += l.debit.0 - l.credit.0;
            l.balance = Paise(balance);
            out.push(l);
        }
        Ok((Paise(opening), out))
    }

    /// Every account with a balance as of `as_of`, by code, with the balance in the debit or
    /// credit column. The two columns add up to the same total when the books balance.
    pub fn trial_balance(&self, as_of: Date) -> StoreResult<Vec<TrialLine>> {
        self.books_open()?;
        let mut st = self.conn().prepare(
            "SELECT a.code, a.name, a.kind, SUM(l.debit) - SUM(l.credit)
             FROM accounts a JOIN journal_lines l ON l.account_code = a.code JOIN journals j ON j.id = l.journal_id
             WHERE l.book = 'shop' AND j.date <= ?1
             GROUP BY a.code HAVING SUM(l.debit) != SUM(l.credit) ORDER BY a.code",
        )?;
        let rows = st.query_map([fmt_date(as_of)], |r| {
            let net: i64 = r.get(3)?;
            Ok(TrialLine {
                code: r.get(0)?,
                name: r.get(1)?,
                kind: AccountKind::parse(&r.get::<_, String>(2)?).unwrap_or(AccountKind::Asset),
                debit: Paise(net.max(0)),
                credit: Paise((-net).max(0)),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every stock movement of one item, oldest first, with a running balance. The last
    /// balance equals what is on hand.
    pub fn stock_history(&self, variant_id: i64) -> StoreResult<Vec<StockMove>> {
        let mut st = self.conn().prepare(
            "SELECT m.id, m.at, m.kind, m.doc_type, m.doc_id,
                    COALESCE(CASE m.doc_type
                        WHEN 'sale' THEN (SELECT number FROM sales_invoices WHERE id = m.doc_id)
                        WHEN 'sale_cancel' THEN (SELECT number FROM sales_invoices WHERE id = m.doc_id)
                        WHEN 'sales_return' THEN (SELECT number FROM sales_returns WHERE id = m.doc_id)
                        WHEN 'purchase_bill' THEN (SELECT supplier_bill_no FROM purchase_bills WHERE id = m.doc_id)
                        WHEN 'purchase_return' THEN (SELECT number FROM purchase_returns WHERE id = m.doc_id)
                        WHEN 'stock_adjustment' THEN (SELECT number FROM stock_adjustments WHERE id = m.doc_id)
                        WHEN 'own_use' THEN (SELECT number FROM own_use_docs WHERE id = m.doc_id)
                    END, ''),
                    COALESCE(CASE m.doc_type
                        WHEN 'sale' THEN (SELECT customer_name FROM sales_invoices WHERE id = m.doc_id)
                        WHEN 'sale_cancel' THEN (SELECT customer_name FROM sales_invoices WHERE id = m.doc_id)
                        WHEN 'purchase_bill' THEN (SELECT v.name FROM purchase_bills b JOIN vendors v ON v.id = b.vendor_id WHERE b.id = m.doc_id)
                        WHEN 'purchase_return' THEN (SELECT v.name FROM purchase_returns r JOIN vendors v ON v.id = r.vendor_id WHERE r.id = m.doc_id)
                    END, ''),
                    m.qty, m.value, SUM(m.qty) OVER (ORDER BY m.id), COALESCE(u.name, ''), m.reason
             FROM stock_movements m LEFT JOIN users u ON u.id = m.user_id
             WHERE m.variant_id = ?1 ORDER BY m.id",
        )?;
        let rows = st.query_map([variant_id], |r| {
            Ok(StockMove {
                id: r.get(0)?,
                at: r.get(1)?,
                kind: r.get(2)?,
                doc_type: r.get(3)?,
                doc_id: r.get(4)?,
                doc_number: r.get(5)?,
                party: r.get(6)?,
                qty: Qty(r.get(7)?),
                value: Paise(r.get(8)?),
                balance: Qty(r.get(9)?),
                user: r.get(10)?,
                reason: r.get(11)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Discount Watch for finalized bills in `[from, to]`, grouped and sorted by discount
    /// given. By a product detail (PRD §19.5), only the items in every group
    /// of `within`; stitching and other services are a line of their own.
    pub fn discount_watch(&self, from: Date, to: Date, group: DiscountGroup, within: impl Into<Only>) -> StoreResult<Vec<DiscountRow>> {
        let within: Only = within.into();
        self.books_open()?;
        let label = match group {
            DiscountGroup::Reason => {
                "CASE WHEN l.line_discount + l.bill_share = 0 THEN 'No discount'
                      WHEN i.discount_reason = '' THEN 'No reason given' ELSE i.discount_reason END"
            }
            DiscountGroup::Cashier => "COALESCE(u.name, 'Unknown')",
            DiscountGroup::Cut(cut) => return self.discount_watch_cut(from, to, cut, within),
        };
        let sql = format!(
            "SELECT {label} AS g, COUNT(DISTINCT i.id), SUM(l.gross), SUM(l.line_discount + l.bill_share), SUM(l.taxable), SUM(l.cost)
             FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
             LEFT JOIN users u ON u.id = i.cashier_id
             WHERE i.status = 'final' AND i.tailoring_order_id IS NULL AND i.date BETWEEN ?1 AND ?2
             GROUP BY g ORDER BY SUM(l.line_discount + l.bill_share) DESC, g"
        );
        let mut st = self.conn().prepare(&sql)?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| {
            Ok(DiscountRow { label: r.get(0)?, bills: r.get(1)?, gross: Paise(r.get(2)?), discount: Paise(r.get(3)?), taxable: Paise(r.get(4)?), cost: Paise(r.get(5)?), ..Default::default() })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Discount Watch by a product detail: each bill line with its item's details, added up
    /// by [`roll_up`].
    fn discount_watch_cut(&self, from: Date, to: Date, cut: ItemCut, within: impl Into<Only>) -> StoreResult<Vec<DiscountRow>> {
        let within: Only = within.into();
        let rows = self.discount_lines(from, to)?;
        Ok(discount_rows(&rows, &cut, &within))
    }

    /// Discount Watch's Highest discounts (the user, 2026-12-03: "which brand, item, sub
    /// item, model, size was highest discounted"): for each of `cuts`, every group, biggest
    /// discount first, from one read of the bill lines.
    pub fn discount_tops(&self, from: Date, to: Date, cuts: &[ItemCut], within: impl Into<Only>) -> StoreResult<Vec<(ItemCut, Vec<DiscountRow>)>> {
        let within: Only = within.into();
        let rows = self.discount_lines(from, to)?;
        Ok(cuts.iter().map(|cut| (cut.clone(), discount_rows(&rows, cut, &within))).collect())
    }

    /// Each line of a finalized bill in `[from, to]` with its item's details, as Discount
    /// Watch adds them up.
    fn discount_lines(&self, from: Date, to: Date) -> StoreResult<Vec<(Facts, DiscountSums)>> {
        self.books_open()?;
        let sql = format!(
            "SELECT {FACTS}, l.invoice_id, l.qty, l.gross, l.line_discount + l.bill_share, l.taxable, l.cost
             FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
             LEFT JOIN variants v ON v.id = l.variant_id LEFT JOIN products p ON p.id = v.product_id
             WHERE i.status = 'final' AND i.tailoring_order_id IS NULL AND i.date BETWEEN ?1 AND ?2"
        );
        let mut st = self.conn().prepare(&sql)?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| {
            Ok((
                facts(r)?,
                DiscountSums {
                    bills: std::iter::once(r.get(FACT_COLUMNS)?).collect(),
                    qty: Qty(r.get(FACT_COLUMNS + 1)?),
                    gross: Paise(r.get(FACT_COLUMNS + 2)?),
                    discount: Paise(r.get(FACT_COLUMNS + 3)?),
                    taxable: Paise(r.get(FACT_COLUMNS + 4)?),
                    cost: Paise(r.get(FACT_COLUMNS + 5)?),
                },
            ))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Discount Watch's headline figures for `[from, to]`, only the items in every group of
    /// `within` (the user, 2026-12-03: "overall discount figures based on the filters"):
    /// bills and the bills with a discount, each counted once, and where the discount came
    /// from. Cancelled bills are left out; returns are not discounts.
    pub fn discount_figures(&self, from: Date, to: Date, within: impl Into<Only>) -> StoreResult<DiscountFigures> {
        let within: Only = within.into();
        self.books_open()?;
        let sql = format!(
            "SELECT {FACTS}, l.invoice_id, l.gross, l.line_discount + l.bill_share, l.campaign_discount, l.price_list_discount, l.taxable, l.cost
             FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
             LEFT JOIN variants v ON v.id = l.variant_id LEFT JOIN products p ON p.id = v.product_id
             WHERE i.status = 'final' AND i.tailoring_order_id IS NULL AND i.date BETWEEN ?1 AND ?2"
        );
        let mut st = self.conn().prepare(&sql)?;
        let lines = st.query_map([fmt_date(from), fmt_date(to)], |r| {
            Ok((facts(r)?, r.get::<_, i64>(FACT_COLUMNS)?, [0, 1, 2, 3, 4, 5].map(|i| r.get::<_, i64>(FACT_COLUMNS + 1 + i).unwrap_or(0))))
        })?;
        let mut out = DiscountFigures::default();
        let (mut bills, mut discounted) = (std::collections::BTreeSet::new(), std::collections::BTreeSet::new());
        for line in lines {
            let (f, bill, [gross, discount, sale, list, taxable, cost]) = line?;
            if !within.keeps(&f) {
                continue;
            }
            bills.insert(bill);
            if discount > 0 {
                discounted.insert(bill);
            }
            // The sale's and the price list's parts are inside the line's discount; what is
            // left was typed at the counter. Each part is held to what is there, so the three
            // always add up to the discount.
            let sale = sale.clamp(0, discount.max(0));
            let list = list.clamp(0, (discount - sale).max(0));
            out.gross += Paise(gross);
            out.discount += Paise(discount);
            out.sale += Paise(sale);
            out.price_list += Paise(list);
            out.counter += Paise(discount - sale - list);
            out.taxable += Paise(taxable);
            out.cost += Paise(cost);
        }
        out.bills = bills.len() as i64;
        out.discounted_bills = discounted.len() as i64;
        Ok(out)
    }

    /// Whole-period totals for Discount Watch (bills counted once).
    pub fn discount_totals(&self, from: Date, to: Date) -> StoreResult<DiscountRow> {
        self.books_open()?;
        Ok(self.conn().query_row(
            "SELECT COUNT(DISTINCT i.id), COALESCE(SUM(l.gross), 0), COALESCE(SUM(l.line_discount + l.bill_share), 0), COALESCE(SUM(l.taxable), 0), COALESCE(SUM(l.cost), 0)
             FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
             WHERE i.status = 'final' AND i.tailoring_order_id IS NULL AND i.date BETWEEN ?1 AND ?2",
            [fmt_date(from), fmt_date(to)],
            |r| Ok(DiscountRow { label: "All bills".into(), bills: r.get(0)?, gross: Paise(r.get(1)?), discount: Paise(r.get(2)?), taxable: Paise(r.get(3)?), cost: Paise(r.get(4)?), ..Default::default() }),
        )?)
    }

    /// Non-zero account totals by kind for journals dated in `[from, to]`, in normal direction.
    fn statement_lines(&self, kind: AccountKind, from: &str, to: &str) -> StoreResult<Vec<StatementLine>> {
        let sign = if kind.debit_normal() { 1 } else { -1 };
        let mut st = self.conn().prepare(
            "SELECT a.code, a.name, SUM(l.debit) - SUM(l.credit)
             FROM journal_lines l JOIN journals j ON j.id = l.journal_id JOIN accounts a ON a.code = l.account_code
             WHERE l.book = 'shop' AND a.kind = ?1 AND j.date BETWEEN ?2 AND ?3
             GROUP BY a.code HAVING SUM(l.debit) != SUM(l.credit) ORDER BY a.code",
        )?;
        let rows = st.query_map(rusqlite::params![kind.as_str(), from, to], |r| Ok(StatementLine { code: r.get(0)?, name: r.get(1)?, amount: Paise(sign * r.get::<_, i64>(2)?) }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn profit_and_loss(&self, from: Date, to: Date) -> StoreResult<ProfitLoss> {
        self.books_open()?;
        self.profit_and_loss_between(&fmt_date(from), &fmt_date(to))
    }

    fn profit_and_loss_between(&self, f: &str, t: &str) -> StoreResult<ProfitLoss> {
        let income = self.statement_lines(AccountKind::Income, f, t)?;
        let expenses = self.statement_lines(AccountKind::Expense, f, t)?;
        let total_income: Paise = income.iter().map(|l| l.amount).sum();
        let total_expenses: Paise = expenses.iter().map(|l| l.amount).sum();
        Ok(ProfitLoss { income, expenses, total_income, total_expenses, profit: total_income - total_expenses })
    }

    pub fn balance_sheet(&self, as_of: Date) -> StoreResult<BalanceSheet> {
        self.books_open()?;
        let t = fmt_date(as_of);
        let f = "0000-01-01";
        let assets = self.statement_lines(AccountKind::Asset, f, &t)?;
        let liabilities = self.statement_lines(AccountKind::Liability, f, &t)?;
        let equity = self.statement_lines(AccountKind::Equity, f, &t)?;
        let profit_to_date = self.profit_and_loss_between(f, &t)?.profit;
        let total_assets: Paise = assets.iter().map(|l| l.amount).sum();
        let total_liabilities: Paise = liabilities.iter().map(|l| l.amount).sum();
        let total_equity: Paise = equity.iter().map(|l| l.amount).sum::<Paise>() + profit_to_date;
        Ok(BalanceSheet { assets, liabilities, equity, profit_to_date, total_assets, total_liabilities, total_equity })
    }

    pub fn day_summary(&self, day: Date) -> StoreResult<DaySummary> {
        self.books_open()?;
        self.day_summary_any(day)
    }

    /// The day's figures for the shell's counts too (tailoring due, drafts), in any session;
    /// screens show an employee only the counts.
    fn day_summary_any(&self, day: Date) -> StoreResult<DaySummary> {
        let d = fmt_date(day);
        let c = self.conn();
        let one = |sql: &str| -> StoreResult<i64> { Ok(c.query_row(sql, [&d], |r| r.get::<_, Option<i64>>(0))?.unwrap_or(0)) };
        let mode = |m: &str| -> StoreResult<Paise> {
            // Takings: money received, less money handed back to customers (returns,
            // cancelled bills, unused exchange credit), so it matches the drawer. Returns set
            // against dues are left out because no money changed hands.
            Ok(Paise(c.query_row(
                &format!(
                    "SELECT COALESCE(SUM(CASE WHEN p.direction = 'in' AND NOT {SET_AGAINST_DUES} THEN p.amount
                                              WHEN p.doc_type IN ('sales_return', 'sale_cancel', 'exchange_refund') THEN -p.amount
                                              ELSE 0 END), 0)
                     FROM payments p WHERE p.date = ?1 AND p.mode = ?2 AND NOT {TAILORING_PAYMENT}"
                ),
                [&d, m],
                |r| r.get(0),
            )?))
        };
        Ok(DaySummary {
            bills: one("SELECT COUNT(*) FROM sales_invoices WHERE date = ?1 AND status = 'final' AND tailoring_order_id IS NULL")?,
            sales_total: Paise(one("SELECT SUM(total) FROM sales_invoices WHERE date = ?1 AND status = 'final' AND tailoring_order_id IS NULL")?),
            cash: mode("cash")?,
            upi: mode("upi")?,
            card: mode("card")?,
            bank: mode("bank")?,
            due_created: Paise(one("SELECT SUM(due) FROM sales_invoices WHERE date = ?1 AND status = 'final' AND tailoring_order_id IS NULL")?),
            due_collected: Paise(one(&format!("SELECT SUM(p.amount) FROM payments p WHERE p.date = ?1 AND p.doc_type = 'due_receipt' AND NOT {SET_AGAINST_DUES}"))?),
            discount: Paise(one("SELECT SUM(discount) FROM sales_invoices WHERE date = ?1 AND status = 'final' AND tailoring_order_id IS NULL")?),
            tailoring_due_today: one("SELECT COUNT(*) FROM tailoring_orders WHERE due_on = ?1 AND status NOT IN ('delivered', 'cancelled', 'ready')")?,
            tailoring_ready_today: one("SELECT COUNT(*) FROM tailoring_orders WHERE due_on = ?1 AND status = 'ready'")?,
            tailoring_overdue: one("SELECT COUNT(*) FROM tailoring_orders WHERE due_on < ?1 AND status NOT IN ('delivered', 'cancelled', 'ready')")?,
            tailoring_ready: one("SELECT COUNT(*) FROM tailoring_orders WHERE status = 'ready' AND ?1 = ?1")?,
            low_stock: one(
                "SELECT COUNT(*) FROM variants v JOIN products p ON p.id = v.product_id LEFT JOIN stock_balances s ON s.variant_id = v.id
                 WHERE v.active = 1 AND p.reorder_level > 0 AND COALESCE(s.qty, 0) > 0 AND COALESCE(s.qty, 0) <= p.reorder_level * 1000 AND ?1 = ?1",
            )?,
            negative_stock: one("SELECT COUNT(*) FROM stock_balances WHERE qty < 0 AND ?1 = ?1")?,
            purchase_drafts: one("SELECT COUNT(*) FROM purchase_bills WHERE status = 'draft' AND ?1 = ?1")?,
            customer_dues: self.account_balance(retail_domain::accounting::acct::RECEIVABLES)?,
            vendor_dues: -self.account_balance(retail_domain::accounting::acct::PAYABLES)?,
            returns_total: Paise(one("SELECT SUM(r.total) FROM sales_returns r JOIN sales_invoices i ON i.id = r.invoice_id WHERE r.date = ?1 AND i.tailoring_order_id IS NULL")?),
            bills_returned_in_full: -one(&format!("SELECT SUM(x.bill) FROM ({}) x WHERE x.bill < 0 AND ?1 = ?1", app_bills().replace("?2", "?1")))?,
        })
    }

    pub fn today_summary(&self) -> StoreResult<DaySummary> {
        self.day_summary_any(today())
    }

    /// What the menu's badges count: stitching orders due today, late, or ready to hand over,
    /// and vendor bill drafts. Asked on every page change, so without the rest of the day's
    /// summary (2026-11-28: it worked out all of it, reading every size's stock twice).
    pub fn attention_counts(&self) -> StoreResult<(i64, i64)> {
        let c = self.conn();
        let tailoring = c.query_row(
            "SELECT COUNT(*) FROM tailoring_orders WHERE status = 'ready' OR (due_on <= ?1 AND status NOT IN ('delivered', 'cancelled', 'ready'))",
            [fmt_date(today())],
            |r| r.get(0),
        )?;
        let drafts = c.query_row("SELECT COUNT(*) FROM purchase_bills WHERE status = 'draft'", [], |r| r.get(0))?;
        Ok((tailoring, drafts))
    }

    /// Debit-minus-credit balance of one account.
    pub fn account_balance(&self, code: &str) -> StoreResult<Paise> {
        Ok(Paise(self.conn().query_row(
            "SELECT COALESCE(SUM(debit) - SUM(credit), 0) FROM journal_lines WHERE book = 'shop' AND account_code = ?1",
            [code],
            |r| r.get(0),
        )?))
    }

    pub fn account_balances(&self) -> StoreResult<Vec<AccountBalance>> {
        self.books_open()?;
        let mut st = self.conn().prepare(
            "SELECT a.code, a.name, a.kind, COALESCE(SUM(l.debit) - SUM(l.credit), 0)
             FROM accounts a LEFT JOIN journal_lines l ON l.account_code = a.code AND l.book = 'shop'
             GROUP BY a.code ORDER BY a.code",
        )?;
        let rows = st.query_map([], |r| {
            Ok(AccountBalance {
                code: r.get(0)?,
                name: r.get(1)?,
                kind: AccountKind::parse(&r.get::<_, String>(2)?).unwrap_or(AccountKind::Asset),
                balance: Paise(r.get(3)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn stock_report(&self, search: &str, only_low: bool) -> StoreResult<Vec<StockRow>> {
        let like = format!("%{}%", search.trim().to_lowercase());
        let mut st = self.conn().prepare(
            "SELECT v.id, p.name, v.size, v.color, v.sku, COALESCE(s.qty, 0), COALESCE(s.value, 0), v.price, p.reorder_level, TRIM(p.brand)
             FROM variants v JOIN products p ON p.id = v.product_id LEFT JOIN stock_balances s ON s.variant_id = v.id
             WHERE v.active = 1 AND lower(p.name || ' ' || v.sku || ' ' || v.color || ' ' || v.size) LIKE ?1
               AND (?2 = 0 OR COALESCE(s.qty, 0) <= p.reorder_level * 1000)
             ORDER BY p.name, v.size, v.color LIMIT 2000",
        )?;
        let rows = st.query_map(rusqlite::params![like, only_low], |r| {
            Ok(StockRow {
                variant_id: r.get(0)?,
                name: r.get(1)?,
                size: r.get(2)?,
                color: r.get(3)?,
                sku: r.get(4)?,
                on_hand: Qty(r.get(5)?),
                value: Paise(r.get(6)?),
                price: Paise(r.get(7)?),
                reorder_level: r.get(8)?,
                brand: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Stock on hand now (PRD §19.5): every size and colour still on sale, cut by `cut`, only
    /// the items in every group of `within`, and only sizes and
    /// colours at or below their item's reorder level when `only_low`. Items by name, groups
    /// biggest value at cost first.
    pub fn stock_on_hand(&self, cut: ItemCut, within: impl Into<Only>, only_low: bool) -> StoreResult<Vec<StockLine>> {
        let within: Only = within.into();
        self.books_open()?;
        let sql = format!(
            "SELECT {FACTS}, COALESCE(s.qty, 0), COALESCE(s.value, 0)
             FROM variants v JOIN products p ON p.id = v.product_id LEFT JOIN stock_balances s ON s.variant_id = v.id
             WHERE v.active = 1 AND (?1 = 0 OR COALESCE(s.qty, 0) <= p.reorder_level * 1000)"
        );
        let mut st = self.conn().prepare(&sql)?;
        let rows = st.query_map([only_low], |r| {
            let f = facts(r)?;
            let sums = StockSums::new(&f, Qty(r.get(FACT_COLUMNS)?), Paise(r.get(FACT_COLUMNS + 1)?));
            Ok((f, sums))
        })?;
        let rows: Vec<(Facts, StockSums)> = rows.collect::<Result<_, _>>()?;
        let mut out: Vec<StockLine> = roll_up(&rows, &cut, &within).into_iter().map(|g| stock_line(g, &cut)).collect();
        sort_stock(&mut out, cut.is_group());
        Ok(out)
    }

    /// Output GST by rate for finalized bills between two dates (inclusive), less credit
    /// notes (sales returns) dated in the same period.
    pub fn gst_summary(&self, from: Date, to: Date) -> StoreResult<Vec<GstRow>> {
        self.books_open()?;
        let mut st = self.conn().prepare(
            "SELECT rate_bps, SUM(taxable), SUM(cgst), SUM(sgst), SUM(igst) FROM (
                SELECT l.rate_bps, l.taxable, l.cgst, l.sgst, l.igst
                FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
                WHERE i.status = 'final' AND i.tailoring_book = 0 AND i.date BETWEEN ?1 AND ?2
                UNION ALL
                SELECT l.rate_bps, -r.taxable, -r.cgst, -r.sgst, -r.igst
                FROM sales_return_lines r JOIN sales_lines l ON l.id = r.invoice_line_id JOIN sales_returns sr ON sr.id = r.return_id
                WHERE sr.date BETWEEN ?1 AND ?2)
             GROUP BY rate_bps ORDER BY rate_bps",
        )?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| {
            Ok(GstRow { rate_bps: r.get(0)?, taxable: Paise(r.get(1)?), cgst: Paise(r.get(2)?), sgst: Paise(r.get(3)?), igst: Paise(r.get(4)?) })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Finalized sales per day between two dates, newest first: this app's bills, as in the
    /// books.
    pub fn sales_by_day(&self, from: Date, to: Date) -> StoreResult<Vec<DaySales>> {
        self.books_open()?;
        self.days(from, to, false)
    }

    /// [`Store::sales_by_day`] with the old program's bills on those days (switch-over module
    /// §4), for Reports → Sales.
    pub fn sales_by_day_with_old(&self, from: Date, to: Date) -> StoreResult<Vec<DaySales>> {
        self.books_open()?;
        self.days(from, to, true)
    }

    fn days(&self, from: Date, to: Date, old: bool) -> StoreResult<Vec<DaySales>> {
        let mut st = self.conn().prepare(&format!(
            "SELECT x.date, SUM(x.bill), SUM(x.discount), SUM(x.tax), SUM(x.total), SUM(x.taxable), SUM(x.cost), SUM(x.old), SUM(x.old * x.taxable),
                    SUM(CASE WHEN x.bill < 0 THEN 1 ELSE 0 END)
             FROM ({}) x GROUP BY x.date ORDER BY x.date DESC",
            bill_rows(old)
        ))?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| {
            Ok(DaySales {
                date: r.get(0)?,
                bills: r.get(1)?,
                discount: Paise(r.get(2)?),
                tax: Paise(r.get(3)?),
                total: Paise(r.get(4)?),
                taxable: Paise(r.get(5)?),
                cost: Paise(r.get(6)?),
                old_bills: r.get(7)?,
                old_taxable: Paise(r.get(8)?),
                bills_back: r.get(9)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Finalized sales per calendar month between two dates, oldest first; months with no
    /// bills are left out. Each month is the sum of [`Store::sales_by_day`] over its days in
    /// the range: cancelled bills are left out and customer returns are taken off.
    pub fn sales_by_month(&self, from: Date, to: Date) -> StoreResult<Vec<MonthSales>> {
        self.books_open()?;
        self.months(from, to, false)
    }

    /// [`Store::sales_by_month`] with the old program's bills (switch-over module §4), the sum
    /// of [`Store::sales_by_day_with_old`] over each month's days.
    pub fn sales_by_month_with_old(&self, from: Date, to: Date) -> StoreResult<Vec<MonthSales>> {
        self.books_open()?;
        self.months(from, to, true)
    }

    fn months(&self, from: Date, to: Date, old: bool) -> StoreResult<Vec<MonthSales>> {
        let mut st = self.conn().prepare(&format!(
            "SELECT CAST(substr(x.date, 1, 4) AS INTEGER), CAST(substr(x.date, 6, 2) AS INTEGER), SUM(x.bill), SUM(x.discount),
                    SUM(x.tax), SUM(x.total), SUM(x.taxable), SUM(x.cost), SUM(x.old), SUM(x.old * x.taxable)
             FROM ({}) x
             GROUP BY substr(x.date, 1, 7) ORDER BY substr(x.date, 1, 7)",
            bill_rows(old)
        ))?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| {
            Ok(MonthSales {
                year: r.get(0)?,
                month: r.get(1)?,
                bills: r.get(2)?,
                discount: Paise(r.get(3)?),
                tax: Paise(r.get(4)?),
                total: Paise(r.get(5)?),
                taxable: Paise(r.get(6)?),
                cost: Paise(r.get(7)?),
                old_bills: r.get(8)?,
                old_taxable: Paise(r.get(9)?),
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// HSN-wise summary of sales less returns for the GST return (GSTR-1 table 12 style):
    /// (hsn, rate, qty, taxable, cgst, sgst, igst).
    pub fn hsn_summary(&self, from: Date, to: Date) -> StoreResult<Vec<HsnRow>> {
        self.books_open()?;
        let mut st = self.conn().prepare(
            "SELECT hsn, rate_bps, SUM(qty), SUM(taxable), SUM(cgst), SUM(sgst), SUM(igst) FROM (
                SELECT l.hsn, l.rate_bps, l.qty, l.taxable, l.cgst, l.sgst, l.igst
                FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
                WHERE i.status = 'final' AND i.tailoring_book = 0 AND i.date BETWEEN ?1 AND ?2
                UNION ALL
                SELECT l.hsn, l.rate_bps, -r.qty, -r.taxable, -r.cgst, -r.sgst, -r.igst
                FROM sales_return_lines r JOIN sales_lines l ON l.id = r.invoice_line_id JOIN sales_returns sr ON sr.id = r.return_id
                WHERE sr.date BETWEEN ?1 AND ?2)
             GROUP BY hsn, rate_bps ORDER BY hsn, rate_bps",
        )?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| {
            Ok(HsnRow { hsn: r.get(0)?, rate_bps: r.get(1)?, qty: Qty(r.get(2)?), taxable: Paise(r.get(3)?), cgst: Paise(r.get(4)?), sgst: Paise(r.get(5)?), igst: Paise(r.get(6)?) })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Bills and credit notes issued in a period, per numbering series, with how many
    /// bills were cancelled (the accountant needs this for GSTR-1 table 13).
    pub fn documents_issued(&self, from: Date, to: Date) -> StoreResult<Vec<DocSeries>> {
        self.books_open()?;
        let (f, t) = (fmt_date(from), fmt_date(to));
        let mut out = Vec::new();
        let mut st = self.conn().prepare(
            // The shop's bills only: stitching bills belong to the tailoring business, with no
            // GST (Tailoring module §9).
            "SELECT (SELECT number FROM sales_invoices WHERE fy = s.fy AND tailoring_book = 0 AND date BETWEEN ?1 AND ?2 ORDER BY id LIMIT 1),
                    (SELECT number FROM sales_invoices WHERE fy = s.fy AND tailoring_book = 0 AND date BETWEEN ?1 AND ?2 ORDER BY id DESC LIMIT 1),
                    COUNT(*), SUM(status = 'cancelled')
             FROM sales_invoices s WHERE tailoring_book = 0 AND date BETWEEN ?1 AND ?2 GROUP BY fy ORDER BY fy",
        )?;
        for row in st.query_map([&f, &t], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)))? {
            let (first, last, issued, cancelled) = row?;
            out.push(DocSeries { kind: "Bills", first, last, issued, cancelled });
        }
        let notes: (Option<String>, Option<String>, i64) = self.conn().query_row(
            "SELECT (SELECT number FROM sales_returns WHERE date BETWEEN ?1 AND ?2 ORDER BY id LIMIT 1),
                    (SELECT number FROM sales_returns WHERE date BETWEEN ?1 AND ?2 ORDER BY id DESC LIMIT 1),
                    (SELECT COUNT(*) FROM sales_returns WHERE date BETWEEN ?1 AND ?2)",
            [&f, &t],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        if let (Some(first), Some(last), issued) = notes {
            out.push(DocSeries { kind: "Credit notes", first, last, issued, cancelled: 0 });
        }
        Ok(out)
    }

    /// Bills to GST-registered customers (B2B) in a period: (number, date, gstin, name, taxable, tax, total).
    pub fn b2b_bills(&self, from: Date, to: Date) -> StoreResult<Vec<(String, String, String, String, Paise, Paise, Paise)>> {
        let mut st = self.conn().prepare(
            "SELECT number, date, customer_gstin, customer_name, taxable, cgst + sgst + igst, total FROM sales_invoices
             WHERE status = 'final' AND tailoring_book = 0 AND customer_gstin != '' AND date BETWEEN ?1 AND ?2 ORDER BY date, id",
        )?;
        let rows = st.query_map([fmt_date(from), fmt_date(to)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, Paise(r.get(4)?), Paise(r.get(5)?), Paise(r.get(6)?))))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Recent audit events with who did them: (when, who, action, detail).
    pub fn activity(&self, limit: i64) -> StoreResult<Vec<(String, String, String, String)>> {
        self.books_open()?;
        let mut st = self.conn().prepare(
            "SELECT a.at, COALESCE(u.name, ''), a.action, a.detail FROM audit_events a LEFT JOIN users u ON u.id = a.user_id ORDER BY a.id DESC LIMIT ?1",
        )?;
        let rows = st.query_map([limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Input GST on posted vendor bills dated between two dates, less debit notes.
    pub fn purchase_gst(&self, from: Date, to: Date) -> StoreResult<(Paise, Paise)> {
        self.books_open()?;
        let (taxable, tax): (i64, i64) = self.conn().query_row(
            "SELECT COALESCE((SELECT SUM(taxable) FROM purchase_bills WHERE status = 'posted' AND bill_date BETWEEN ?1 AND ?2), 0)
                  - COALESCE((SELECT SUM(taxable) FROM purchase_returns WHERE date BETWEEN ?1 AND ?2), 0),
                    COALESCE((SELECT SUM(cgst + sgst + igst) FROM purchase_bills WHERE status = 'posted' AND bill_date BETWEEN ?1 AND ?2), 0)
                  - COALESCE((SELECT SUM(cgst + sgst + igst) FROM purchase_returns WHERE date BETWEEN ?1 AND ?2), 0)",
            [fmt_date(from), fmt_date(to)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((Paise(taxable), Paise(tax)))
    }

    /// Stock on hand and its value at cost at the end of `as_of`, by section: the year-end
    /// stock statement. See [`Store::stock_valuation_by`].
    pub fn stock_valuation(&self, as_of: Date) -> StoreResult<StockValuation> {
        self.books_open()?;
        self.stock_valuation_by(as_of, ItemCut::Section, None)
    }

    /// Stock on hand and its value at cost at the end of `as_of`, rebuilt from the stock
    /// movements (PRD §10.1, §19.2), cut by `cut` (PRD §19.5), only the items in every group
    /// of `within`. A movement counts on the date of its
    /// document's journal (a vendor bill on its bill date, even when it was entered later), so
    /// the total always equals the Inventory account on that day. Movements without a journal
    /// (nothing of value moved) count on the day they were recorded. Items with nothing on
    /// hand and no value left are not listed.
    pub fn stock_valuation_by(&self, as_of: Date, cut: ItemCut, within: impl Into<Only>) -> StoreResult<StockValuation> {
        let within: Only = within.into();
        self.books_open()?;
        let d = fmt_date(as_of);
        let c = self.conn();
        let sql = format!(
            "SELECT {FACTS}, x.q, x.val
             FROM (SELECT m.variant_id AS vid, SUM(m.qty) AS q, SUM(m.value) AS val FROM stock_movements m
                   WHERE COALESCE((SELECT MIN(j.date) FROM journals j WHERE j.doc_type = m.doc_type AND j.doc_id = m.doc_id), substr(m.at, 1, 10)) <= ?1
                   GROUP BY m.variant_id HAVING SUM(m.qty) <> 0 OR SUM(m.value) <> 0) x
             JOIN variants v ON v.id = x.vid JOIN products p ON p.id = v.product_id"
        );
        let mut st = c.prepare(&sql)?;
        let all: Vec<(Facts, StockSums)> = st
            .query_map([&d], |r| {
                let f = facts(r)?;
                let sums = StockSums::new(&f, Qty(r.get(FACT_COLUMNS)?), Paise(r.get(FACT_COLUMNS + 1)?));
                Ok((f, sums))
            })?
            .collect::<Result<_, _>>()?;
        // The statement's headings: the cut's groups, or those of the last group kept, biggest
        // value first.
        let heading = within.last_cut().cloned().unwrap_or_else(|| cut.clone());
        let mut groups: Vec<StockLine> = if heading.is_group() { roll_up(&all, &heading, &within).into_iter().map(|g| stock_line(g, &heading)).collect() } else { Vec::new() };
        sort_stock(&mut groups, true);
        let place = |f: &Facts| -> (usize, String) {
            if !heading.is_group() {
                return (0, String::new());
            }
            let key = f.group(&heading).0;
            groups.iter().position(|g| g.key == key).map(|i| (i, groups[i].name.clone())).unwrap_or_default()
        };
        let mut rows: Vec<(usize, ValuationRow)> = all
            .iter()
            .filter(|(f, _)| within.keeps(f))
            .map(|(f, sums)| {
                let (at, group) = place(f);
                (at, ValuationRow { variant_id: f.vid, product_id: f.pid, name: f.name.clone(), brand: f.brand.trim().to_string(), size: f.size.clone(), color: f.colour.clone(), sku: f.sku.clone(), group, metres: f.metres, qty: sums.qty, value: sums.value })
            })
            .collect();
        rows.sort_by(|(a, x), (b, y)| a.cmp(b).then(x.name.to_lowercase().cmp(&y.name.to_lowercase())).then(x.variant_id.cmp(&y.variant_id)));
        let mut lines: Vec<StockLine> = roll_up(&all, &cut, &within).into_iter().map(|g| stock_line(g, &cut)).collect();
        sort_stock(&mut lines, cut.is_group());
        let balance = |code: &str| -> StoreResult<Paise> {
            Ok(Paise(c.query_row(
                "SELECT COALESCE(SUM(l.debit) - SUM(l.credit), 0) FROM journal_lines l JOIN journals j ON j.id = l.journal_id WHERE l.book = 'shop' AND l.account_code = ?1 AND j.date <= ?2",
                [code, d.as_str()],
                |r| r.get(0),
            )?))
        };
        let total = all.iter().map(|(_, s)| s.value).sum();
        Ok(StockValuation {
            rows: rows.into_iter().map(|(_, r)| r).collect(),
            lines,
            total,
            books: balance(retail_domain::accounting::acct::INVENTORY)?,
            held: balance(retail_domain::accounting::acct::STOCK_HELD)?,
        })
    }

    /// Each size and colour on hand with no sale in the last `days` days. See
    /// [`Store::slow_stock_by`].
    pub fn slow_stock(&self, today: Date, days: i64) -> StoreResult<Vec<SlowItem>> {
        self.slow_stock_by(today, days, ItemCut::Variant, None)
    }

    /// Items on hand with no sale in the last `days` days (counting `today`), leaving out
    /// items that first came in fewer than `days` days ago, so new arrivals are not called
    /// slow. Each size and colour is judged on its own, then cut by `cut` (PRD §19.5), only
    /// the items in every group of `within`. Biggest value at
    /// cost first. Cancelled bills are not sales; a bill that was later returned still is.
    /// Vendor bills count from their bill date, opening stock from the day it was entered.
    pub fn slow_stock_by(&self, today: Date, days: i64, cut: ItemCut, within: impl Into<Only>) -> StoreResult<Vec<SlowItem>> {
        let within: Only = within.into();
        let sql = format!(
            "WITH mv AS (
                SELECT m.variant_id AS vid, m.kind,
                       COALESCE((SELECT MIN(j.date) FROM journals j WHERE j.doc_type = m.doc_type AND j.doc_id = m.doc_id), substr(m.at, 1, 10)) AS d
                FROM stock_movements m),
             came AS (
                SELECT vid, MIN(CASE WHEN kind IN ('purchase', 'opening') THEN d END) AS first_in,
                       MAX(CASE WHEN kind IN ('purchase', 'opening') THEN d END) AS last_in, MIN(d) AS first_any
                FROM mv GROUP BY vid),
             sold AS (
                SELECT l.variant_id AS vid, MAX(i.date) AS last_sold FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
                WHERE i.status = 'final' AND l.variant_id IS NOT NULL AND (l.qty - COALESCE((SELECT SUM(rq.qty) FROM sales_return_lines rq WHERE rq.invoice_line_id = l.id), 0)) > 0 GROUP BY l.variant_id)
             SELECT {FACTS}, v.active = 1 AND p.active = 1, s.qty, s.value,
                    sold.last_sold, came.first_in, came.last_in, COALESCE(came.first_in, came.first_any)
             FROM stock_balances s JOIN variants v ON v.id = s.variant_id JOIN products p ON p.id = v.product_id
             LEFT JOIN came ON came.vid = v.id LEFT JOIN sold ON sold.vid = v.id
             WHERE s.qty > 0"
        );
        let mut st = self.conn().prepare(&sql)?;
        let age = |d: &Option<String>| d.as_deref().and_then(|x| crate::clock::parse_date(x).ok()).map(|x| (today - x).whole_days());
        let n = FACT_COLUMNS;
        let rows = st.query_map([], |r| {
            let f = facts(r)?;
            let item = SlowItem {
                on_sale: r.get(n)?,
                metres: f.metres,
                qty: Qty(r.get(n + 1)?),
                value: Paise(r.get(n + 2)?),
                last_sold: r.get(n + 3)?,
                first_in: r.get(n + 4)?,
                last_in: r.get(n + 5)?,
                ..Default::default()
            };
            Ok((f, item, r.get::<_, Option<String>>(n + 6)?))
        })?;
        let mut slow: Vec<(Facts, SlowItem)> = Vec::new();
        for row in rows {
            let (f, mut item, first_any) = row?;
            let in_shop = age(&first_any).unwrap_or(0);
            item.days_unsold = age(&item.last_sold).unwrap_or(in_shop);
            if in_shop >= days && item.days_unsold >= days {
                slow.push((f, item));
            }
        }
        let each = cut == ItemCut::Variant;
        let mut out: Vec<SlowItem> = roll_up(&slow, &cut, &within)
            .into_iter()
            .map(|g| SlowItem {
                id: g.id,
                key: g.key,
                name: g.name,
                items: g.items,
                brand: g.brand,
                size: if each { g.facts.size.clone() } else { String::new() },
                color: if each { g.facts.colour.clone() } else { String::new() },
                sku: if each { g.facts.sku.clone() } else { String::new() },
                metres: g.metres,
                ..g.tally
            })
            .collect();
        out.sort_by(|a, b| b.value.cmp(&a.value).then(b.days_unsold.cmp(&a.days_unsold)).then(a.name.cmp(&b.name)).then(a.id.cmp(&b.id)));
        Ok(out)
    }

    /// Stock report value equals the inventory account (PRD §10.2). Used by tests and the
    /// accountant view as a health check.
    pub fn stock_reconciles(&self) -> StoreResult<(Paise, Paise)> {
        let stock: i64 = self.conn().query_row("SELECT COALESCE(SUM(value), 0) FROM stock_balances", [], |r| r.get(0))?;
        Ok((Paise(stock), self.account_balance(retail_domain::accounting::acct::INVENTORY)?))
    }

    /// All journals balance (total debits == total credits), and each book (the shop's and
    /// the tailoring business's) balances on its own.
    pub fn books_balance(&self) -> StoreResult<bool> {
        let (d, c): (i64, i64) = self.conn().query_row("SELECT COALESCE(SUM(debit), 0), COALESCE(SUM(credit), 0) FROM journal_lines", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let off: i64 = self.conn().query_row(
            "SELECT COUNT(*) FROM (SELECT book FROM journal_lines GROUP BY book HAVING SUM(debit) != SUM(credit))",
            [],
            |r| r.get(0),
        )?;
        Ok(d == c && off == 0)
    }

    /// The accounting date of the earliest entry in the books, if there is one: where the
    /// list of financial years for the year-end pack starts.
    pub fn first_entry_date(&self) -> StoreResult<Option<Date>> {
        let d: Option<String> = self.conn().query_row("SELECT MIN(date) FROM journals", [], |r| r.get(0))?;
        Ok(match d {
            Some(d) => Some(crate::clock::parse_date(&d)?),
            None => None,
        })
    }
}
