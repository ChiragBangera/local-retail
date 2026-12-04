//! Vendor bill math (PRD §9). Vendor rates are before GST, as printed on supplier bills.

use crate::gst::{RateBps, SupplyKind, TaxSplit, split_tax};
use crate::money::Paise;
use crate::qty::Qty;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseLineInput {
    pub qty: Qty,
    /// Rate per unit before GST.
    pub rate: Paise,
    /// Discount in basis points of qty × rate.
    pub discount_bps: i64,
    pub gst_rate_bps: RateBps,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseLineResult {
    pub gross: Paise,
    pub discount: Paise,
    pub taxable: Paise,
    pub tax: TaxSplit,
    pub total: Paise,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PurchaseTotals {
    pub taxable: Paise,
    pub cgst: Paise,
    pub sgst: Paise,
    pub igst: Paise,
    pub round_off: Paise,
    pub total: Paise,
}

impl PurchaseTotals {
    pub fn tax(&self) -> Paise {
        self.cgst + self.sgst + self.igst
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PurchaseError {
    #[error("Line {0}: quantity must be more than zero")]
    BadQuantity(usize),
    #[error("Line {0}: rate cannot be negative")]
    NegativeRate(usize),
    #[error("Line {0}: discount must be between 0% and 100%")]
    BadDiscount(usize),
    #[error("Line {0}: GST rate must be between 0% and 40%")]
    BadRate(usize),
}

/// What one piece bought at `price` costs the shop: less the vendor's discount, plus the
/// vendor's GST when the shop cannot claim it back (Composition, or not registered).
pub fn piece_cost(price: Paise, discount_bps: i64, gst_bps: RateBps, claims_gst: bool) -> Paise {
    let net = price - price.mul_bps(discount_bps.clamp(0, 10_000));
    if claims_gst { net } else { net + net.mul_bps(gst_bps.max(0)) }
}

/// Computes a vendor bill. `round_off` is what the supplier printed (usually under ₹1).
pub fn compute_purchase(
    lines: &[PurchaseLineInput],
    supply: SupplyKind,
    round_off: Paise,
) -> Result<(Vec<PurchaseLineResult>, PurchaseTotals), PurchaseError> {
    let mut out = Vec::with_capacity(lines.len());
    let mut t = PurchaseTotals::default();
    for (i, l) in lines.iter().enumerate() {
        let n = i + 1;
        if !l.qty.is_positive() {
            return Err(PurchaseError::BadQuantity(n));
        }
        if l.rate.is_negative() {
            return Err(PurchaseError::NegativeRate(n));
        }
        if !(0..=10_000).contains(&l.discount_bps) {
            return Err(PurchaseError::BadDiscount(n));
        }
        if !(0..=4_000).contains(&l.gst_rate_bps) {
            return Err(PurchaseError::BadRate(n));
        }
        let gross = l.qty.times(l.rate);
        let discount = gross.mul_bps(l.discount_bps);
        let taxable = gross - discount;
        let tax = split_tax(taxable.mul_bps(l.gst_rate_bps), supply);
        let total = taxable + tax.total();
        t.taxable += taxable;
        t.cgst += tax.cgst;
        t.sgst += tax.sgst;
        t.igst += tax.igst;
        out.push(PurchaseLineResult { gross, discount, taxable, tax, total });
    }
    t.round_off = round_off;
    t.total = t.taxable + t.tax() + round_off;
    Ok((out, t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_costs_its_price_with_the_gst_the_shop_cannot_claim() {
        let p = Paise::from_rupees(260);
        assert_eq!(piece_cost(p, 0, 500, false), Paise::from_rupees(273));
        assert_eq!(piece_cost(p, 0, 500, true), p);
        assert_eq!(piece_cost(p, 1_000, 500, false), Paise(24_570));
        assert_eq!(piece_cost(Paise::from_rupees(3_000), 0, 1_800, false), Paise::from_rupees(3_540));
    }

    #[test]
    fn pb001_lines() {
        // PBL001..PBL004 from the sample dataset, 5% intra-state.
        let mk = |q, r| PurchaseLineInput { qty: Qty::units(q), rate: Paise::from_rupees(r), discount_bps: 0, gst_rate_bps: 500 };
        let (lines, t) = compute_purchase(&[mk(8, 420), mk(12, 420), mk(8, 420), mk(6, 430)], SupplyKind::IntraState, Paise::ZERO).unwrap();
        assert_eq!(lines[0].taxable, Paise::from_rupees(3_360));
        assert_eq!(t.taxable, Paise::from_rupees(14_340));
        assert_eq!(t.tax(), Paise::from_rupees(717));
        assert_eq!(t.cgst, t.sgst);
        assert_eq!(t.total, Paise::from_rupees(15_057));
    }
}
