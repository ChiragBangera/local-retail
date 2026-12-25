//! Counter billing: preview, hold, and finalize (PRD §11). Finalize writes the invoice,
//! stock OUT, payments/dues, GST, COGS, journal, and audit in one transaction.

use std::collections::BTreeMap;

use retail_domain::accounting::{Journal, PaymentMode, acct};
use retail_domain::gst::SupplyKind;
use retail_domain::sale::{LineDiscount, SaleInput, SaleLineInput, SaleResult, compute_sale};
use retail_domain::{Paise, Qty};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use time::Date;

use crate::clock::{fmt_date, now_string, parse_date, today};
use crate::parties::normalize_phone;
use crate::posting::{MovementRef, audit, load_position, next_number, stock_out};
use crate::purchase::supply_to_str;
use crate::setup::{Company, User, load_company, load_rules, state_name};
use crate::{Store, StoreError, StoreResult, invalid};

pub mod review;

pub const SERVICE_HSN: &str = "998821";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum CartDiscount {
    #[default]
    None,
    /// Basis points (10% = 1000).
    Percent(i64),
    /// Paise off the whole line.
    Amount(i64),
}

impl CartDiscount {
    fn to_domain(self) -> LineDiscount {
        match self {
            CartDiscount::None => LineDiscount::None,
            CartDiscount::Percent(b) => LineDiscount::Percent(b),
            CartDiscount::Amount(p) => LineDiscount::Amount(Paise(p)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CartLine {
    /// None for a service line (stitching charge) or a free-text item.
    pub variant_id: Option<i64>,
    pub description: String,
    pub hsn: String,
    pub is_service: bool,
    /// Tax-inclusive price of one unit, paise.
    pub unit_price: i64,
    /// Milli-units.
    pub qty: i64,
    pub discount: CartDiscount,
    pub rate_override_bps: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CartCustomer {
    pub id: Option<i64>,
    pub name: String,
    pub phone: String,
    pub gstin: String,
    pub state_code: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cart {
    pub lines: Vec<CartLine>,
    /// Paise off the whole bill.
    pub bill_discount: i64,
    pub discount_reason: String,
    pub customer: Option<CartCustomer>,
    /// Exchange credits (store credit ids) used on this bill: their items came back, and what
    /// is left of them pays for this bill.
    #[serde(default)]
    pub credits: Vec<i64>,
}

impl Cart {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// A discount given by hand on a line or the whole bill (running sales are not by hand).
pub fn has_hand_discount(cart: &Cart) -> bool {
    cart.bill_discount > 0 || cart.lines.iter().any(|l| !matches!(l.discount, CartDiscount::None | CartDiscount::Percent(0) | CartDiscount::Amount(0)))
}

/// Whether the bill names a customer the shop can find again (chosen, or name and mobile).
pub fn names_customer(cart: &Cart) -> bool {
    cart.customer.as_ref().is_some_and(|c| c.id.is_some() || (!c.name.trim().is_empty() && normalize_phone(&c.phone).len() == 10))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnerOverride {
    pub owner: User,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    /// Amount applied per mode (cash already net of change).
    pub payments: Vec<(PaymentMode, Paise)>,
    /// Unique per attempt, so a retried finalize never posts twice (S034).
    pub client_key: String,
    pub stock_override: Option<OwnerOverride>,
    pub tailoring_order_id: Option<i64>,
    /// Advance already paid on a tailoring order, applied against this bill.
    pub advance_applied: Paise,
    /// The UPI ID chosen at the counter for the UPI part; `None` uses the default.
    pub upi_id: Option<i64>,
    /// The UPI part printed on the bill as a QR, waiting for the cashier to see it arrive
    /// (UPI QR PRD §5.2). It is neither paid nor dues until then.
    pub upi_waiting: Paise,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StockShortfall {
    pub variant_id: i64,
    pub name: String,
    pub on_hand: Qty,
    pub wanted: Qty,
}

/// A discounted line priced below the owner's safe price (needs owner approval).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BelowFloor {
    pub line: usize,
    pub name: String,
    /// Lowest routine price for one unit, tax included.
    pub floor: Paise,
    /// What one unit is being sold for, tax included.
    pub selling: Paise,
}

/// One pricing policy for both the sale check and the owner's live preview.
pub struct SalePricing {
    scheme: retail_domain::gst::GstScheme,
    minimum: i64,
    allowance: Paise,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SaleMargin {
    pub selling: Paise,
    pub floor: Paise,
    pub below: bool,
    kept: Paise,
    contribution: Paise,
}

impl SaleMargin {
    pub fn margin_bps(&self) -> Option<i64> {
        Self::combined_bps(&[Some(*self)])
    }

    /// Weight by actual revenue. An incomplete basket never gets a partial margin.
    pub fn combined_bps(lines: &[Option<Self>]) -> Option<i64> {
        let mut kept = 0i128;
        let mut contribution = 0i128;
        for line in lines {
            let value = line.as_ref()?;
            kept += value.kept.0 as i128;
            contribution += value.contribution.0 as i128;
        }
        (kept > 0).then(|| retail_domain::money::div_round(contribution * 10_000, kept))
    }
}

impl SalePricing {
    fn load(conn: &Connection) -> StoreResult<Self> {
        let (minimum, allowance) = crate::campaigns::pricing_settings(conn)?;
        Ok(Self { scheme: load_company(conn)?.scheme, minimum, allowance })
    }

    /// The till already loaded this variant and the final discounted, taxed preview.
    /// Use both without a second price lookup or re-running the cart promotions.
    pub fn line(&self, l: &CartLine, r: &retail_domain::sale::SaleLineResult, cost: Paise) -> Option<SaleMargin> {
        if l.is_service || l.variant_id.is_none() || l.qty <= 0 || cost.0 <= 0 { return None; }
        let rate = self.scheme.margin_rate_bps(r.rate_bps);
        let kept = if self.scheme.charges_gst() { r.taxable } else { retail_domain::gst::taxable_from_inclusive(r.net, rate) };
        let each = |amount: Paise| Paise(retail_domain::money::div_round(amount.0 as i128 * 1000, l.qty as i128));
        Some(SaleMargin {
            selling: each(r.net),
            floor: retail_domain::pricing::floor_incl(cost, self.allowance, self.minimum, rate),
            below: each(kept) < retail_domain::pricing::floor_excl(cost, self.allowance, self.minimum),
            kept,
            contribution: kept - Qty(l.qty).times(cost + self.allowance),
        })
    }
}

/// Only discounts below the routine floor require the existing approval.
fn below_floor(conn: &Connection, cart: &Cart, result: &SaleResult) -> StoreResult<Vec<BelowFloor>> {
    let policy = SalePricing::load(conn)?;
    let mut out = Vec::new();
    for (i, (l, r)) in cart.lines.iter().zip(&result.lines).enumerate() {
        let (Some(vid), false) = (l.variant_id, l.is_service) else { continue };
        if r.total_discount().is_zero() { continue; }
        if let Some(m) = policy.line(l, r, load_position(conn, vid)?.unit_cost()).filter(|m| m.below) {
            out.push(BelowFloor { line: i, name: l.description.clone(), floor: m.floor, selling: m.selling });
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalizedSale {
    pub invoice_id: i64,
    pub number: String,
    pub total: Paise,
    pub paid: Paise,
    pub due: Paise,
    /// True when this call found an already finalized bill with the same key.
    pub was_duplicate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceSummary {
    pub id: i64,
    pub number: String,
    pub date: String,
    pub customer_name: String,
    pub total: Paise,
    /// What is left to pay on the bill now.
    pub due: Paise,
    pub status: String,
    /// Pieces on the bill (2 of one shirt is 2), not lines (the user, 2026-11-26).
    pub items: Qty,
    /// Items on it came back (a return or exchange not undone).
    pub returned: bool,
    /// Paid partly with exchange credit: the new bill of an exchange.
    pub exchange: bool,
    /// Every item on it came back: not a sale any more.
    pub returned_in_full: bool,
    /// What came back from it on credit notes.
    pub returned_total: Paise,
    /// How it was paid: each way money came in on it (or on the versions it was edited
    /// from), cash first, then UPI, card, bank transfer.
    pub paid_by: Vec<PaymentMode>,
    /// Part of it was printed with a UPI QR and is still waiting.
    pub upi_waiting: bool,
    /// When it was made, `HH:MM`.
    pub time: String,
}

/// One payment taken on a bill.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaidPart {
    pub id: i64,
    pub mode: PaymentMode,
    pub amount: Paise,
    /// The bank account named on the bill, as in [`InvoiceDoc::paid_to`].
    pub to: String,
    /// The day it came in (later than the bill's day when UPI waited and was seen later).
    pub date: String,
    /// The 12-digit UPI reference when it was typed, else empty.
    pub utr: String,
    /// The shop's UPI ID a UPI payment went to, so a copy can print the same QR marked paid.
    pub upi_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceLineDoc {
    pub description: String,
    pub hsn: String,
    pub qty: Qty,
    pub unit_price: Paise,
    pub discount: Paise,
    pub net: Paise,
    pub taxable: Paise,
    pub rate_bps: i64,
    pub cgst: Paise,
    pub sgst: Paise,
    pub igst: Paise,
}

/// Everything needed to print or show an invoice exactly as finalized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvoiceDoc {
    pub company: Company,
    /// The GST scheme the bill was made under (it decides tax invoice or bill of supply).
    pub scheme: retail_domain::gst::GstScheme,
    pub id: i64,
    pub number: String,
    pub date: Date,
    pub customer_name: String,
    pub customer_phone: String,
    pub customer_gstin: String,
    pub customer_state: String,
    pub supply: SupplyKind,
    pub lines: Vec<InvoiceLineDoc>,
    pub gross: Paise,
    pub discount: Paise,
    pub taxable: Paise,
    pub cgst: Paise,
    pub sgst: Paise,
    pub igst: Paise,
    pub round_off: Paise,
    pub total: Paise,
    pub paid: Paise,
    pub due: Paise,
    pub advance_applied: Paise,
    pub payments: Vec<(PaymentMode, Paise)>,
    /// For each payment, the bank account it went to when that is worth printing
    /// ("SBI current account"), else empty.
    pub paid_to: Vec<String>,
    /// Each payment in full, in the order they came in: what a copy of the bill prints and
    /// what the owner can take back when UPI marked received never arrived.
    pub parts: Vec<PaidPart>,
    /// For a bill the owner edited, what was paid on its earlier versions and still counts:
    /// how, the UPI ID, and how much, the latest first.
    pub carried: Vec<(PaymentMode, Option<i64>, Paise)>,
    /// What is left to pay now (`due` is what was left when the bill was made).
    pub left: Paise,
    /// Payments made later on this bill, for what was left.
    pub later: Vec<PaidPart>,
    /// What returns took off what was left; no money moved.
    pub off_by_returns: Paise,
    /// What money paid on the customer's account, on no one bill, cleared of this one.
    pub on_account: Paise,
    /// UPI printed on the bill as a QR and still waiting.
    pub upi_waiting: Paise,
    pub cashier: String,
    pub status: String,
    pub return_by: Option<Date>,
    pub exchange_by: Option<Date>,
    /// Set when the bill was cancelled: when (date and time) and why.
    pub cancelled_at: Option<String>,
    pub cancel_reason: String,
}

/// Generates a client key for one checkout attempt.
pub fn new_client_key() -> String {
    let mut b = [0u8; 12];
    let _ = getrandom::fill(&mut b);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{nanos:x}-{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

/// A composition shop cannot supply to another state (CGST Act section 10(2)); a business
/// customer from another state is refused with the reason (GST Composition module, G6).
pub(crate) fn check_supply(company: &Company, cart: &Cart) -> StoreResult<()> {
    if company.scheme == retail_domain::gst::GstScheme::Composition && supply_for(company, cart) == SupplyKind::InterState {
        let state = cart.customer.as_ref().map(|c| state_name(&c.state_code)).unwrap_or_default();
        return crate::invalid(format!(
            "A shop under the Composition Scheme cannot sell to a business in another state ({state}). Bill them without their GSTIN as a walk-in sale at the counter, or ask your CA"
        ));
    }
    Ok(())
}

fn supply_for(company: &Company, cart: &Cart) -> SupplyKind {
    SupplyKind::between(&company.state_code, cart.customer.as_ref().map(|c| c.state_code.as_str()))
}

/// The bill's totals as they would be made today, with the running sales.
pub(crate) fn preview_on(conn: &Connection, cart: &Cart) -> StoreResult<SaleResult> {
    let company = load_company(conn)?;
    check_supply(&company, cart)?;
    let rules = load_rules(conn)?;
    let (cart, _) = crate::campaigns::with_sales(conn, cart, today())?;
    Ok(compute_sale(&sale_input(&company, &cart, today()), &rules)?)
}

pub(crate) fn sale_input(company: &Company, cart: &Cart, day: Date) -> SaleInput {
    SaleInput {
        date: day,
        supply: supply_for(company, cart),
        charges_gst: company.scheme.charges_gst(),
        lines: cart
            .lines
            .iter()
            .map(|l| SaleLineInput {
                hsn: l.hsn.clone(),
                unit_price: Paise(l.unit_price),
                qty: Qty(l.qty),
                discount: l.discount.to_domain(),
                rate_override_bps: l.rate_override_bps,
            })
            .collect(),
        bill_discount: Paise(cart.bill_discount),
    }
}

/// Quantity wanted per variant vs on hand; only shortfalls are returned.
fn shortfalls(conn: &Connection, cart: &Cart) -> StoreResult<Vec<StockShortfall>> {
    let mut wanted: BTreeMap<i64, (Qty, String)> = BTreeMap::new();
    for l in cart.lines.iter().filter(|l| !l.is_service) {
        if let Some(v) = l.variant_id {
            let e = wanted.entry(v).or_insert((Qty::ZERO, l.description.clone()));
            e.0 += Qty(l.qty);
        }
    }
    let mut out = Vec::new();
    for (vid, (qty, name)) in wanted {
        let on_hand = load_position(conn, vid)?.qty;
        if on_hand < qty {
            out.push(StockShortfall { variant_id: vid, name, on_hand, wanted: qty });
        }
    }
    Ok(out)
}

impl Store {
    /// The bill as it will be made today, with any live sale applied (scheduled sales).
    pub fn preview_sale(&self, cart: &Cart) -> StoreResult<SaleResult> {
        preview_on(self.conn(), cart)
    }

    pub fn preview_credit(&self, cart: &Cart, total: Paise) -> StoreResult<Paise> {
        crate::credits::plan_use(self.conn(), &cart.credits, total).map(|(_, used, _)| used)
    }

    pub fn sale_pricing(&self) -> StoreResult<SalePricing> {
        SalePricing::load(self.conn())
    }

    pub fn below_floor(&self, cart: &Cart) -> StoreResult<Vec<BelowFloor>> {
        let result = self.preview_sale(cart)?;
        below_floor(self.conn(), cart, &result)
    }

    pub fn stock_shortfalls(&self, cart: &Cart) -> StoreResult<Vec<StockShortfall>> {
        shortfalls(self.conn(), cart)
    }

    /// At the unlocked till the signed-in owner can authorize their own discount.
    /// All other exceptions still go through the normal approval check.
    pub fn finish_counter_bill(&mut self, cashier: &User, cart: &Cart, co: &Checkout) -> StoreResult<FinalizedSale> {
        if !cashier.is_owner() || self.is_counter_only() || co.stock_override.is_some()
            || co.tailoring_order_id.is_some() || !cart.credits.is_empty() || !has_hand_discount(cart)
        {
            return self.finalize_sale(cashier, cart, co);
        }
        self.tx(|tx| {
            if let Some(existing) = find_by_key(tx, &co.client_key)? {
                return Ok(existing);
            }
            let active = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM users WHERE id=?1 AND active AND NOT removed AND role='owner' AND NOT must_change_pin)",
                [cashier.id], |r| r.get::<_, bool>(0),
            )?;
            if !active {
                return invalid("Sign in again");
            }
            let prepared = assess_sale(tx, cart, co, None)?;
            let mut checkout = co.clone();
            if !prepared.low.is_empty() && prepared.short.is_empty() && prepared.over.is_none() && prepared.over_discount.is_none() {
                let reason = cart.discount_reason.trim();
                checkout.stock_override = Some(OwnerOverride {
                    owner: cashier.clone(),
                    reason: if reason.is_empty() { "Owner discretion".into() } else { reason.into() },
                });
            }
            check_approval(&prepared, &checkout, false)?;
            write_sale(tx, cashier, cart, &checkout, &prepared)
        })
    }

    pub fn finalize_sale(&mut self, cashier: &User, cart: &Cart, co: &Checkout) -> StoreResult<FinalizedSale> {
        if let Some(existing) = find_by_key(self.conn(), &co.client_key)? {
            return Ok(existing);
        }
        let limit = if cashier.is_owner() { None } else { Some(crate::people::allowances_of(self.conn(), cashier)?.discount_bps) };
        if cart.credits.is_empty() {
            let prepared = prepare_sale(self.conn(), cart, co, self.is_counter_only(), limit.map(|b| (b, cashier.name.as_str())))?;
            return self.tx(|tx| write_sale(tx, cashier, cart, co, &prepared));
        }
        // An exchange bill: the credit pays first, and no hand discount is given on top of
        // what the returned items were sold for (the owner, 2026-11-26).
        if has_hand_discount(cart) {
            return invalid("An exchange bill takes no hand discount. Take the discount off to finish");
        }
        let total = self.preview_sale(cart)?.totals.grand_total;
        let (credits, used, left) = crate::credits::plan_use(self.conn(), &cart.credits, total)?;
        if left.0 > 0 && !names_customer(cart) {
            return invalid(format!(
                "The exchange credit is {} more than this bill. Add items worth {} more, or the customer's name and mobile to keep it as their credit",
                left.format_inr(),
                left.format_inr()
            ));
        }
        let co = Checkout { advance_applied: used, ..co.clone() };
        let prepared = prepare_sale(self.conn(), cart, &co, self.is_counter_only(), limit.map(|b| (b, cashier.name.as_str())))?;
        self.tx(|tx| {
            let sale = write_sale(tx, cashier, cart, &co, &prepared)?;
            let customer_id: Option<i64> = tx.query_row("SELECT customer_id FROM sales_invoices WHERE id = ?1", [sale.invoice_id], |r| r.get(0))?;
            crate::credits::apply(tx, sale.invoice_id, &credits, used, customer_id)?;
            Ok(sale)
        })
    }

    /// Holds the bill on the counter under `by`'s name (Held bills shows whose it was).
    pub fn hold_bill(&mut self, by: &User, label: &str, cart: &Cart) -> StoreResult<i64> {
        Self::hold(self.conn(), by, label, cart, false).map(|key| key.id)
    }

    /// Holds the bill on the counter when the app locks (by itself after a time without use, or
    /// with the lock button), to give back to `by` when they sign in again (Users and Access PRD
    /// §8). Allowed in any session: nothing is sold.
    pub fn hold_bill_at_lock(&mut self, by: &User, cart: &Cart) -> StoreResult<i64> {
        let id = Self::hold(self.conn(), by, "", cart, true)?.id;
        audit(self.conn(), Some(by.id), "bill.held_at_lock", "held_bill", Some(id), &format!("{} items", cart.lines.len()))?;
        Ok(id)
    }

    pub fn hold_counter_bill(&mut self, by: &User, cart: &Cart) -> StoreResult<HeldKey> {
        self.tx(|tx| Self::hold(tx, by, "", cart, false))
    }

    /// Save the current cart and take the chosen one in a single transaction.
    pub fn switch_held_bill(&mut self, by: &User, id: i64, current: &Cart) -> StoreResult<(HeldKey, Cart, Option<HeldKey>)> {
        self.tx(|tx| {
            let (token, cart) = Self::read_held(tx, id)?;
            let held = if current.is_empty() { None } else { Some(Self::hold(tx, by, "", current, false)?) };
            tx.execute("DELETE FROM held_bills WHERE id = ?1", [id])?;
            Ok((HeldKey { id, token }, cart, held))
        })
    }

    fn hold(conn: &Connection, by: &User, label: &str, cart: &Cart, at_lock: bool) -> StoreResult<HeldKey> {
        if cart.is_empty() {
            return invalid("There is nothing to hold");
        }
        let payload = serde_json::to_string(cart)?;
        let label = if label.trim().is_empty() {
            // "Priya Rao, 2 items" or "Bill with 1 item": whose it is and how big, to tell
            // several held bills apart.
            let quantity: Qty = cart.lines.iter().map(|l| Qty(l.qty)).sum();
            let items = if quantity == Qty::ONE { "1 item".to_string() } else { format!("{quantity} items") };
            match cart.customer.as_ref().map(|c| c.name.trim()).filter(|n| !n.is_empty()) {
                Some(name) => format!("{name}, {items}"),
                None => format!("Bill with {items}"),
            }
        } else {
            label.trim().to_string()
        };
        let at = now_string();
        conn.execute(
            "INSERT INTO held_bills(label, payload, created_at, user_id, at_lock) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![label, payload, at, by.id, at_lock],
        )?;
        let id = conn.last_insert_rowid();
        Ok(HeldKey { id, token: held_token(id, &at, &payload) })
    }

    /// Held bills, newest first, with whose each is.
    pub fn held_bills(&self) -> StoreResult<Vec<HeldBill>> {
        let mut st = self.conn().prepare(
            "SELECT h.id, h.label, h.created_at, COALESCE(u.name, ''), h.at_lock FROM held_bills h LEFT JOIN users u ON u.id = h.user_id ORDER BY h.id DESC",
        )?;
        let rows = st.query_map([], |r| Ok(HeldBill { id: r.get(0)?, label: r.get(1)?, at: r.get(2)?, by: r.get(3)?, at_lock: r.get(4)? }))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The newest bill held when the app locked on `user_id`, still waiting for them.
    pub fn bill_held_at_lock(&self, user_id: i64) -> StoreResult<Option<i64>> {
        Ok(self.conn().query_row("SELECT id FROM held_bills WHERE user_id = ?1 AND at_lock = 1 ORDER BY id DESC LIMIT 1", [user_id], |r| r.get(0)).optional()?)
    }

    /// Read without resuming. The token changes even when SQLite reuses the last
    /// hold's row number for a different cart within the same second.
    pub fn held_cart(&self, id: i64) -> StoreResult<(String, Cart)> {
        Self::read_held(self.conn(), id)
    }

    fn read_held(conn: &Connection, id: i64) -> StoreResult<(String, Cart)> {
        let (payload, at): (String, String) = conn
            .query_row("SELECT payload, created_at FROM held_bills WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?
            .ok_or_else(|| StoreError::NotFound("Held bill".into()))?;
        let token = held_token(id, &at, &payload);
        Ok((token, serde_json::from_str(&payload)?))
    }

    /// Takes a held bill back to the counter (removes it from the held list).
    pub fn resume_bill(&mut self, id: i64) -> StoreResult<Cart> {
        let (_, cart) = self.held_cart(id)?;
        self.conn().execute("DELETE FROM held_bills WHERE id = ?1", [id])?;
        Ok(cart)
    }

    pub fn invoices(&self, search: &str, from: Option<Date>, to: Option<Date>, limit: i64) -> StoreResult<Vec<InvoiceSummary>> {
        self.invoices_by(search, from, to, limit, None)
    }

    /// Bills as [`Store::invoices`], only `cashier`'s when given (an employee who may not see
    /// everyone's, Users and Access PRD §6.1).
    /// A customer's shop bills, newest first, with what came back from each (finalized and
    /// cancelled alike; the screen shows the finalized).
    pub fn customer_invoices(&self, customer_id: i64) -> StoreResult<Vec<InvoiceSummary>> {
        invoice_rows(self.conn(), "", None, None, 200, None, false, Some(customer_id), None)
    }

    /// What came back on credit notes (returns and exchanges) on shop bills between two
    /// days, by the day it came back; an undone exchange counts nothing.
    pub fn returns_between(&self, from: Option<Date>, to: Option<Date>) -> StoreResult<Paise> {
        self.returns_between_by(from, to, None)
    }

    /// [`Store::returns_between`], only from bills `cashier` made when given.
    pub fn returns_between_by(&self, from: Option<Date>, to: Option<Date>, cashier: Option<i64>) -> StoreResult<Paise> {
        Ok(Paise(self.conn().query_row(
            "SELECT COALESCE(SUM(r.total), 0) FROM sales_returns r JOIN sales_invoices i ON i.id = r.invoice_id
             WHERE i.tailoring_order_id IS NULL AND (?1 IS NULL OR r.date >= ?1) AND (?2 IS NULL OR r.date <= ?2) AND (?3 IS NULL OR i.cashier_id = ?3)",
            params![from.map(fmt_date), to.map(fmt_date), cashier],
            |r| r.get(0),
        )?))
    }

    pub fn invoices_by(&self, search: &str, from: Option<Date>, to: Option<Date>, limit: i64, cashier: Option<i64>) -> StoreResult<Vec<InvoiceSummary>> {
        invoice_rows(self.conn(), search, from, to, limit, cashier, false, None, None)
    }
}

/// SQL: what the credit notes of the bill aliased `i` took off its customer's dues (an
/// exchange or a refund cancels the unpaid part first; no money moved).
pub(crate) fn dues_off_by_returns(i: &str) -> String {
    format!(
        "(SELECT COALESCE(SUM(p.amount), 0) FROM payments p JOIN sales_returns rx ON rx.id = p.doc_id
          WHERE rx.invoice_id = {i}.id AND p.doc_type = 'due_receipt' AND {})",
        crate::reports::SET_AGAINST_DUES
    )
}

/// SQL: the bill aliased `i` had every line brought back (returns not undone; an undone
/// exchange deletes its lines). It is no longer a sale and is not counted as a bill (the
/// user, 2026-11-27); a bill with a service line still standing is.
pub(crate) fn returned_in_full(i: &str) -> String {
    format!(
        "(EXISTS(SELECT 1 FROM sales_return_lines rf JOIN sales_lines lf0 ON lf0.id = rf.invoice_line_id WHERE lf0.invoice_id = {i}.id)
          AND NOT EXISTS(SELECT 1 FROM sales_lines lf WHERE lf.invoice_id = {i}.id
                         AND lf.qty > COALESCE((SELECT SUM(rf2.qty) FROM sales_return_lines rf2 WHERE rf2.invoice_line_id = lf.id), 0)))"
    )
}

/// SQL: the credit note aliased `r`, on the bill aliased `ri`, is the one that brought that
/// bill's last item back, so on its day the bill stops counting as a bill.
pub(crate) fn full_return_event(r: &str, ri: &str) -> String {
    format!(
        "({r}.undone_at IS NULL AND {ri}.status = 'final'
          AND {r}.id = (SELECT MAX(r2.id) FROM sales_returns r2 WHERE r2.invoice_id = {r}.invoice_id AND r2.undone_at IS NULL)
          AND {full})",
        full = returned_in_full(ri)
    )
}

/// What a bill search looks for: a scanned bill barcode (`26270001`) finds its bill, and the
/// text as typed is still matched, as ten digits can also be a customer's mobile.
pub(crate) fn bill_search(search: &str) -> (String, String) {
    let typed = format!("%{}%", search.trim().to_lowercase());
    let like = match retail_domain::numbering::bill_number_end(search) {
        // The number is followed by a space in the text searched.
        Some(end) => format!("%{} %", end.to_lowercase()),
        None => typed.clone(),
    };
    (like, typed)
}

/// Shop bills, or only stitching bills when `stitching` (they are listed in Tailoring alone).
#[allow(clippy::too_many_arguments)]
pub(crate) fn invoice_rows(conn: &Connection, search: &str, from: Option<Date>, to: Option<Date>, limit: i64, cashier: Option<i64>, stitching: bool, customer: Option<i64>, before: Option<i64>) -> StoreResult<Vec<InvoiceSummary>> {
    {
        let (like, typed) = bill_search(search);
        let mut st = conn.prepare(&format!(
            "SELECT i.id, i.number, i.date, i.customer_name, i.total, i.due, i.status, (SELECT COALESCE(SUM(l.qty), 0) FROM sales_lines l WHERE l.invoice_id = i.id),
                    EXISTS(SELECT 1 FROM sales_returns r WHERE r.invoice_id = i.id AND r.undone_at IS NULL),
                    (EXISTS(SELECT 1 FROM store_credit_uses u WHERE u.invoice_id = i.id) OR (i.advance_applied > 0 AND i.edit_of IS NULL AND i.tailoring_order_id IS NULL)),
                    {full},
                    (SELECT COALESCE(SUM(r.total), 0) FROM sales_returns r WHERE r.invoice_id = i.id),
                    (WITH RECURSIVE v(id) AS (SELECT i.id UNION ALL SELECT s.edit_of FROM sales_invoices s JOIN v ON s.id = v.id WHERE s.edit_of IS NOT NULL)
                     SELECT COALESCE(GROUP_CONCAT(DISTINCT m.mode), '') FROM (SELECT p.mode FROM payments p WHERE p.doc_type = 'sale' AND p.direction = 'in' AND p.doc_id IN (SELECT id FROM v)
                        UNION ALL SELECT p.mode FROM payments p WHERE p.bill_id = i.id) m),
                    EXISTS(SELECT 1 FROM upi_waits w WHERE w.invoice_id = i.id AND w.status = 'waiting'),
                    substr(i.created_at, 12, 5),
                    CASE WHEN i.status = 'final' AND i.tailoring_book = 0 AND i.due > 0 THEN i.customer_id END
             FROM sales_invoices i
             WHERE i.edited_into IS NULL AND (i.tailoring_order_id IS NOT NULL) = ?7 AND (lower(i.number || ' ' || i.customer_name || ' ' || i.customer_phone) LIKE ?1
                    OR lower(i.number || ' ' || i.customer_name || ' ' || i.customer_phone) LIKE ?6)
               AND (?2 IS NULL OR i.date >= ?2) AND (?3 IS NULL OR i.date <= ?3)
               AND (?5 IS NULL OR i.cashier_id = ?5) AND (?8 IS NULL OR i.customer_id = ?8) AND (?9 IS NULL OR i.id < ?9)
             ORDER BY i.id DESC LIMIT ?4",
            full = returned_in_full("i")
        ))?;
        let owes = |r: &rusqlite::Row| r.get::<_, Option<i64>>(15);
        let rows = st.query_map(params![like, from.map(fmt_date), to.map(fmt_date), limit, cashier, typed, stitching, customer, before], |r| {
            Ok((owes(r)?, InvoiceSummary {
                id: r.get(0)?,
                number: r.get(1)?,
                date: r.get(2)?,
                customer_name: r.get(3)?,
                total: Paise(r.get(4)?),
                due: Paise(r.get(5)?),
                status: r.get(6)?,
                items: Qty(r.get(7)?),
                returned: r.get(8)?,
                exchange: r.get(9)?,
                returned_in_full: r.get(10)?,
                returned_total: Paise(r.get(11)?),
                paid_by: {
                    let modes: String = r.get(12)?;
                    let had = |m: PaymentMode| modes.split(',').any(|x| x == m.as_str());
                    [PaymentMode::Cash, PaymentMode::Upi, PaymentMode::Card, PaymentMode::Bank].into_iter().filter(|m| had(*m)).collect()
                },
                upi_waiting: r.get(13)?,
                time: r.get(14)?,
            }))
        })?;
        let mut rows: Vec<(Option<i64>, InvoiceSummary)> = rows.collect::<Result<_, _>>()?;
        // What is left now on the bills not paid at once, worked out together for the list.
        let mut who: Vec<i64> = rows.iter().filter_map(|(c, _)| *c).collect();
        who.sort_unstable();
        who.dedup();
        let left = crate::dues::left_on_bills(conn, &who)?;
        for (_, b) in rows.iter_mut().filter(|(c, _)| c.is_some()) {
            b.due = left.get(&b.id).copied().unwrap_or(Paise::ZERO);
        }
        Ok(rows.into_iter().map(|(_, b)| b).collect())
    }
}

impl Store {
    pub fn invoice(&self, id: i64) -> StoreResult<InvoiceDoc> {
        let company = load_company(self.conn())?;
        let mut doc = self
            .conn()
            .query_row(
                "SELECT i.id, i.number, i.date, i.customer_name, i.customer_phone, i.customer_gstin, i.customer_state, i.supply, i.gross, i.discount,
                        i.taxable, i.cgst, i.sgst, i.igst, i.round_off, i.total, i.paid, i.due, i.advance_applied, COALESCE(u.name, ''), i.status
                 FROM sales_invoices i LEFT JOIN users u ON u.id = i.cashier_id WHERE i.id = ?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        [r.get::<_, String>(3)?, r.get::<_, String>(4)?, r.get::<_, String>(5)?, r.get::<_, String>(6)?, r.get::<_, String>(7)?],
                        [r.get::<_, i64>(8)?, r.get(9)?, r.get(10)?, r.get(11)?, r.get(12)?, r.get(13)?, r.get(14)?, r.get(15)?, r.get(16)?, r.get(17)?, r.get(18)?],
                        r.get::<_, String>(19)?,
                        r.get::<_, String>(20)?,
                    ))
                },
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound("Bill".into()))
            .and_then(|(id, number, date, s, m, cashier, status)| {
                Ok(InvoiceDoc {
                    company: company.clone(),
                    scheme: company.scheme,
                    id,
                    number,
                    date: parse_date(&date)?,
                    customer_name: s[0].clone(),
                    customer_phone: s[1].clone(),
                    customer_gstin: s[2].clone(),
                    customer_state: s[3].clone(),
                    supply: if s[4] == "inter" { SupplyKind::InterState } else { SupplyKind::IntraState },
                    lines: Vec::new(),
                    gross: Paise(m[0]),
                    discount: Paise(m[1]),
                    taxable: Paise(m[2]),
                    cgst: Paise(m[3]),
                    sgst: Paise(m[4]),
                    igst: Paise(m[5]),
                    round_off: Paise(m[6]),
                    total: Paise(m[7]),
                    paid: Paise(m[8]),
                    due: Paise(m[9]),
                    advance_applied: Paise(m[10]),
                    payments: Vec::new(),
                    paid_to: Vec::new(),
                    parts: Vec::new(),
                    carried: Vec::new(),
                    left: Paise::ZERO,
                    later: Vec::new(),
                    off_by_returns: Paise::ZERO,
                    on_account: Paise::ZERO,
                    upi_waiting: Paise::ZERO,
                    cashier,
                    status,
                    return_by: None,
                    exchange_by: None,
                    cancelled_at: None,
                    cancel_reason: String::new(),
                })
            })?;
        let (rb, eb, ca, cr, scheme): (Option<String>, Option<String>, Option<String>, String, String) = self.conn().query_row(
            "SELECT return_by, exchange_by, cancelled_at, cancel_reason, gst_scheme FROM sales_invoices WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        doc.scheme = retail_domain::gst::GstScheme::parse(&scheme);
        doc.cancelled_at = ca;
        doc.cancel_reason = cr;
        doc.return_by = rb.as_deref().map(parse_date).transpose()?;
        doc.exchange_by = eb.as_deref().map(parse_date).transpose()?;
        let mut st = self.conn().prepare(
            "SELECT l.description || COALESCE(' (' || (SELECT v.name FROM campaign_versions v WHERE v.campaign_id = l.campaign_id AND v.version = l.campaign_version) || ')', ''),
                    l.hsn, l.qty, l.unit_price, l.line_discount + l.bill_share, l.net, l.taxable, l.rate_bps, l.cgst, l.sgst, l.igst
             FROM sales_lines l WHERE l.invoice_id = ?1 ORDER BY l.line_no",
        )?;
        doc.lines = st
            .query_map([id], |r| {
                Ok(InvoiceLineDoc {
                    description: r.get(0)?,
                    hsn: r.get(1)?,
                    qty: Qty(r.get(2)?),
                    unit_price: Paise(r.get(3)?),
                    discount: Paise(r.get(4)?),
                    net: Paise(r.get(5)?),
                    taxable: Paise(r.get(6)?),
                    rate_bps: r.get(7)?,
                    cgst: Paise(r.get(8)?),
                    sgst: Paise(r.get(9)?),
                    igst: Paise(r.get(10)?),
                })
            })?
            .collect::<Result<_, _>>()?;
        let banks: i64 = self.conn().query_row("SELECT COUNT(*) FROM bank_accounts WHERE active = 1", [], |r| r.get(0))?;
        let any_upi: bool = self.conn().query_row("SELECT EXISTS(SELECT 1 FROM upi_ids WHERE active = 1)", [], |r| r.get(0))?;
        // Name the account when the shop has bank accounts set up for UPI or more than one.
        let named = banks > 1 || any_upi;
        doc.parts = paid_parts_where(self.conn(), "p.doc_type = 'sale' AND p.doc_id = ?1 AND p.direction = 'in'", id, named)?;
        doc.later = paid_parts_where(self.conn(), "p.bill_id = ?1", id, named)?;
        doc.payments = doc.parts.iter().map(|p| (p.mode, p.amount)).collect();
        doc.paid_to = doc.parts.iter().map(|p| p.to.clone()).collect();
        doc.left = crate::dues::left_on_bill(self.conn(), id)?;
        let (stitching, off): (bool, i64) =
            self.conn().query_row(&format!("SELECT tailoring_book = 1, {} FROM sales_invoices i WHERE i.id = ?1", dues_off_by_returns("i")), [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        if doc.status == "final" && !stitching {
            // What cleared the rest: payments on the bill, then returns, then the account.
            let cleared = doc.due - doc.left - doc.later.iter().map(|p| p.amount).sum::<Paise>();
            doc.off_by_returns = Paise(off).min(cleared).max(Paise::ZERO);
            doc.on_account = (cleared - doc.off_by_returns).max(Paise::ZERO);
        }
        doc.carried = crate::cancel::paid_parts(self.conn(), id)?.into_iter().filter(|p| p.4).map(|(mode, _, upi_id, amount, _)| (mode, upi_id, amount)).collect();
        doc.upi_waiting = Paise(self.conn().query_row(
            "SELECT COALESCE(SUM(left_to_settle), 0) FROM upi_waits WHERE invoice_id = ?1 AND status = 'waiting'",
            [id],
            |r| r.get(0),
        )?);
        let _ = state_name;
        Ok(doc)
    }
}

/// Payments matching `filter` (`?1` is the bill), in the order they came in, each with the
/// bank account it went to when accounts are `named`.
fn paid_parts_where(conn: &Connection, filter: &str, invoice_id: i64, named: bool) -> StoreResult<Vec<PaidPart>> {
    let mut st = conn.prepare(&format!(
        "SELECT p.mode, p.amount, COALESCE(b.name, ''), p.id, p.date, p.utr, p.upi_id FROM payments p LEFT JOIN bank_accounts b ON b.account_code = p.account_code
           OR b.account_code = (SELECT ba.account_code FROM upi_ids u JOIN bank_accounts ba ON ba.id = u.bank_account_id WHERE u.id = p.upi_id)
         WHERE {filter} GROUP BY p.id ORDER BY p.id"
    ))?;
    let rows = st.query_map([invoice_id], |r| {
        let to = r.get(2)?;
        Ok((r.get::<_, String>(0)?, PaidPart { id: r.get(3)?, mode: PaymentMode::Cash, amount: Paise(r.get(1)?), to, date: r.get(4)?, utr: r.get(5)?, upi_id: r.get(6)? }))
    })?;
    let mut out = Vec::new();
    for r in rows {
        let (mode, part) = r?;
        if let Some(mode) = PaymentMode::parse(&mode) {
            let to = if named && matches!(mode, PaymentMode::Upi | PaymentMode::Bank) { part.to } else { String::new() };
            out.push(PaidPart { mode, to, ..part });
        }
    }
    Ok(out)
}

fn find_by_key(conn: &Connection, key: &str) -> StoreResult<Option<FinalizedSale>> {
    if key.trim().is_empty() {
        return invalid("Missing checkout key");
    }
    Ok(conn
        .query_row("SELECT id, number, total, paid, due FROM sales_invoices WHERE client_key = ?1", [key], |r| {
            Ok(FinalizedSale { invoice_id: r.get(0)?, number: r.get(1)?, total: Paise(r.get(2)?), paid: Paise(r.get(3)?), due: Paise(r.get(4)?), was_duplicate: true })
        })
        .optional()?)
}

/// Everything checked before writing: totals, payments, customer, and stock approval.
#[derive(PartialEq, Eq)]
pub(crate) struct PreparedSale {
    company: Company,
    day: Date,
    supply: SupplyKind,
    result: SaleResult,
    paid: Paise,
    due: Paise,
    customer: CartCustomer,
    phone: String,
    short: Vec<StockShortfall>,
    low: Vec<BelowFloor>,
    /// The customer would owe more than their limit (PRD §14).
    over: Option<crate::credit::OverLimit>,
    /// The bill with any live sale applied, and what each line got from it.
    cart: Cart,
    sales: Vec<crate::campaigns::LineSale>,
    /// A discount over the employee's share, approved by the owner (Users and Access PRD §6.1).
    over_discount: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct HeldKey {
    pub id: i64,
    pub token: String,
}

fn held_token(id: i64, at: &str, payload: &str) -> String {
    blake3::hash(format!("{id}:{at}:{payload}").as_bytes()).to_hex().to_string()
}

/// A bill put aside at the counter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldBill {
    pub id: i64,
    pub label: String,
    /// "2026-11-22T14:20:00…"
    pub at: String,
    /// Who held it ("" for a bill held before names were kept).
    pub by: String,
    /// Held when the app locked, not with Hold.
    pub at_lock: bool,
}

/// The largest share of the price a discount typed on `cart` takes off (a line's own, or the
/// whole bill's with its bill discount), in basis points. Sales and price lists are not counted:
/// the owner set those.
pub fn discount_share(cart: &Cart) -> i64 {
    let mut gross = 0i128;
    let mut off = 0i128;
    let mut most = 0i64;
    for l in &cart.lines {
        let g = l.unit_price as i128 * l.qty as i128 / 1_000;
        let d = match l.discount {
            CartDiscount::None => 0,
            CartDiscount::Percent(b) => g * b as i128 / 10_000,
            CartDiscount::Amount(p) => p as i128,
        };
        if g > 0 {
            most = most.max((d * 10_000 / g) as i64);
        }
        gross += g;
        off += d;
    }
    off += cart.bill_discount.max(0) as i128;
    if gross > 0 {
        most = most.max((off * 10_000 / gross) as i64);
    }
    most
}

pub const APPROVAL_REQUIRED: &str = "Owner approval required";

/// `hide_floor`: in an employee's session the safe price is not named (Users and Access PRD §7).
/// `limit`: an employee's discount allowance and name (None for the owner).
pub(crate) fn prepare_sale(conn: &Connection, cart: &Cart, co: &Checkout, hide_floor: bool, limit: Option<(i64, &str)>) -> StoreResult<PreparedSale> {
    let prepared = assess_sale(conn, cart, co, limit)?;
    check_approval(&prepared, co, hide_floor || limit.is_some())?;
    Ok(prepared)
}

fn check_approval(prepared: &PreparedSale, co: &Checkout, hide_floor: bool) -> StoreResult<()> {
    let PreparedSale { short, low, over, over_discount, .. } = prepared;
    if !short.is_empty() || !low.is_empty() || over.is_some() || over_discount.is_some() {
        match &co.stock_override {
            Some(o) if o.owner.is_owner() && !o.reason.trim().is_empty() => {}
            Some(o) if o.reason.trim().is_empty() => return invalid("Write why the owner approves this bill"),
            // Give the same answer for a staff limit and a pricing exception, even
            // when the cashier is supplied directly outside a counter session.
            _ if hide_floor && (!low.is_empty() || over_discount.is_some()) => {
                return Err(StoreError::NeedsApproval(APPROVAL_REQUIRED.into()));
            }
            _ => {
                let mut parts: Vec<String> = short.iter().map(|s| if s.on_hand.is_positive() { format!("{} has {} in stock, billing {}", s.name, s.on_hand, s.wanted) } else { format!("{} has none in stock, billing {}", s.name, s.wanted) }).collect();
                parts.extend(low.iter().map(|l| format!("{} at {} is below the safe price {}", l.name, l.selling, l.floor)));
                parts.extend(over.iter().map(|o| o.words()));
                parts.extend(over_discount.iter().cloned());
                return Err(StoreError::NeedsApproval(parts.join("; ")));
            }
        }
    }
    Ok(())
}

// Pricing and exception detection only. A request can quote a sale but cannot write it.
fn assess_sale(conn: &Connection, cart: &Cart, co: &Checkout, limit: Option<(i64, &str)>) -> StoreResult<PreparedSale> {
    if cart.lines.is_empty() {
        return invalid("Add at least one item to the bill");
    }
    let given = discount_share(cart);
    let over_discount = limit.filter(|(bps, _)| given > *bps).map(|(bps, name)| {
        format!("a discount of {}% is more than {name} may give without the owner ({}%)", crate::people::share_words(given), crate::people::share_words(bps))
    });
    let mut company = load_company(conn)?;
    // A stitching bill belongs to the tailoring business: no GST (Tailoring module §9).
    if co.tailoring_order_id.is_some() {
        company.scheme = retail_domain::gst::GstScheme::Unregistered;
    }
    check_supply(&company, cart)?;
    let rules = load_rules(conn)?;
    let day = today();
    let (cart, sales) = crate::campaigns::with_sales(conn, cart, day)?;
    let cart = &cart;
    let input = sale_input(&company, cart, day);
    let result = compute_sale(&input, &rules)?;
    let total = result.totals.grand_total;

    if co.payments.iter().any(|(_, a)| a.is_negative()) {
        return invalid("Payment amounts cannot be negative");
    }
    let paid: Paise = co.payments.iter().map(|(_, a)| *a).sum();
    if co.advance_applied.is_negative() || co.advance_applied > total {
        return invalid("The advance is more than the bill total");
    }
    if co.upi_waiting.is_negative() {
        return invalid("Payment amounts cannot be negative");
    }
    if co.upi_waiting.0 > 0 && crate::bank::default_upi(conn)?.is_none() {
        return invalid("Set up the shop's UPI ID in Settings first, to print a bill with a UPI QR");
    }
    if let Some(id) = co.upi_id {
        crate::bank::upi_by_id(conn, id)?;
    }
    if paid + co.advance_applied + co.upi_waiting > total {
        return invalid(format!("Payments of {} are more than the bill total of {}", paid + co.advance_applied + co.upi_waiting, total));
    }
    let due = total - paid - co.advance_applied - co.upi_waiting;

    let customer = cart.customer.clone().unwrap_or_default();
    let phone = normalize_phone(&customer.phone);
    if due.0 > 0 && customer.id.is_none() && (customer.name.trim().is_empty() || phone.len() != 10) {
        return invalid("To leave money due, choose the customer or enter their name and 10-digit mobile number");
    }

    // One owner approval covers every exception on this bill (stock, price, and dues over
    // the customer's limit).
    let short = shortfalls(conn, cart)?;
    let low = below_floor(conn, cart, &result)?;
    let over = crate::credit::over_limit(conn, &customer, &phone, due)?;
    Ok(PreparedSale { company, day, supply: input.supply, result, paid, due, customer, phone, short, low, over, cart: cart.clone(), sales, over_discount })
}

/// Writes a prepared sale inside an open transaction.
pub(crate) fn write_sale(tx: &Connection, cashier: &User, cart: &Cart, co: &Checkout, p: &PreparedSale) -> StoreResult<FinalizedSale> {
    write_sale_as(tx, cashier, cart, co, p, None)
}

/// A bill's number, date and policy dates kept when the owner edits it.
pub(crate) struct KeptNumber {
    pub number: String,
    pub fy: String,
    pub date: String,
    pub return_by: Option<String>,
    pub exchange_by: String,
}

/// [`write_sale`], keeping an edited bill's number and dates (`keep`) instead of taking the
/// next number.
pub(crate) fn write_sale_as(tx: &Connection, cashier: &User, cart: &Cart, co: &Checkout, p: &PreparedSale, keep: Option<&KeptNumber>) -> StoreResult<FinalizedSale> {
    let _ = cart;
    let PreparedSale { company, day, supply, result, paid, due, customer, phone, short, low, over, cart, sales, over_discount } = p;
    let (day, supply, paid, due) = (*day, *supply, *paid, *due);
    let total = result.totals.grand_total;
    let has_customer = customer.id.is_some() || !customer.name.trim().is_empty();
    let customer_id = match customer.id {
        Some(id) => {
            // A mobile given for a saved customer who had none is kept for them, unless it is
            // someone else's.
            if phone.len() == 10 {
                tx.execute(
                    "UPDATE customers SET phone = ?1 WHERE id = ?2 AND COALESCE(phone, '') = '' AND NOT EXISTS (SELECT 1 FROM customers WHERE phone = ?1)",
                    params![phone, id],
                )?;
            }
            Some(id)
        }
        None if !customer.name.trim().is_empty() && phone.len() == 10 => {
            let existing: Option<i64> = tx.query_row("SELECT id FROM customers WHERE phone = ?1", [phone], |r| r.get(0)).optional()?;
            match existing {
                Some(id) => Some(id),
                None => {
                    tx.execute(
                        "INSERT INTO customers(name, phone, state_code, gstin, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![retail_domain::casing::proper(&customer.name), phone, customer.state_code.trim(), customer.gstin.trim().to_ascii_uppercase(), now_string()],
                    )?;
                    Some(tx.last_insert_rowid())
                }
            }
        }
        _ => None,
    };
    // Stitching bills have their own series (Tailoring module §9); shop bills keep theirs.
    let (number, fy) = match (keep, co.tailoring_order_id) {
        (Some(k), _) => (k.number.clone(), k.fy.clone()),
        (None, Some(_)) => next_number(tx, crate::tailoring::BILL_SERIES, crate::tailoring::BILL_PREFIX, day)?,
        (None, None) => next_number(tx, "sale", &company.invoice_prefix, day)?,
    };
    let (override_reason, override_by) = match (&co.stock_override, short.is_empty() && low.is_empty() && over.is_none() && over_discount.is_none()) {
        (Some(o), false) => (o.reason.trim().to_string(), Some(o.owner.id)),
        _ => (String::new(), None),
    };
    // A customer given by id alone (an exchange credit's customer) is named on the bill as
    // they are saved, never left blank.
    let saved: Option<(String, String)> = match customer.id {
        Some(id) if customer.name.trim().is_empty() => tx.query_row("SELECT name, phone FROM customers WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?,
        _ => None,
    };
    let phone = match &saved {
        Some((_, ph)) if phone.is_empty() => ph,
        _ => phone,
    };
    let display_name = match (&saved, has_customer) {
        (Some((name, _)), _) => name.clone(),
        (None, true) => retail_domain::casing::proper(&customer.name),
        (None, false) => "Walk-in customer".to_string(),
    };
    tx.execute(
        "INSERT INTO sales_invoices(number, fy, date, customer_id, customer_name, customer_phone, customer_gstin, customer_state, supply,
            gross, discount, taxable, cgst, sgst, igst, round_off, total, paid, due, advance_applied, discount_reason,
            override_reason, override_by, cashier_id, tailoring_order_id, client_key, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27)",
        params![
            number, fy, keep.map(|k| k.date.clone()).unwrap_or_else(|| fmt_date(day)), customer_id, display_name, phone, customer.gstin.trim().to_ascii_uppercase(), customer.state_code.trim(),
            supply_to_str(supply), result.totals.gross.0, result.totals.discount.0, result.totals.taxable.0, result.totals.cgst.0,
            result.totals.sgst.0, result.totals.igst.0, result.totals.round_off.0, total.0, paid.0, due.0, co.advance_applied.0,
            cart.discount_reason.trim(), override_reason, override_by, cashier.id, co.tailoring_order_id, co.client_key, now_string()
        ],
    )?;
    let invoice_id = tx.last_insert_rowid();
    // The bill keeps the GST scheme it was made under (GST Composition module).
    tx.execute(
        "UPDATE sales_invoices SET gst_scheme = ?1, tailoring_book = ?2 WHERE id = ?3",
        params![company.scheme.as_str(), co.tailoring_order_id.is_some(), invoice_id],
    )?;
    // Policy snapshot: later setting changes never alter this customer's dates (S037).
    let (rd, ed) = crate::returns::policy_days(tx)?;
    let (return_by, exchange_by) = crate::returns::policy_dates(day, rd, ed);
    let (return_by, exchange_by) = match keep {
        Some(k) => (k.return_by.clone(), k.exchange_by.clone()),
        None => (return_by.map(fmt_date), fmt_date(exchange_by)),
    };
    tx.execute("UPDATE sales_invoices SET return_by = ?1, exchange_by = ?2 WHERE id = ?3", params![return_by, exchange_by, invoice_id])?;
    let mref = MovementRef { kind: "sale", doc_type: "sale", doc_id: invoice_id, user_id: Some(cashier.id), reason: "" };

    let mut goods_taxable = Paise::ZERO;
    let mut service_taxable = Paise::ZERO;
    let mut cogs = Paise::ZERO;
    let pricing = |k: &str, d: i64| -> StoreResult<i64> {
        Ok(tx.query_row("SELECT value FROM settings WHERE key = ?1", [k], |r| r.get::<_, String>(0)).optional()?.and_then(|v| v.parse().ok()).unwrap_or(d))
    };
    let (margin, allowance) = (pricing("pricing.min_margin_bps", 1_000)?, Paise(pricing("pricing.allowance_paise", 0)?));
    for (i, (l, r)) in cart.lines.iter().zip(result.lines.iter()).enumerate() {
        // What the app knew when a line was discounted (outcome records): taken before the
        // stock leaves.
        let decision = match (l.variant_id, l.is_service) {
            (Some(vid), false) if !r.total_discount().is_zero() => {
                let pos = load_position(tx, vid)?;
                let cost = pos.unit_cost();
                let first_in: Option<String> = tx.query_row(
                    "SELECT MIN(substr(at, 1, 10)) FROM stock_movements WHERE variant_id = ?1 AND kind IN ('purchase', 'opening')",
                    [vid],
                    |x| x.get(0),
                )?;
                let age = first_in.and_then(|d| crate::clock::parse_date(&d).ok()).map(|d| (day - d).whole_days());
                let sold_30d: i64 = tx.query_row(
                    "SELECT COALESCE(SUM((sl.qty - COALESCE((SELECT SUM(rq.qty) FROM sales_return_lines rq WHERE rq.invoice_line_id = sl.id), 0))), 0) FROM sales_lines sl JOIN sales_invoices si ON si.id = sl.invoice_id
                     WHERE sl.variant_id = ?1 AND si.status = 'final' AND si.date BETWEEN ?2 AND ?3",
                    params![vid, fmt_date(day - time::Duration::days(30)), fmt_date(day)],
                    |x| x.get(0),
                )?;
                let qty = Qty(l.qty).milli().max(1) as i128;
                let safe = if cost.0 > 0 { retail_domain::pricing::floor_incl(cost, allowance, margin, company.scheme.margin_rate_bps(r.rate_bps)) } else { Paise::ZERO };
                let below = low.iter().any(|b| b.line == i);
                Some((vid, Paise(retail_domain::money::div_round(r.net.0 as i128 * 1000, qty)), safe, below, pos.qty, age, sold_30d))
            }
            _ => None,
        };
        let cost = match (l.variant_id, l.is_service) {
            (Some(vid), false) => stock_out(tx, vid, Qty(l.qty), &mref)?,
            _ => Paise::ZERO,
        };
        cogs += cost;
        if l.is_service {
            service_taxable += r.taxable
        } else {
            goods_taxable += r.taxable
        }
        // A line in a scheduled sale keeps the sale, its version, and its part of the discount;
        // printed bills name the sale beside the item.
        let applied = sales.get(i).and_then(|x| x.applied.as_ref());
        // A line at the customer's list price keeps the list and its part of the discount.
        let list = sales.get(i).and_then(|x| x.list.as_ref());
        let description = l.description.clone();
        tx.execute(
            "INSERT INTO sales_lines(invoice_id, line_no, variant_id, description, hsn, is_service, qty, unit_price, gross, line_discount,
                bill_share, net, taxable, rate_bps, cgst, sgst, igst, rule_code, explanation, cost, campaign_id, campaign_version, campaign_discount,
                price_list_id, price_list_discount)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)",
            params![
                invoice_id, i as i64 + 1, l.variant_id, description, l.hsn, l.is_service, l.qty, l.unit_price, r.gross.0,
                r.line_discount.0, r.bill_discount_share.0, r.net.0, r.taxable.0, r.rate_bps, r.tax.cgst.0, r.tax.sgst.0, r.tax.igst.0,
                r.rule_code.clone().unwrap_or_default(), r.explanation, cost.0,
                applied.map(|a| a.campaign_id), applied.map(|a| a.version), applied.map(|a| a.amount.0).unwrap_or(0),
                list.map(|a| a.list_id), list.map(|a| a.amount.0).unwrap_or(0)
            ],
        )?;
        if let Some((vid, sold_each, safe, below, stock_before, age, sold_30d)) = decision {
            tx.execute(
                "INSERT INTO discount_decisions(line_id, invoice_id, variant_id, listed, sold_each, safe_price, below_safe, approved_by, stock_before, age_days, sold_30d)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![tx.last_insert_rowid(), invoice_id, vid, l.unit_price, sold_each.0, safe.0, below, if below { co.stock_override.as_ref().map(|o| o.owner.id) } else { None }, stock_before.0, age, sold_30d],
            )?;
        }
    }

    let memo = format!("Bill {number}");
    let mut j = Journal::new();
    for (mode, amount) in co.payments.iter().filter(|(_, a)| a.0 > 0) {
        let (account, upi, debit) = match co.tailoring_order_id {
            Some(_) => {
                let (a, u, b) = crate::tailoring_money::money_in(tx, *mode, co.upi_id, *amount, day, "sale", invoice_id, &memo, cashier.id)?;
                (a, u, b.to_string())
            }
            None => {
                let (a, u) = crate::bank::money_account(tx, *mode, co.upi_id, true)?;
                (a.clone(), u, a)
            }
        };
        j.debit(&debit, *amount, &memo);
        crate::bank::record_payment(
            tx,
            &crate::bank::Pay {
                incoming: true,
                party_type: if customer_id.is_some() { "customer" } else { "none" },
                party_id: customer_id,
                mode: *mode,
                account: &account,
                upi_id: upi,
                amount: *amount,
                date: day,
                doc_type: "sale",
                doc_id: invoice_id,
                note: &memo,
                user_id: cashier.id,
                utr: "",
            },
        )?;
    }
    if co.upi_waiting.0 > 0 {
        let upi = match co.upi_id {
            Some(id) => id,
            None => crate::bank::default_upi(tx)?.map(|u| u.id).ok_or_else(|| StoreError::Invalid("Set up the shop's UPI ID in Settings first".into()))?,
        };
        j.debit(acct::UPI_WAITING, co.upi_waiting, &memo);
        tx.execute(
            "INSERT INTO upi_waits(invoice_id, upi_id, amount, left_to_settle, created_at, created_by) VALUES (?1, ?2, ?3, ?3, ?4, ?5)",
            params![invoice_id, upi, co.upi_waiting.0, now_string(), cashier.id],
        )?;
    }
    j.debit(acct::RECEIVABLES, due, &memo);
    j.debit(acct::CUSTOMER_ADVANCES, co.advance_applied, &memo);
    j.credit(acct::SALES, goods_taxable, &memo);
    j.credit(acct::TAILORING_INCOME, service_taxable, &memo);
    j.credit(acct::OUTPUT_CGST, result.totals.cgst, &memo);
    j.credit(acct::OUTPUT_SGST, result.totals.sgst, &memo);
    j.credit(acct::OUTPUT_IGST, result.totals.igst, &memo);
    j.credit(acct::ROUND_OFF, result.totals.round_off, &memo);
    j.debit(acct::COGS, cogs, &memo);
    j.credit(acct::INVENTORY, cogs, &memo);
    let book = if co.tailoring_order_id.is_some() { crate::posting::TAILORING_BOOK } else { crate::posting::SHOP_BOOK };
    crate::posting::post_journal_in(tx, book, day, "sale", invoice_id, &memo, Some(cashier.id), &j)?;

    let waiting = if co.upi_waiting.0 > 0 { format!(" upi_waiting={}", co.upi_waiting.to_plain()) } else { String::new() };
    audit(tx, Some(cashier.id), "sale.finalize", "sale", Some(invoice_id), &format!("{number} total={}{waiting}", total.to_plain()))?;
    if !short.is_empty() {
        let detail: Vec<String> = short.iter().map(|s| format!("variant {} on_hand={} sold={}", s.variant_id, s.on_hand, s.wanted)).collect();
        audit(tx, override_by, "sale.negative_stock_override", "sale", Some(invoice_id), &format!("{} | {}", override_reason, detail.join("; ")))?;
    }
    if !low.is_empty() {
        let detail: Vec<String> = low.iter().map(|l| format!("{} sold {} floor {}", l.name, l.selling.to_plain(), l.floor.to_plain())).collect();
        audit(tx, override_by, "sale.below_floor_override", "sale", Some(invoice_id), &format!("{} | {}", override_reason, detail.join("; ")))?;
    }
    if let Some(d) = over_discount {
        audit(tx, override_by, "sale.discount_override", "sale", Some(invoice_id), &format!("{override_reason} | {d}"))?;
    }
    if let Some(o) = over {
        let limit = format!("owed {} now owes {} limit {}", o.owes_now.to_plain(), o.owes_after.to_plain(), o.limit.to_plain());
        audit(tx, override_by, "sale.credit_limit_override", "sale", Some(invoice_id), &format!("{override_reason} | {limit}"))?;
    }
    Ok(FinalizedSale { invoice_id, number, total, paid, due, was_duplicate: false })
}
