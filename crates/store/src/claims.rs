//! Vendor quality claims (Returns PRD §11.2): a defective piece, usually one a customer
//! brought back, is claimed from the vendor it came from. The claim is traced to the vendor
//! bill the item came on when the owner knows it, and waits ("Waiting for the vendor" among
//! the held items) without moving any money. When the vendor answers:
//!
//! - they take it back: a debit note at the bill's rate with its GST, so the shop owes them
//!   less or they refund; the piece leaves Stock held;
//! - they send a new piece instead: it comes into sellable stock at the defective piece's
//!   cost, so nothing is gained or lost;
//! - they refuse: the piece goes back among the held items as damaged, for the owner to
//!   write off or sell as seconds.
//!
//! Nothing is credited before one of these is recorded.

use retail_domain::accounting::{Journal, PaymentMode, acct};
use retail_domain::{Paise, Qty};
use rusqlite::{OptionalExtension, params};

use crate::clock::{now_string, parse_date, today};
use crate::held::{HeldState, load_held, record_move, take_held};
use crate::posting::{MovementRef, audit, next_number, post_journal, stock_in};
use crate::purchase::{PurchaseReturnLine, debit_note_tx};
use crate::setup::{User, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

/// Where a claim can go: a posted vendor bill that had the item, or a vendor whose bill is
/// not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimSource {
    pub vendor_id: i64,
    pub vendor: String,
    pub bill_id: Option<i64>,
    /// "Metro Apparel · bill MA-1 of 12 Nov 2026 · 10 at ₹520.00", or "Metro Apparel (bill not known)".
    pub label: String,
    /// The bill's rate for one piece after its discount, before GST, and its GST rate.
    pub rate: Paise,
    pub gst_rate_bps: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendorClaim {
    pub id: i64,
    pub number: String,
    pub vendor_id: i64,
    pub vendor: String,
    pub bill_id: Option<i64>,
    /// The vendor's bill number and date, when known.
    pub bill: String,
    pub variant_id: i64,
    pub item: String,
    pub qty: Qty,
    pub value: Paise,
    pub held_id: i64,
    pub problem: String,
    /// open, debit_note, replaced, or rejected.
    pub status: String,
    pub opened_at: String,
    pub resolved_at: Option<String>,
    pub resolution_note: String,
    pub debit_note: String,
    /// Days since it was opened (to today, or to when it was settled).
    pub days: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// The vendor takes the pieces back: a debit note at this rate per piece before GST.
    /// `refund` is how they paid it back; `None` takes it off what the shop owes them.
    DebitNote { rate: Paise, gst_rate_bps: i64, refund: Option<PaymentMode> },
    /// The vendor sends new pieces instead.
    Replaced,
    /// The vendor refuses; the pieces go back to the held items as damaged.
    Refused,
}

const SELECT: &str = "SELECT c.id, c.number, c.vendor_id, v.name, c.bill_id,
        COALESCE((SELECT b.supplier_bill_no || ' of ' || b.bill_date FROM purchase_bills b WHERE b.id = c.bill_id), ''),
        c.variant_id, p.name || CASE WHEN va.size != '' THEN ' · ' || va.size ELSE '' END || CASE WHEN va.color != '' THEN ' · ' || va.color ELSE '' END,
        c.qty, c.value, c.held_id, c.problem, c.status, c.opened_at, c.resolved_at, c.resolution_note,
        COALESCE((SELECT r.number FROM purchase_returns r WHERE r.id = c.purchase_return_id), '')
    FROM vendor_claims c JOIN vendors v ON v.id = c.vendor_id JOIN variants va ON va.id = c.variant_id JOIN products p ON p.id = va.product_id";

fn map(r: &rusqlite::Row) -> rusqlite::Result<VendorClaim> {
    let opened_at: String = r.get(13)?;
    let resolved_at: Option<String> = r.get(14)?;
    let day = |s: &str| parse_date(s.get(..10).unwrap_or("")).ok();
    let end = resolved_at.as_deref().and_then(day).unwrap_or_else(today);
    let days = day(&opened_at).map(|d| (end - d).whole_days()).unwrap_or(0);
    let bill: String = r.get(5)?;
    let bill = match bill.rsplit_once(" of ") {
        Some((no, d)) => format!("{no} of {}", parse_date(d).map(crate::clock::display_date).unwrap_or_else(|_| d.to_string())),
        None => bill,
    };
    Ok(VendorClaim {
        id: r.get(0)?,
        number: r.get(1)?,
        vendor_id: r.get(2)?,
        vendor: r.get(3)?,
        bill_id: r.get(4)?,
        bill,
        variant_id: r.get(6)?,
        item: r.get(7)?,
        qty: Qty(r.get(8)?),
        value: Paise(r.get(9)?),
        held_id: r.get(10)?,
        problem: r.get(11)?,
        status: r.get(12)?,
        opened_at,
        resolved_at,
        resolution_note: r.get(15)?,
        debit_note: r.get(16)?,
        days,
    })
}

impl Store {
    /// The vendor bills that had this item (newest first), then every other vendor with the
    /// bill not known.
    pub fn claim_sources(&self, variant_id: i64) -> StoreResult<Vec<ClaimSource>> {
        let mut st = self.conn().prepare(
            "SELECT b.vendor_id, v.name, b.id, b.supplier_bill_no, b.bill_date, l.qty, l.rate, l.discount_bps, l.gst_rate_bps
             FROM purchase_lines l JOIN purchase_bills b ON b.id = l.bill_id JOIN vendors v ON v.id = b.vendor_id
             WHERE l.variant_id = ?1 AND b.status = 'posted' ORDER BY b.bill_date DESC, b.id DESC",
        )?;
        let mut out: Vec<ClaimSource> = st
            .query_map([variant_id], |r| {
                let rate = Paise(r.get(6)?);
                let after = rate - rate.mul_bps(r.get(7)?);
                let date: String = r.get(4)?;
                let qty = Qty(r.get(5)?);
                Ok(ClaimSource {
                    vendor_id: r.get(0)?,
                    vendor: r.get(1)?,
                    bill_id: Some(r.get(2)?),
                    label: format!(
                        "{} · bill {} of {} · {} at {}",
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(3)?,
                        parse_date(&date).map(crate::clock::display_date).unwrap_or(date),
                        qty,
                        after.format_inr()
                    ),
                    rate: after,
                    gst_rate_bps: r.get(8)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        let last = self.last_purchase_rate(variant_id)?;
        let mut vs = self.conn().prepare("SELECT id, name FROM vendors WHERE active = 1 ORDER BY name")?;
        let vendors: Vec<(i64, String)> = vs.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
        for (id, name) in vendors {
            out.push(ClaimSource {
                vendor_id: id,
                vendor: name.clone(),
                bill_id: None,
                label: format!("{name} (bill not known)"),
                rate: last.map(|l| l.0).unwrap_or_default(),
                gst_rate_bps: last.map(|l| l.1).unwrap_or(500),
            });
        }
        Ok(out)
    }

    /// Claims the held pieces from the vendor: they wait as "Waiting for the vendor" until
    /// the vendor answers. No money moves.
    pub fn open_vendor_claim(&mut self, owner: &User, held_id: i64, qty: Qty, vendor_id: i64, bill_id: Option<i64>, problem: &str) -> StoreResult<String> {
        require_owner(owner)?;
        let h = load_held(self.conn(), held_id)?;
        if h.state == HeldState::Vendor {
            return invalid("These pieces are already waiting for the vendor");
        }
        let problem = problem.trim().to_string();
        if problem.is_empty() {
            return invalid("Say what is wrong with it, for the vendor");
        }
        let vendor: Option<String> = self.conn().query_row("SELECT name FROM vendors WHERE id = ?1", [vendor_id], |r| r.get(0)).optional()?;
        let vendor = vendor.ok_or_else(|| StoreError::NotFound("Vendor".into()))?;
        if let Some(b) = bill_id {
            let ok: bool = self.conn().query_row(
                "SELECT EXISTS(SELECT 1 FROM purchase_bills b JOIN purchase_lines l ON l.bill_id = b.id WHERE b.id = ?1 AND b.vendor_id = ?2 AND b.status = 'posted' AND l.variant_id = ?3)",
                params![b, vendor_id, h.variant_id],
                |r| r.get(0),
            )?;
            if !ok {
                return invalid(format!("That bill is not a posted bill from {vendor} with this item"));
            }
        }
        let day = today();
        self.tx(|tx| {
            let (id, value) = take_held(tx, &h, qty)?;
            tx.execute("UPDATE held_stock SET state = 'vendor' WHERE id = ?1", [id])?;
            let (number, _) = next_number(tx, "vendor_claim", "VC", day)?;
            tx.execute(
                "INSERT INTO vendor_claims(number, vendor_id, bill_id, variant_id, qty, value, held_id, problem, opened_at, opened_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![number, vendor_id, bill_id, h.variant_id, qty.0, value.0, id, problem, now_string(), owner.id],
            )?;
            let cid = tx.last_insert_rowid();
            record_move(tx, id, owner, "vendor_claim", h.state, "vendor", qty, value, Paise::ZERO, &format!("{number}: {problem}"))?;
            audit(tx, Some(owner.id), "vendor_claim.open", "vendor_claim", Some(cid), &format!("{number} {vendor}: {} {} ({}) {problem}", qty, h.name, value.format_inr()))?;
            Ok(number)
        })
    }

    /// Claims, newest first; only the ones still waiting with `open_only`.
    pub fn vendor_claims(&self, open_only: bool) -> StoreResult<Vec<VendorClaim>> {
        let filter = if open_only { " WHERE c.status = 'open'" } else { "" };
        let mut st = self.conn().prepare(&format!("{SELECT}{filter} ORDER BY c.id DESC"))?;
        let rows = st.query_map([], map)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn vendor_claim(&self, id: i64) -> StoreResult<VendorClaim> {
        self.conn().query_row(&format!("{SELECT} WHERE c.id = ?1"), [id], map).optional()?.ok_or_else(|| StoreError::NotFound("Claim".into()))
    }

    /// Records the vendor's answer (see the module notes).
    pub fn resolve_vendor_claim(&mut self, owner: &User, claim_id: i64, outcome: ClaimOutcome, note: &str) -> StoreResult<String> {
        require_owner(owner)?;
        let c = self.vendor_claim(claim_id)?;
        if c.status != "open" {
            return invalid(format!("Claim {} was already settled", c.number));
        }
        let h = load_held(self.conn(), c.held_id)?;
        let note = note.trim().to_string();
        let day = today();
        match outcome {
            ClaimOutcome::DebitNote { rate, gst_rate_bps, refund } => {
                if rate.0 <= 0 {
                    return invalid("Type the rate the vendor credits for one piece, before GST");
                }
                let lines = [PurchaseReturnLine { variant_id: c.variant_id, qty: c.qty, rate, gst_rate_bps }];
                let (results, totals) = self.debit_note_totals(c.vendor_id, &lines)?;
                if refund.is_none() {
                    let payable = self.vendor(c.vendor_id)?.payable;
                    if totals.total > payable {
                        return invalid(format!("You owe {} only {}, less than {}. Choose that they refunded the money", c.vendor, payable.format_inr(), totals.total.format_inr()));
                    }
                }
                let reason = format!("Claim {}: {}", c.number, c.problem);
                self.tx(|tx| {
                    let dn = debit_note_tx(tx, owner, c.vendor_id, &lines, &reason, refund, &results, &totals, Some(h.value))?;
                    tx.execute("UPDATE held_stock SET resolved_at = ?1, resolution = 'vendor_return' WHERE id = ?2", params![now_string(), h.id])?;
                    record_move(tx, h.id, owner, "vendor_return", h.state, "", h.qty, h.value, Paise::ZERO, &format!("{} {}", dn.number, note))?;
                    tx.execute(
                        "UPDATE vendor_claims SET status = 'debit_note', resolved_at = ?1, resolved_by = ?2, resolution_note = ?3, purchase_return_id = ?4 WHERE id = ?5",
                        params![now_string(), owner.id, note, dn.id, c.id],
                    )?;
                    audit(tx, Some(owner.id), "vendor_claim.debit_note", "vendor_claim", Some(c.id), &format!("{} taken back: {} for {}", c.number, dn.number, dn.total.format_inr()))?;
                    Ok(format!("{} took it back: debit note {} for {}", c.vendor, dn.number, dn.total.format_inr()))
                })
            }
            ClaimOutcome::Replaced => self.tx(|tx| {
                let memo = format!("New piece from {} for claim {}", c.vendor, c.number);
                let mref = MovementRef { kind: "claim_replacement", doc_type: "vendor_claim", doc_id: c.id, user_id: Some(owner.id), reason: &memo };
                let residual = stock_in(tx, c.variant_id, h.qty, h.value, &mref)?;
                let mut j = Journal::new();
                j.debit(acct::INVENTORY, h.value - residual, &memo).debit(acct::STOCK_ADJUSTMENT, residual, &memo).credit(acct::STOCK_HELD, h.value, &memo);
                if !h.value.is_zero() {
                    post_journal(tx, day, "vendor_claim", c.id, &memo, Some(owner.id), &j)?;
                }
                tx.execute("UPDATE held_stock SET resolved_at = ?1, resolution = 'replaced' WHERE id = ?2", params![now_string(), h.id])?;
                record_move(tx, h.id, owner, "replaced", h.state, "", h.qty, h.value, h.value, &note)?;
                tx.execute("UPDATE vendor_claims SET status = 'replaced', resolved_at = ?1, resolved_by = ?2, resolution_note = ?3 WHERE id = ?4", params![now_string(), owner.id, note, c.id])?;
                audit(tx, Some(owner.id), "vendor_claim.replaced", "vendor_claim", Some(c.id), &format!("{}: {} new from {}", c.number, h.qty, c.vendor))?;
                Ok(format!("{} sent {} new; on sale now", c.vendor, h.qty))
            }),
            ClaimOutcome::Refused => {
                if note.is_empty() {
                    return invalid("Say what the vendor said");
                }
                self.tx(|tx| {
                    tx.execute("UPDATE held_stock SET state = 'damaged' WHERE id = ?1", [h.id])?;
                    record_move(tx, h.id, owner, "move", h.state, "damaged", h.qty, h.value, Paise::ZERO, &format!("{} refused: {note}", c.vendor))?;
                    tx.execute("UPDATE vendor_claims SET status = 'rejected', resolved_at = ?1, resolved_by = ?2, resolution_note = ?3 WHERE id = ?4", params![now_string(), owner.id, note, c.id])?;
                    audit(tx, Some(owner.id), "vendor_claim.refused", "vendor_claim", Some(c.id), &format!("{} refused by {}: {note}", c.number, c.vendor))?;
                    Ok(format!("{} refused; the piece is back among the held items as damaged", c.vendor))
                })
            }
        }
    }
}
