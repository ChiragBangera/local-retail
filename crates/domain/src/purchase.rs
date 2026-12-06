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

/// A discount on the whole vendor bill as their bill prints it, besides each line's own (the
/// user, 2026-12-06): a percentage, or rupees off. It comes off the value before GST, as a line
/// discount does, shared over the lines by their value after their own discounts, and GST is
/// worked out on what is left.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum BillDiscount {
    #[default]
    None,
    /// Basis points of the bill's value before GST.
    Percent(i64),
    /// Rupees off the bill's value before GST.
    Amount(Paise),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurchaseLineResult {
    pub gross: Paise,
    /// The line's own discount.
    pub discount: Paise,
    /// The line's part of the discount on the whole bill.
    pub bill_share: Paise,
    pub taxable: Paise,
    pub tax: TaxSplit,
    pub total: Paise,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PurchaseTotals {
    /// The discount on the whole bill, in rupees (already off `taxable`).
    pub bill_discount: Paise,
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
    #[error("The discount on the whole bill must be between 0% and 100%")]
    BadBillDiscount,
    #[error("The discount on the whole bill is more than the bill before GST")]
    BillDiscountTooBig,
}

/// What one piece bought at `price` costs the shop: less the vendor's discount, plus the
/// vendor's GST when the shop cannot claim it back (Composition, or not registered).
pub fn piece_cost(price: Paise, discount_bps: i64, gst_bps: RateBps, claims_gst: bool) -> Paise {
    let net = price - price.mul_bps(discount_bps.clamp(0, 10_000));
    if claims_gst { net } else { net + net.mul_bps(gst_bps.max(0)) }
}

/// Computes a vendor bill. `bill` is the discount on the whole bill, if their bill has one;
/// `round_off` is what the supplier printed (usually under ₹1).
pub fn compute_purchase(
    lines: &[PurchaseLineInput],
    supply: SupplyKind,
    bill: BillDiscount,
    round_off: Paise,
) -> Result<(Vec<PurchaseLineResult>, PurchaseTotals), PurchaseError> {
    // Each line's value after its own discount.
    let mut bases = Vec::with_capacity(lines.len());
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
        bases.push((gross, discount, gross - discount));
    }
    let before: Paise = bases.iter().map(|b| b.2).sum();
    let off = match bill {
        BillDiscount::None => Paise::ZERO,
        BillDiscount::Percent(bps) if (0..=10_000).contains(&bps) => before.mul_bps(bps),
        BillDiscount::Percent(_) => return Err(PurchaseError::BadBillDiscount),
        BillDiscount::Amount(a) if a.is_negative() => return Err(PurchaseError::BadBillDiscount),
        BillDiscount::Amount(a) if a > before => return Err(PurchaseError::BillDiscountTooBig),
        BillDiscount::Amount(a) => a,
    };
    // Shared by value; the paise left over go on the line with the most value.
    let mut shares: Vec<Paise> =
        bases.iter().map(|b| if before.0 > 0 { Paise((off.0 as i128 * b.2.0 as i128 / before.0 as i128) as i64) } else { Paise::ZERO }).collect();
    let left = off - shares.iter().copied().sum::<Paise>();
    if let Some(big) = (0..bases.len()).max_by_key(|&i| (bases[i].2, std::cmp::Reverse(i))) {
        shares[big] += left;
    }
    let mut out = Vec::with_capacity(lines.len());
    let mut t = PurchaseTotals { bill_discount: off, ..Default::default() };
    for ((l, (gross, discount, base)), bill_share) in lines.iter().zip(bases).zip(shares) {
        let taxable = base - bill_share;
        let tax = split_tax(taxable.mul_bps(l.gst_rate_bps), supply);
        let total = taxable + tax.total();
        t.taxable += taxable;
        t.cgst += tax.cgst;
        t.sgst += tax.sgst;
        t.igst += tax.igst;
        out.push(PurchaseLineResult { gross, discount, bill_share, taxable, tax, total });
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
        let (lines, t) = compute_purchase(&[mk(8, 420), mk(12, 420), mk(8, 420), mk(6, 430)], SupplyKind::IntraState, BillDiscount::None, Paise::ZERO).unwrap();
        assert_eq!(lines[0].taxable, Paise::from_rupees(3_360));
        assert_eq!(t.taxable, Paise::from_rupees(14_340));
        assert_eq!(t.tax(), Paise::from_rupees(717));
        assert_eq!(t.cgst, t.sgst);
        assert_eq!(t.total, Paise::from_rupees(15_057));
    }

    #[test]
    fn a_discount_on_the_whole_bill_comes_off_before_gst_shared_by_value() {
        let mk = |q, r, d| PurchaseLineInput { qty: Qty::units(q), rate: Paise::from_rupees(r), discount_bps: d, gst_rate_bps: 500 };
        let lines = [mk(3, 810, 0), mk(3, 810, 0), mk(3, 840, 1_000)];
        // Before GST: 2,430 + 2,430 + 2,268 = 7,128.
        let (plain, p) = compute_purchase(&lines, SupplyKind::IntraState, BillDiscount::None, Paise::ZERO).unwrap();
        assert_eq!(p.taxable, Paise::from_rupees(7_128));
        assert!(plain.iter().all(|l| l.bill_share.is_zero()));

        // 2% off the bill: ₹142.56, GST on what is left.
        let (got, t) = compute_purchase(&lines, SupplyKind::IntraState, BillDiscount::Percent(200), Paise::ZERO).unwrap();
        assert_eq!(t.bill_discount, Paise(14_256));
        assert_eq!(t.taxable, Paise(712_800 - 14_256));
        assert_eq!(got.iter().map(|l| l.bill_share).sum::<Paise>(), t.bill_discount);
        assert_eq!(got[0].bill_share, Paise(4_860));
        assert_eq!(got[2].discount, Paise(25_200), "the line's own discount stays its own");
        assert_eq!(t.tax(), got.iter().map(|l| l.tax.total()).sum::<Paise>());
        assert_eq!(t.tax(), Paise(34_927), "GST line by line on what is left: 119.07 + 119.07 + 111.13");
        assert_eq!(t.total, t.taxable + t.tax());

        // ₹100 off: shared by value, the paise left over on the biggest line, exact in all.
        let (got, t) = compute_purchase(&lines, SupplyKind::IntraState, BillDiscount::Amount(Paise::from_rupees(100)), Paise::ZERO).unwrap();
        assert_eq!(got.iter().map(|l| l.bill_share).sum::<Paise>(), Paise::from_rupees(100));
        assert_eq!(t.taxable, Paise::from_rupees(7_028));
        assert_eq!(got.iter().map(|l| l.taxable).sum::<Paise>(), t.taxable);

        // Not more than the bill, not below 0% or above 100%.
        assert_eq!(compute_purchase(&lines, SupplyKind::IntraState, BillDiscount::Amount(Paise::from_rupees(7_129)), Paise::ZERO), Err(PurchaseError::BillDiscountTooBig));
        assert_eq!(compute_purchase(&lines, SupplyKind::IntraState, BillDiscount::Percent(10_001), Paise::ZERO), Err(PurchaseError::BadBillDiscount));
        assert_eq!(compute_purchase(&lines, SupplyKind::IntraState, BillDiscount::Amount(Paise(-1)), Paise::ZERO), Err(PurchaseError::BadBillDiscount));
        let (all, t) = compute_purchase(&lines, SupplyKind::IntraState, BillDiscount::Percent(10_000), Paise::ZERO).unwrap();
        assert!(t.taxable.is_zero() && t.total.is_zero() && all.iter().all(|l| l.taxable.is_zero()));
    }
}
