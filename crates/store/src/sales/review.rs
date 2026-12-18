//! Phone decisions apply to one exact checkout. The pending snapshot and authority
//! live only in this process. The audit trail survives a restart, the authority cannot.
use super::*;
use crate::credits::OpenCredit;
use crate::phones::PairedPhone;
use std::time::{Duration, Instant};

pub const LIFETIME: Duration = Duration::from_secs(300);

#[derive(PartialEq, Eq)]
pub struct Quote {
    cashier: User,
    cart: Cart,
    checkout: Checkout,
    prepared: PreparedSale,
    credits: Vec<OpenCredit>,
    margins: Vec<Option<SaleMargin>>,
    allowance: Option<i64>,
}

impl Quote {
    pub fn cart(&self) -> &Cart {
        &self.cart
    }
    pub fn sale(&self) -> &SaleResult {
        &self.prepared.result
    }
    pub fn margins(&self) -> &[Option<SaleMargin>] {
        &self.margins
    }
    pub fn shortfalls(&self) -> &[StockShortfall] {
        &self.prepared.short
    }
    pub fn due(&self) -> Paise {
        self.prepared.due
    }
    pub fn checkout(&self) -> &Checkout {
        &self.checkout
    }
    pub fn charges_gst(&self) -> bool {
        self.prepared.company.scheme.charges_gst()
    }
    pub fn alerts(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(limit) = self
            .allowance
            .filter(|_| self.prepared.over_discount.is_some())
        {
            out.push(format!(
                "{}% off · {}% staff limit",
                crate::people::share_words(discount_share(&self.cart)),
                crate::people::share_words(limit)
            ));
        }
        if !self.prepared.low.is_empty() {
            out.push("Below safe price".into());
        }
        if !self.prepared.short.is_empty() {
            out.push("Short stock".into());
        }
        if let Some(over) = &self.prepared.over {
            out.push(format!(
                "Due {} · Limit {}",
                over.owes_after.format_inr_short(),
                over.limit.format_inr_short()
            ));
        }
        out
    }

    fn detail(&self) -> StoreResult<String> {
        let hash = blake3::hash(&serde_json::to_vec(&self.cart)?);
        let t = &self.sale().totals;
        Ok(format!(
            "{} | {} | {} off | {} | {hash}",
            self.cashier.name,
            t.grand_total,
            t.discount,
            self.alerts().join(", ")
        ))
    }
}

fn quote(conn: &Connection, cashier: &User, cart: &Cart, co: &Checkout) -> StoreResult<Quote> {
    if co.stock_override.is_some()
        || co.tailoring_order_id.is_some()
        || !co.advance_applied.is_zero()
        || co.client_key.is_empty()
    {
        return invalid("Choose a new counter bill");
    }
    let mut checkout = co.clone();
    let mut credits = Vec::new();
    if !cart.credits.is_empty() {
        if has_hand_discount(cart) {
            return invalid("No discounts on exchanges");
        }
        let total = preview_on(conn, cart)?.totals.grand_total;
        let (open, used, left) = crate::credits::plan_use(conn, &cart.credits, total)?;
        if left.0 > 0 && !names_customer(cart) {
            return invalid("Choose the customer for the remaining credit");
        }
        credits = open;
        checkout.advance_applied = used;
    }
    let allowance = if cashier.is_owner() {
        None
    } else {
        Some(crate::people::allowances_of(conn, cashier)?.discount_bps)
    };
    let prepared = assess_sale(
        conn,
        cart,
        &checkout,
        allowance.map(|limit| (limit, cashier.name.as_str())),
    )?;
    let pricing = SalePricing::load(conn)?;
    let mut margins = Vec::with_capacity(cart.lines.len());
    for (l, r) in cart.lines.iter().zip(&prepared.result.lines) {
        margins.push(match l.variant_id {
            Some(id) => pricing.line(l, r, load_position(conn, id)?.unit_cost()),
            None => None,
        });
    }
    Ok(Quote {
        cashier: cashier.clone(),
        cart: cart.clone(),
        checkout,
        prepared,
        credits,
        margins,
        allowance,
    })
}

mod history;
pub use history::{Decision, DecisionReceipt, RecordedLine};

pub struct Grant {
    event_id: i64,
    quote: Quote,
    phone: PairedPhone,
    reason: String,
    until: Instant,
}

impl Grant {
    pub fn cart(&self) -> &Cart {
        self.quote.cart()
    }

    pub fn payable(&self) -> Paise {
        self.quote.sale().totals.grand_total - self.quote.checkout().advance_applied
    }

    pub fn expired(&self) -> bool {
        Instant::now() >= self.until
    }
    pub fn with_qr(&self) -> bool {
        self.quote.checkout.upi_waiting.0 > 0
    }
    pub fn matches(&self, cart: &Cart) -> bool {
        self.quote.cart == *cart
    }
}

impl Store {
    pub fn quote_for_phone(
        &self,
        cashier: &User,
        cart: &Cart,
        co: &Checkout,
    ) -> StoreResult<Quote> {
        quote(self.conn(), cashier, cart, co)
    }

    pub fn log_review(&mut self, q: &Quote, event: &str) -> StoreResult<()> {
        self.tx(|tx| {
            audit(
                tx,
                Some(q.cashier.id),
                "sale.phone_request",
                "sale",
                None,
                &format!("{event} | {}", q.detail()?),
            )
        })
    }

    pub fn decide_review(
        &mut self,
        q: Quote,
        phone: &PairedPhone,
        approve: bool,
        reason: &str,
        until: Instant,
    ) -> StoreResult<Option<Grant>> {
        let reason = reason.trim();
        if reason.is_empty() || reason.chars().count() > 80 || reason.chars().any(char::is_control)
        {
            return invalid("Choose a reason");
        }
        self.tx(|tx| {
            let owner = phone.active_owner(tx)?;
            if Instant::now() >= until || until > Instant::now() + LIFETIME {
                return invalid("Request expired");
            }
            let event = if approve {
                "sale.phone_approved"
            } else {
                "sale.phone_rejected"
            };
            let audit_reason = format!("Owner phone · {} · {reason}", phone.device);
            audit(
                tx,
                Some(owner.id),
                event,
                "sale",
                None,
                &format!("{audit_reason} | {}", q.detail()?),
            )?;
            let event_id = tx.last_insert_rowid();
            history::record(tx, event_id, owner.id, &q, reason)?;
            Ok(approve.then(|| Grant {
                event_id,
                quote: q,
                phone: phone.clone(),
                reason: audit_reason,
                until,
            }))
        })
    }

    /// Consume once, at the till. Recheck the owner, inputs, effective promotions,
    /// costs, tax, stock exceptions, credit limits and tender in the posting transaction.
    pub fn finish_reviewed(
        &mut self,
        cashier: &User,
        cart: &Cart,
        co: &Checkout,
        grant: Grant,
    ) -> StoreResult<FinalizedSale> {
        self.tx(|tx| {
            let owner = grant.phone.active_owner(tx)?;
            if grant.expired() || find_by_key(tx, &co.client_key)?.is_some() {
                return invalid("Approval expired. Ask again.");
            }
            let q = quote(tx, cashier, cart, co)?;
            if q != grant.quote {
                return invalid("Bill changed. Ask again.");
            }
            let mut checkout = q.checkout;
            checkout.stock_override = Some(OwnerOverride {
                owner,
                reason: grant.reason.clone(),
            });
            let sale = write_sale(tx, cashier, cart, &checkout, &q.prepared)?;
            if tx.execute(
                "UPDATE phone_decisions SET invoice_number=?1 WHERE event_id=?2 AND owner_id=?3 AND invoice_number IS NULL",
                params![sale.number, grant.event_id, grant.phone.owner_id],
            )? != 1 {
                return invalid("Approval unavailable. Ask again.");
            }
            // Voluntary requests also need a link to the invoice, even below the staff limit.
            audit(
                tx,
                Some(grant.phone.owner_id),
                "sale.phone_applied",
                "sale",
                Some(sale.invoice_id),
                &grant.reason,
            )?;
            if !q.credits.is_empty() {
                let customer = tx.query_row(
                    "SELECT customer_id FROM sales_invoices WHERE id=?1",
                    [sale.invoice_id],
                    |r| r.get(0),
                )?;
                crate::credits::apply(
                    tx,
                    sale.invoice_id,
                    &q.credits,
                    checkout.advance_applied,
                    customer,
                )?;
            }
            Ok(sale)
        })
    }
}
