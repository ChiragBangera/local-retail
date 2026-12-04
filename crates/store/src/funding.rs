//! Vendor-funded sales (Promotion PRD §6, §9, §19 "campaign costs and vendor reimbursements";
//! built 2026-11-21). A sale may name a vendor who pays a share of what the sale takes off, up
//! to an amount for the whole sale. Nothing is counted until the owner claims it:
//!
//! - What the vendor owes is worked out from the bills: each line the sale went on gives its
//!   sale discount, less the share of it on pieces that came back, times the share named in
//!   the version of the sale that line used. The sale's limit (as it stands now) caps it.
//! - Claim from vendor takes what is owed and not yet claimed off what the shop owes the
//!   vendor (Vendor dues down, "Vendor support for sales" up), with a number of its own, on
//!   the vendor's statement and dues.
//! - The vendor's money is never counted towards the safe price: a piece in the sale stays at
//!   or above its safe price without it, as the vendor may not pay.

use retail_domain::Paise;
use retail_domain::accounting::{Journal, acct};
use retail_domain::money::div_round;
use rusqlite::{Connection, params};

use crate::clock::{now_string, today};
use crate::posting::{audit, next_number, post_journal};
use crate::setup::{User, require_owner};
use crate::{Store, StoreError, StoreResult, invalid};

/// What a vendor pays towards a sale and where it stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaleFunding {
    pub vendor_id: i64,
    pub vendor: String,
    /// The share in the sale's latest version, and its limit (zero for none).
    pub share_bps: i64,
    pub cap: Paise,
    /// The vendor's part of the sale's discount so far, after returns and the limit.
    pub owed: Paise,
    pub claimed: Paise,
}

impl SaleFunding {
    pub fn to_claim(&self) -> Paise {
        (self.owed - self.claimed).max(Paise::ZERO)
    }
}

/// The vendor's part of sale `id`, before the limit: each line's sale discount less the part
/// on pieces returned, times its version's share, for lines whose version names `vendor_id`.
fn owed_before_cap(conn: &Connection, id: i64, vendor_id: i64) -> StoreResult<Paise> {
    let mut st = conn.prepare(
        "SELECT l.campaign_discount, l.qty, COALESCE((SELECT SUM(r.qty) FROM sales_return_lines r WHERE r.invoice_line_id = l.id), 0), v.vendor_share_bps
         FROM sales_lines l JOIN sales_invoices i ON i.id = l.invoice_id
         JOIN campaign_versions v ON v.campaign_id = l.campaign_id AND v.version = l.campaign_version
         WHERE l.campaign_id = ?1 AND i.status = 'final' AND v.vendor_id = ?2 AND l.campaign_discount > 0",
    )?;
    let rows = st.query_map(params![id, vendor_id], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?)))?;
    let mut total = 0i128;
    for row in rows {
        let (off, qty, back, share) = row?;
        let kept = if qty > 0 { off as i128 * (qty - back).max(0) as i128 / qty as i128 } else { 0 };
        total += kept * share as i128;
    }
    Ok(Paise(div_round(total, 10_000)))
}

impl Store {
    /// What the vendor pays towards sale `id`, when the sale names one.
    pub fn sale_funding(&self, id: i64) -> StoreResult<Option<SaleFunding>> {
        let c = self.conn();
        let sale = crate::campaigns::load_campaign(c, id)?;
        let Some(v) = sale.terms.plan.vendor else { return Ok(None) };
        let vendor: String = c.query_row("SELECT name FROM vendors WHERE id = ?1", [v.vendor_id], |r| r.get(0))?;
        let mut owed = owed_before_cap(c, id, v.vendor_id)?;
        if v.cap.0 > 0 {
            owed = owed.min(v.cap);
        }
        let claimed: i64 = c.query_row("SELECT COALESCE(SUM(amount), 0) FROM sale_funding_claims WHERE campaign_id = ?1 AND vendor_id = ?2", params![id, v.vendor_id], |r| r.get(0))?;
        Ok(Some(SaleFunding { vendor_id: v.vendor_id, vendor, share_bps: v.share_bps, cap: v.cap, owed, claimed: Paise(claimed) }))
    }

    /// Claims what the vendor owes for sale `id` and has not been claimed (owner only): taken
    /// off what the shop owes them. Returns the claim's number.
    pub fn claim_sale_funding(&mut self, owner: &User, id: i64, note: &str) -> StoreResult<String> {
        require_owner(owner)?;
        let f = self.sale_funding(id)?.ok_or_else(|| StoreError::Invalid("This sale has no vendor paying part of it".into()))?;
        let amount = f.to_claim();
        if amount.0 <= 0 {
            return invalid(format!("Nothing to claim from {} yet", f.vendor));
        }
        let name = crate::campaigns::load_campaign(self.conn(), id)?.terms.name;
        let note = note.split_whitespace().collect::<Vec<_>>().join(" ");
        self.tx(|tx| {
            let day = today();
            let (number, _) = next_number(tx, "sale_funding", "VS", day)?;
            tx.execute(
                "INSERT INTO sale_funding_claims(number, campaign_id, vendor_id, date, amount, note, created_at, created_by) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![number, id, f.vendor_id, crate::clock::fmt_date(day), amount.0, note, now_string(), owner.id],
            )?;
            let cid = tx.last_insert_rowid();
            let mut j = Journal::default();
            j.debit(acct::PAYABLES, amount, &format!("{} pays part of the {name}", f.vendor));
            j.credit(acct::VENDOR_SUPPORT, amount, &format!("{number} {name}"));
            post_journal(tx, day, "sale_funding", cid, &format!("Sale support {number} from {} for the {name}", f.vendor), Some(owner.id), &j)?;
            audit(tx, Some(owner.id), "claim_sale_funding", "sale", Some(id), &format!("{number} {}", amount.to_plain()))?;
            Ok(number)
        })
    }
}
