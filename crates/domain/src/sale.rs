//! Counter bill math (PRD §11, §12, §17). Pure and deterministic: the same input always
//! produces the same invoice, so preview and finalize can never disagree.

use time::Date;

use crate::gst::{RateBps, SupplyKind, TaxRule, TaxSplit, decide_rate, select_rule, split_tax, taxable_from_inclusive};
use crate::money::{Paise, div_round};
use crate::qty::Qty;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineDiscount {
    None,
    /// Percent in basis points of the line's gross amount (10% = 1000).
    Percent(i64),
    /// Rupee amount off the whole line.
    Amount(Paise),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleLineInput {
    pub hsn: String,
    /// Tax-inclusive price of one unit before any discount.
    pub unit_price: Paise,
    pub qty: Qty,
    pub discount: LineDiscount,
    /// Fixed rate override (bps) for items with no matching rule, e.g. a manually set rate.
    pub rate_override_bps: Option<RateBps>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleInput {
    pub date: Date,
    pub supply: SupplyKind,
    /// False when the shop charges no GST on bills: under the Composition Scheme or not
    /// registered (a bill of supply).
    pub charges_gst: bool,
    pub lines: Vec<SaleLineInput>,
    /// Rupee amount taken off the whole bill, shared across lines in proportion to value.
    pub bill_discount: Paise,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleLineResult {
    pub gross: Paise,
    pub line_discount: Paise,
    pub bill_discount_share: Paise,
    /// Final tax-inclusive amount the customer pays for this line.
    pub net: Paise,
    pub taxable: Paise,
    pub rate_bps: RateBps,
    pub tax: TaxSplit,
    pub rule_code: Option<String>,
    pub explanation: String,
}

impl SaleLineResult {
    pub fn total_discount(&self) -> Paise {
        self.line_discount + self.bill_discount_share
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SaleTotals {
    pub gross: Paise,
    pub discount: Paise,
    pub taxable: Paise,
    pub cgst: Paise,
    pub sgst: Paise,
    pub igst: Paise,
    /// Sum of line nets before rounding.
    pub net: Paise,
    pub round_off: Paise,
    pub grand_total: Paise,
}

impl SaleTotals {
    pub fn tax(&self) -> Paise {
        self.cgst + self.sgst + self.igst
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaleResult {
    pub lines: Vec<SaleLineResult>,
    pub totals: SaleTotals,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SaleError {
    #[error("Line {line}: quantity must be more than zero")]
    BadQuantity { line: usize },
    #[error("Line {line}: price cannot be negative")]
    NegativePrice { line: usize },
    #[error("Line {line}: discount is more than the line amount")]
    DiscountTooLarge { line: usize },
    #[error("Bill discount is more than the bill amount")]
    BillDiscountTooLarge,
    #[error("Line {line}: no GST rate is set up for HSN/SAC {hsn}. Add a tax rule in Settings or set the item's rate.")]
    NoTaxRule { line: usize, hsn: String },
}

/// Shares `total` across `weights` in proportion, exactly (largest remainder method).
/// Ties go to the earlier line so the result is stable.
pub fn allocate(total: Paise, weights: &[Paise]) -> Vec<Paise> {
    let sum: i128 = weights.iter().map(|w| w.0.max(0) as i128).sum();
    if sum == 0 || total.is_zero() {
        return vec![Paise::ZERO; weights.len()];
    }
    let mut shares: Vec<i64> = Vec::with_capacity(weights.len());
    let mut remainders: Vec<(i128, usize)> = Vec::with_capacity(weights.len());
    for (i, w) in weights.iter().enumerate() {
        let exact = total.0 as i128 * w.0.max(0) as i128;
        shares.push((exact / sum) as i64);
        remainders.push((exact % sum, i));
    }
    let mut left = total.0 - shares.iter().sum::<i64>();
    remainders.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let step = left.signum();
    let mut k = 0;
    while left != 0 {
        shares[remainders[k % remainders.len()].1] += step;
        left -= step;
        k += 1;
    }
    shares.into_iter().map(Paise).collect()
}

pub fn compute_sale(input: &SaleInput, rules: &[TaxRule]) -> Result<SaleResult, SaleError> {
    let mut after_line: Vec<Paise> = Vec::with_capacity(input.lines.len());
    let mut grosses = Vec::with_capacity(input.lines.len());
    let mut line_discounts = Vec::with_capacity(input.lines.len());

    for (i, line) in input.lines.iter().enumerate() {
        let n = i + 1;
        if !line.qty.is_positive() {
            return Err(SaleError::BadQuantity { line: n });
        }
        if line.unit_price.is_negative() {
            return Err(SaleError::NegativePrice { line: n });
        }
        let gross = line.qty.times(line.unit_price);
        let disc = match line.discount {
            LineDiscount::None => Paise::ZERO,
            LineDiscount::Percent(bps) => gross.mul_bps(bps),
            LineDiscount::Amount(a) => a,
        };
        if disc.is_negative() || disc > gross {
            return Err(SaleError::DiscountTooLarge { line: n });
        }
        grosses.push(gross);
        line_discounts.push(disc);
        after_line.push(gross - disc);
    }

    let subtotal: Paise = after_line.iter().sum();
    if input.bill_discount.is_negative() || input.bill_discount > subtotal {
        return Err(SaleError::BillDiscountTooLarge);
    }
    let shares = allocate(input.bill_discount, &after_line);

    let mut lines = Vec::with_capacity(input.lines.len());
    let mut totals = SaleTotals::default();
    for (i, line) in input.lines.iter().enumerate() {
        let net = after_line[i] - shares[i];
        let (rate_bps, rule_code, explanation) = if !input.charges_gst {
            (0, None, "No GST on this bill: the shop does not charge GST (Composition Scheme or not registered).".to_string())
        } else if let Some(bps) = line.rate_override_bps {
            (bps, None, format!("{}% set on the item.", crate::gst::pct(bps)))
        } else {
            let rule = select_rule(rules, &line.hsn, input.date)
                .ok_or_else(|| SaleError::NoTaxRule { line: i + 1, hsn: line.hsn.clone() })?;
            let d = decide_rate(rule, net, line.qty);
            (d.rate_bps, Some(d.rule_code), d.explanation)
        };
        let taxable = taxable_from_inclusive(net, rate_bps);
        let tax = split_tax(net - taxable, input.supply);

        totals.gross += grosses[i];
        totals.discount += line_discounts[i] + shares[i];
        totals.taxable += taxable;
        totals.cgst += tax.cgst;
        totals.sgst += tax.sgst;
        totals.igst += tax.igst;
        totals.net += net;

        lines.push(SaleLineResult {
            gross: grosses[i],
            line_discount: line_discounts[i],
            bill_discount_share: shares[i],
            net,
            taxable,
            rate_bps,
            tax,
            rule_code,
            explanation,
        });
    }
    let (grand, round_off) = totals.net.round_to_rupee();
    totals.grand_total = grand;
    totals.round_off = round_off;
    Ok(SaleResult { lines, totals })
}

/// Percent of `part` in `whole`, in basis points, for showing discount rates.
pub fn share_bps(part: Paise, whole: Paise) -> i64 {
    if whole.is_zero() { 0 } else { div_round(part.0 as i128 * 10_000, whole.0 as i128) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gst::default_rules;
    use time::macros::date;

    fn line(hsn: &str, rupees: i64, qty: i64, discount: LineDiscount) -> SaleLineInput {
        SaleLineInput { hsn: hsn.into(), unit_price: Paise::from_rupees(rupees), qty: Qty::units(qty), discount, rate_override_bps: None }
    }

    fn sale(lines: Vec<SaleLineInput>, bill_discount: Paise) -> SaleInput {
        SaleInput { date: date!(2026 - 04 - 15), supply: SupplyKind::IntraState, charges_gst: true, lines, bill_discount }
    }

    #[test]
    fn allocation_is_exact() {
        let s = allocate(Paise(100), &[Paise(1), Paise(1), Paise(1)]);
        assert_eq!(s, vec![Paise(34), Paise(33), Paise(33)]);
        assert_eq!(allocate(Paise(0), &[Paise(5)]), vec![Paise(0)]);
        let s = allocate(Paise(9_999), &[Paise(79_900), Paise(249_900), Paise(1)]);
        assert_eq!(s.iter().sum::<Paise>(), Paise(9_999));
    }

    #[test]
    fn s005_negotiated_ten_percent() {
        // VAR002: 2 x 799 with 10% negotiation discount.
        let r = compute_sale(&sale(vec![line("610910", 799, 2, LineDiscount::Percent(1_000))], Paise::ZERO), &default_rules()).unwrap();
        let l = &r.lines[0];
        assert_eq!(l.gross, Paise(159_800));
        assert_eq!(l.line_discount, Paise(15_980));
        assert_eq!(l.net, Paise(143_820));
        assert_eq!(l.rate_bps, 500);
        assert_eq!(l.taxable + l.tax.total(), l.net);
        assert_eq!(r.totals.grand_total, Paise(143_800));
        assert_eq!(r.totals.round_off, Paise(-20));
    }

    #[test]
    fn s007_discount_crosses_threshold_down() {
        let r = compute_sale(&sale(vec![line("620443", 2_799, 1, LineDiscount::Amount(Paise::from_rupees(350)))], Paise::ZERO), &default_rules()).unwrap();
        assert_eq!(r.lines[0].net, Paise::from_rupees(2_449));
        assert_eq!(r.lines[0].rate_bps, 500);
        let r = compute_sale(&sale(vec![line("620443", 2_799, 1, LineDiscount::None)], Paise::ZERO), &default_rules()).unwrap();
        assert_eq!(r.lines[0].rate_bps, 1_800);
    }

    #[test]
    fn bill_discount_and_mixed_goods_and_service() {
        let r = compute_sale(
            &sale(vec![line("5007", 4_500, 1, LineDiscount::None), line("998821", 600, 1, LineDiscount::None)], Paise::from_rupees(100)),
            &default_rules(),
        )
        .unwrap();
        assert_eq!(r.totals.discount, Paise::from_rupees(100));
        assert_eq!(r.totals.net, Paise::from_rupees(5_000));
        assert!(r.lines.iter().all(|l| l.rate_bps == 500));
        assert_eq!(r.totals.taxable + r.totals.tax(), r.totals.net);
        assert_eq!(r.totals.grand_total, Paise::from_rupees(5_000));
    }

    #[test]
    fn rejects_bad_input() {
        let rules = default_rules();
        assert_eq!(compute_sale(&sale(vec![line("610910", 799, 0, LineDiscount::None)], Paise::ZERO), &rules), Err(SaleError::BadQuantity { line: 1 }));
        assert_eq!(
            compute_sale(&sale(vec![line("610910", 799, 1, LineDiscount::Amount(Paise::from_rupees(800)))], Paise::ZERO), &rules),
            Err(SaleError::DiscountTooLarge { line: 1 })
        );
        assert!(matches!(compute_sale(&sale(vec![line("8471", 100, 1, LineDiscount::None)], Paise::ZERO), &rules), Err(SaleError::NoTaxRule { .. })));
    }

    #[test]
    fn unregistered_shop_charges_no_tax() {
        let mut s = sale(vec![line("610910", 799, 1, LineDiscount::None)], Paise::ZERO);
        s.charges_gst = false;
        let r = compute_sale(&s, &[]).unwrap();
        assert_eq!(r.totals.tax(), Paise::ZERO);
        assert_eq!(r.totals.taxable, Paise::from_rupees(799));
    }
}
