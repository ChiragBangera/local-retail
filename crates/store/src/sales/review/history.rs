//! Immutable invoice previews, separate from the in-memory right to finish a sale.
use super::*;

pub struct Decision {
    pub id: i64,
    pub at: String,
    pub cashier: String,
    pub customer: String,
    pub approved: bool,
    pub reason: String,
    pub total: Paise,
    pub invoice_number: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct RecordedLine {
    pub description: String,
    pub qty: i64,
    pub price: i64,
    pub discount: i64,
    pub net: i64,
    pub service: bool,
}

/// Only quantities, amounts in paise and display labels. No contact details,
/// costs, payment identifiers or live authorization tokens.
#[derive(Serialize, Deserialize)]
pub struct DecisionReceipt {
    pub lines: Vec<RecordedLine>,
    pub amounts: Vec<(String, i64)>,
}

pub(super) fn record(
    tx: &Connection,
    event_id: i64,
    owner: i64,
    q: &Quote,
    reason: &str,
) -> StoreResult<()> {
    let lines = q
        .cart()
        .lines
        .iter()
        .zip(&q.sale().lines)
        .map(|(input, result)| RecordedLine {
            description: input.description.clone(),
            qty: input.qty,
            price: input.unit_price,
            discount: result.total_discount().0,
            net: result.net.0,
            service: input.is_service,
        })
        .collect();
    let receipt = DecisionReceipt {
        lines,
        amounts: q.amounts(),
    };
    let customer = q.cart().customer.as_ref().map_or("", |p| p.name.trim());
    tx.execute(
        "INSERT INTO phone_decisions(event_id,owner_id,cashier,customer,total,reason,receipt)
         VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![
            event_id,
            owner,
            q.cashier.name,
            customer,
            q.sale().totals.grand_total.0,
            reason,
            serde_json::to_string(&receipt)?
        ],
    )?;
    Ok(())
}

impl Quote {
    /// The exact same breakdown is used for live approval and history.
    pub fn amounts(&self) -> Vec<(String, i64)> {
        let t = &self.sale().totals;
        let mut rows = vec![];
        let mut add = |label: &str, amount: Paise| {
            if !amount.is_zero() || label == "Total" {
                rows.push((label.to_owned(), amount.0));
            }
        };
        if !t.discount.is_zero() {
            add("Before discount", t.gross);
            add("Discount", -t.discount);
        }
        if self.charges_gst() {
            add("Before GST", t.taxable);
            add("CGST", t.cgst);
            add("SGST", t.sgst);
            add("IGST", t.igst);
        }
        add("Round off", t.round_off);
        add("Total", t.grand_total);
        let co = self.checkout();
        add("Exchange credit", -co.advance_applied);
        for (mode, amount) in &co.payments {
            add(mode.label(), *amount);
        }
        add("UPI waiting", co.upi_waiting);
        add("Due", self.due());
        rows
    }
}

fn decision(row: &rusqlite::Row<'_>) -> rusqlite::Result<Decision> {
    Ok(Decision {
        id: row.get(0)?,
        at: row.get(1)?,
        cashier: row.get(2)?,
        customer: row.get(3)?,
        approved: row.get(4)?,
        reason: row.get(5)?,
        total: Paise(row.get(6)?),
        invoice_number: row.get(7)?,
    })
}

const FIELDS: &str = "d.event_id, e.at, d.cashier, d.customer,
    e.action='sale.phone_approved', d.reason, d.total, d.invoice_number";

impl Store {
    /// Cursor pagination keeps the list stable if a new decision arrives.
    /// Read summaries only, even when a receipt contains hundreds of lines.
    pub fn phone_decisions(
        &self,
        phone: &PairedPhone,
        before: Option<i64>,
    ) -> StoreResult<Vec<Decision>> {
        let owner = phone.active_owner(self.conn())?;
        let mut query = self.conn().prepare(&format!(
            "SELECT {FIELDS} FROM phone_decisions d JOIN audit_events e ON e.id=d.event_id
             WHERE d.owner_id=?1 AND d.event_id < ?2 ORDER BY d.event_id DESC LIMIT 31"
        ))?;
        Ok(query
            .query_map(params![owner.id, before.unwrap_or(i64::MAX)], decision)?
            .collect::<Result<Vec<_>, _>>()?)
    }

    pub fn phone_decision(
        &self,
        phone: &PairedPhone,
        id: i64,
    ) -> StoreResult<Option<(Decision, DecisionReceipt)>> {
        let owner = phone.active_owner(self.conn())?;
        let row = self.conn().query_row(
            &format!("SELECT {FIELDS}, d.receipt FROM phone_decisions d JOIN audit_events e ON e.id=d.event_id
                      WHERE d.owner_id=?1 AND d.event_id=?2"),
            params![owner.id, id],
            |row| Ok((decision(row)?, row.get::<_, String>(8)?)),
        ).optional()?;
        row.map(|(d, receipt)| Ok((d, serde_json::from_str(&receipt)?)))
            .transpose()
    }
}
