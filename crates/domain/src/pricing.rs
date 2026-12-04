//! Discount safety floor (modules/discount-profit-engine.md §5). All margins are on
//! tax-exclusive prices.

use crate::money::{Paise, div_round};

/// Routine floor net price before tax: `(C + V) / (1 - M_floor)`.
pub fn floor_excl(cost: Paise, allowance: Paise, min_margin_bps: i64) -> Paise {
    let m = min_margin_bps.clamp(0, 9_900);
    Paise(div_round((cost + allowance).0 as i128 * 10_000, (10_000 - m) as i128))
}

/// The same floor as a tax-inclusive shelf price.
pub fn floor_incl(cost: Paise, allowance: Paise, min_margin_bps: i64, rate_bps: i64) -> Paise {
    let f = floor_excl(cost, allowance, min_margin_bps);
    f + f.mul_bps(rate_bps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_example() {
        // Cost 500 + allowance 20, minimum margin 10% -> floor 577.78 (module §5 example).
        assert_eq!(floor_excl(Paise::from_rupees(500), Paise::from_rupees(20), 1_000), Paise(57_778));
        assert_eq!(floor_incl(Paise::from_rupees(520), Paise::ZERO, 1_000, 500), Paise(60_667));
    }
}
