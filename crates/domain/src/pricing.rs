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

/// The MRP that goes with a new selling price set on a vendor bill (the user, 2026-12-06: in
/// this shop the MRP and the selling price are the same, so a new price moves the MRP too).
/// An MRP equal to the old price, or not set, becomes the new price; an MRP above the old
/// price (an item sold below its MRP) stays, unless the new price is above it, when it rises
/// to the new price. Never below the price.
pub fn mrp_after(old_price: Paise, old_mrp: Paise, new_price: Paise) -> Paise {
    if old_mrp.0 <= 0 || old_mrp == old_price { new_price } else { old_mrp.max(new_price) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mrp_moves_with_a_new_price_where_they_were_the_same() {
        let rs = Paise::from_rupees;
        assert_eq!(mrp_after(rs(359), rs(359), rs(399)), rs(399), "MRP = price: both move up");
        assert_eq!(mrp_after(rs(359), rs(359), rs(329)), rs(329), "and down");
        assert_eq!(mrp_after(rs(359), Paise::ZERO, rs(399)), rs(399), "no MRP yet: it is the price");
        assert_eq!(mrp_after(rs(949), rs(1_199), rs(999)), rs(1_199), "sold below its MRP: the MRP stays");
        assert_eq!(mrp_after(rs(949), rs(1_199), rs(1_299)), rs(1_299), "never below the price");
    }

    #[test]
    fn module_example() {
        // Cost 500 + allowance 20, minimum margin 10% -> floor 577.78 (module §5 example).
        assert_eq!(floor_excl(Paise::from_rupees(500), Paise::from_rupees(20), 1_000), Paise(57_778));
        assert_eq!(floor_incl(Paise::from_rupees(520), Paise::ZERO, 1_000, 500), Paise(60_667));
    }
}
