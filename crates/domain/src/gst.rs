//! Effective-dated GST rules (PRD §17). Rates are configuration, never hardcoded law.
//!
//! Shop prices are tax-inclusive. A rule picks the rate from the HSN/SAC code and the
//! sale date; apparel rules additionally depend on the per-piece taxable value.

use time::Date;
use time::macros::date;

use crate::money::{Paise, div_round};
use crate::qty::Qty;

/// Rate in basis points: 5% = 500.
pub type RateBps = i64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RateSlab {
    /// One rate regardless of value.
    Flat { rate_bps: RateBps },
    /// Rate depends on the taxable value of one piece (apparel, PRD §17).
    PerPieceThreshold {
        threshold: Paise,
        rate_at_or_below_bps: RateBps,
        rate_above_bps: RateBps,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaxRule {
    pub code: String,
    pub name: String,
    /// HSN/SAC prefixes this rule covers, e.g. `["61", "62"]`. Longest match wins.
    pub hsn_prefixes: Vec<String>,
    pub effective_from: Date,
    pub effective_to: Option<Date>,
    pub slab: RateSlab,
    /// Plain-language source note shown in explanations and settings.
    pub note: String,
}

impl TaxRule {
    pub fn is_effective_on(&self, day: Date) -> bool {
        day >= self.effective_from && self.effective_to.is_none_or(|to| day <= to)
    }

    /// Length of the longest prefix of `hsn` this rule covers, if any.
    pub fn match_len(&self, hsn: &str) -> Option<usize> {
        let hsn = hsn.trim();
        self.hsn_prefixes
            .iter()
            .filter(|p| !p.is_empty() && hsn.starts_with(p.as_str()))
            .map(|p| p.len())
            .max()
    }
}

/// Default rules seeded for a new apparel/saree/tailoring company. All are editable and
/// must be confirmed with the shop's accountant before release (PRD §17).
pub fn default_rules() -> Vec<TaxRule> {
    let from = date!(2025 - 09 - 22);
    vec![
        TaxRule {
            code: "APPAREL_2025".into(),
            name: "Readymade garments (Chapters 61, 62)".into(),
            hsn_prefixes: vec!["61".into(), "62".into()],
            effective_from: from,
            effective_to: None,
            slab: RateSlab::PerPieceThreshold {
                threshold: Paise::from_rupees(2_500),
                rate_at_or_below_bps: 500,
                rate_above_bps: 1_800,
            },
            note: "5% when one piece's sale value is up to ₹2,500, 18% above (Notification 9/2025-CT(R)). Confirm with your accountant.".into(),
        },
        TaxRule {
            code: "FABRIC_2025".into(),
            name: "Fabric and unstitched sarees (Chapters 50–55)".into(),
            hsn_prefixes: ["50", "51", "52", "53", "54", "55"].map(String::from).to_vec(),
            effective_from: from,
            effective_to: None,
            slab: RateSlab::Flat { rate_bps: 500 },
            note: "5% at any price for woven fabric and unstitched sarees. Confirm with your accountant.".into(),
        },
        TaxRule {
            code: "MADEUPS_2025".into(),
            name: "Made-up textiles, shawls, dupattas (Chapter 63)".into(),
            hsn_prefixes: vec!["63".into()],
            effective_from: from,
            effective_to: None,
            slab: RateSlab::PerPieceThreshold {
                threshold: Paise::from_rupees(2_500),
                rate_at_or_below_bps: 500,
                rate_above_bps: 1_800,
            },
            note: "Treated like garments: 5% up to ₹2,500 per piece, 18% above. Confirm with your accountant.".into(),
        },
        TaxRule {
            code: "TAILORING_2025".into(),
            name: "Tailoring and stitching services (SAC 9988)".into(),
            hsn_prefixes: vec!["9988".into()],
            effective_from: from,
            effective_to: None,
            slab: RateSlab::Flat { rate_bps: 500 },
            note: "5% on stitching charges. Confirm with your accountant.".into(),
        },
    ]
}

/// Picks the rule for an HSN/SAC code on a date: effective rules only, longest prefix wins,
/// newer `effective_from` breaks ties.
pub fn select_rule<'a>(rules: &'a [TaxRule], hsn: &str, day: Date) -> Option<&'a TaxRule> {
    rules
        .iter()
        .filter(|r| r.is_effective_on(day))
        .filter_map(|r| r.match_len(hsn).map(|len| (len, r)))
        .max_by(|(la, ra), (lb, rb)| la.cmp(lb).then(ra.effective_from.cmp(&rb.effective_from)))
        .map(|(_, r)| r)
}

/// The GST a vendor charges on one piece bought at `price` before GST, by the item's HSN code
/// on `day`: the rate for that value where it depends on it (garments up to ₹2,500 a piece);
/// 5% when no rule matches.
pub fn purchase_rate_bps(rules: &[TaxRule], hsn: &str, day: Date, price: Paise) -> RateBps {
    match select_rule(rules, hsn, day).map(|r| &r.slab) {
        Some(RateSlab::Flat { rate_bps }) => *rate_bps,
        Some(RateSlab::PerPieceThreshold { threshold, rate_at_or_below_bps, rate_above_bps }) => {
            if price <= *threshold { *rate_at_or_below_bps } else { *rate_above_bps }
        }
        None => 500,
    }
}

/// Taxable value inside a tax-inclusive amount.
pub fn taxable_from_inclusive(inclusive: Paise, rate_bps: RateBps) -> Paise {
    Paise(div_round(inclusive.0 as i128 * 10_000, 10_000 + rate_bps as i128))
}

/// The rate decision for one line and a plain-language explanation of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateDecision {
    pub rate_bps: RateBps,
    pub rule_code: String,
    pub explanation: String,
}

/// Decides the rate for a line whose final tax-inclusive amount is `net_inclusive` for `qty`.
///
/// For a per-piece threshold the per-piece taxable value at the lower rate is compared with
/// the threshold: if it fits, the lower rate applies, otherwise the higher one.
pub fn decide_rate(rule: &TaxRule, net_inclusive: Paise, qty: Qty) -> RateDecision {
    match rule.slab {
        RateSlab::Flat { rate_bps } => RateDecision {
            rate_bps,
            rule_code: rule.code.clone(),
            explanation: format!("{}: {}% at any price.", rule.name, pct(rate_bps)),
        },
        RateSlab::PerPieceThreshold { threshold, rate_at_or_below_bps: low, rate_above_bps: high } => {
            let pieces_milli = qty.milli().max(1) as i128;
            // per-piece taxable at low rate = net * 1000 / qty * 10000 / (10000 + low)
            let lhs = net_inclusive.0 as i128 * 1000 * 10_000;
            let rhs = threshold.0 as i128 * pieces_milli * (10_000 + low as i128);
            let per_piece_inclusive = Paise(div_round(net_inclusive.0 as i128 * 1000, pieces_milli));
            if lhs <= rhs {
                let per_piece_taxable = taxable_from_inclusive(per_piece_inclusive, low);
                RateDecision {
                    rate_bps: low,
                    rule_code: rule.code.clone(),
                    explanation: format!(
                        "One piece sells for {} ({} before tax), which is within {}, so {}% applies.",
                        per_piece_inclusive.format_inr(),
                        per_piece_taxable.format_inr(),
                        threshold.format_inr(),
                        pct(low)
                    ),
                }
            } else {
                RateDecision {
                    rate_bps: high,
                    rule_code: rule.code.clone(),
                    explanation: format!(
                        "One piece sells for {}, more than {} before tax, so {}% applies.",
                        per_piece_inclusive.format_inr(),
                        threshold.format_inr(),
                        pct(high)
                    ),
                }
            }
        }
    }
}

/// `500` -> `5`, `250` -> `2.5`.
/// How the shop is registered under GST (PRD §17, GST Composition module): it decides whether
/// bills carry tax.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GstScheme {
    /// GST on every bill (a tax invoice); input credit on purchases.
    #[default]
    Regular,
    /// The Composition Scheme: no tax on bills (a bill of supply with the composition
    /// declaration), 1% of turnover paid quarterly from the shop's own pocket (CMP-08), no
    /// input credit.
    Composition,
    /// Not registered: no tax on bills, no GSTIN, no input credit.
    Unregistered,
}

impl GstScheme {
    pub fn as_str(self) -> &'static str {
        match self {
            GstScheme::Regular => "regular",
            GstScheme::Composition => "composition",
            GstScheme::Unregistered => "none",
        }
    }

    pub fn parse(s: &str) -> GstScheme {
        match s.trim() {
            "composition" => GstScheme::Composition,
            "none" => GstScheme::Unregistered,
            _ => GstScheme::Regular,
        }
    }

    /// Whether bills charge GST and purchases give input credit.
    pub fn charges_gst(self) -> bool {
        self == GstScheme::Regular
    }

    /// Whether the shop has a GSTIN to print.
    pub fn registered(self) -> bool {
        self != GstScheme::Unregistered
    }

    /// The share of a selling price that is not the shop's, for margins and safe prices: the
    /// bill's GST under Regular; the 1% composition tax under Composition (paid quarterly
    /// from the shop's own pocket); nothing when not registered.
    pub fn margin_rate_bps(self, gst_bps: RateBps) -> RateBps {
        match self {
            GstScheme::Regular => gst_bps,
            GstScheme::Composition => COMPOSITION_TAX_BPS,
            GstScheme::Unregistered => 0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            GstScheme::Regular => "Regular (GST on bills)",
            GstScheme::Composition => "Composition (no GST on bills, 1% paid quarterly)",
            GstScheme::Unregistered => "Not registered for GST",
        }
    }
}

/// A composition trader's tax: 1% of the turnover of taxable supplies (0.5% CGST + 0.5% SGST),
/// paid quarterly with CMP-08.
pub const COMPOSITION_TAX_BPS: RateBps = 100;

/// The words a composition shop prints at the top of every bill (CGST Rule 5(1)).
pub const COMPOSITION_DECLARATION: &str = "COMPOSITION TAXABLE PERSON, NOT ELIGIBLE TO COLLECT TAX ON SUPPLIES";

pub fn pct(bps: RateBps) -> String {
    if bps % 100 == 0 {
        (bps / 100).to_string()
    } else {
        let s = format!("{}.{:02}", bps / 100, bps % 100);
        s.trim_end_matches('0').to_string()
    }
}

/// Whether the buyer is in the shop's state (CGST+SGST) or another state (IGST).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupplyKind {
    IntraState,
    InterState,
}

impl SupplyKind {
    /// Compares two-digit GST state codes. Unknown customer state means a local counter sale.
    pub fn between(company_state: &str, customer_state: Option<&str>) -> SupplyKind {
        match customer_state.map(str::trim).filter(|s| !s.is_empty()) {
            Some(c) if c != company_state.trim() => SupplyKind::InterState,
            _ => SupplyKind::IntraState,
        }
    }
}

/// Splits a tax amount. CGST takes the odd paisa so CGST + SGST always equals the tax.
pub fn split_tax(tax: Paise, kind: SupplyKind) -> TaxSplit {
    match kind {
        SupplyKind::IntraState => {
            let sgst = Paise(tax.0 / 2);
            TaxSplit { cgst: tax - sgst, sgst, igst: Paise::ZERO }
        }
        SupplyKind::InterState => TaxSplit { cgst: Paise::ZERO, sgst: Paise::ZERO, igst: tax },
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TaxSplit {
    pub cgst: Paise,
    pub sgst: Paise,
    pub igst: Paise,
}

impl TaxSplit {
    pub fn total(&self) -> Paise {
        self.cgst + self.sgst + self.igst
    }
}

/// Validates a GSTIN's shape and check digit. Returns the two-digit state code.
pub fn validate_gstin(gstin: &str) -> Result<String, &'static str> {
    let g = gstin.trim().to_ascii_uppercase();
    if g.len() != 15 || !g.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err("A GSTIN has 15 letters and digits, for example 29ABCDE1234F1Z5");
    }
    let state = &g[0..2];
    if !state.chars().all(|c| c.is_ascii_digit()) {
        return Err("A GSTIN starts with the two-digit state code");
    }
    const CHARS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let mut sum = 0u32;
    for (i, ch) in g.bytes().take(14).enumerate() {
        let v = CHARS.iter().position(|c| *c == ch).unwrap() as u32;
        let factor = if i % 2 == 0 { 1 } else { 2 };
        let p = v * factor;
        sum += p / 36 + p % 36;
    }
    let check = CHARS[((36 - sum % 36) % 36) as usize];
    if g.as_bytes()[14] != check {
        return Err("This GSTIN's last character does not match. Check it against your GST certificate");
    }
    Ok(state.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules() -> Vec<TaxRule> {
        default_rules()
    }

    #[test]
    fn selects_by_prefix_and_date() {
        let r = rules();
        let d = date!(2026 - 04 - 10);
        assert_eq!(select_rule(&r, "610910", d).unwrap().code, "APPAREL_2025");
        assert_eq!(select_rule(&r, "5007", d).unwrap().code, "FABRIC_2025");
        assert_eq!(select_rule(&r, "998821", d).unwrap().code, "TAILORING_2025");
        assert!(select_rule(&r, "610910", date!(2025 - 01 - 01)).is_none());
        assert!(select_rule(&r, "8471", d).is_none());
    }

    #[test]
    fn apparel_threshold_uses_taxable_value_per_piece() {
        let r = rules();
        let rule = select_rule(&r, "620443", date!(2026 - 04 - 10)).unwrap();
        // S007: listed 2799, sold 2449 after discount -> 5%.
        assert_eq!(decide_rate(rule, Paise::from_rupees(2_449), Qty::ONE).rate_bps, 500);
        // 2625 inclusive at 5% is exactly 2500 taxable -> still 5%.
        assert_eq!(decide_rate(rule, Paise::from_rupees(2_625), Qty::ONE).rate_bps, 500);
        assert_eq!(decide_rate(rule, Paise(262_501), Qty::ONE).rate_bps, 1_800);
        // Two pieces at 2,000 each: per-piece value decides, not the line total.
        assert_eq!(decide_rate(rule, Paise::from_rupees(4_000), Qty::units(2)).rate_bps, 500);
    }

    #[test]
    fn splits_tax_exactly() {
        let s = split_tax(Paise(1_001), SupplyKind::IntraState);
        assert_eq!((s.cgst, s.sgst, s.total()), (Paise(501), Paise(500), Paise(1_001)));
        assert_eq!(split_tax(Paise(1_001), SupplyKind::InterState).igst, Paise(1_001));
        assert_eq!(SupplyKind::between("29", Some("27")), SupplyKind::InterState);
        assert_eq!(SupplyKind::between("29", None), SupplyKind::IntraState);
    }

    #[test]
    fn validates_gstin_check_digit() {
        assert_eq!(validate_gstin("27AAPFU0939F1ZV").as_deref(), Ok("27"));
        assert_eq!(validate_gstin("29aaaaa0000a1zy").as_deref(), Ok("29"));
        assert!(validate_gstin("29AAAAA0000A1Z5").is_err());
        assert!(validate_gstin("29AAAA").is_err());
        assert_eq!(pct(250), "2.5");
    }
}
