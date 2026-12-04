//! Weighted-average stock costing (PRD §10.2).

use crate::money::{Paise, div_round};
use crate::qty::Qty;

/// On-hand quantity and its total cost value for one variant.
///
/// `value` is always (cost received) − (cost issued), exactly like the inventory account,
/// so the stock report and the books reconcile to the paisa (PRD §10.2). Stock may go
/// negative after an owner-approved override; issues into negative stock are costed at the
/// last known unit cost.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StockPosition {
    pub qty: Qty,
    pub value: Paise,
    pub last_unit_cost: Paise,
}

impl StockPosition {
    /// Current average cost of one unit.
    pub fn unit_cost(&self) -> Paise {
        if self.qty.is_positive() && self.value.0 > 0 {
            Paise(div_round(self.value.0 as i128 * 1000, self.qty.milli() as i128))
        } else {
            self.last_unit_cost
        }
    }

    pub fn receive(&mut self, qty: Qty, total_cost: Paise) {
        assert!(qty.is_positive(), "receive needs a positive quantity");
        self.qty += qty;
        self.value += total_cost;
        self.last_unit_cost = if self.qty.is_positive() && self.value.0 > 0 {
            self.unit_cost()
        } else {
            Paise(div_round(total_cost.0 as i128 * 1000, qty.milli() as i128))
        };
    }

    /// Issues stock (sale, own use, damage). Returns the cost that leaves inventory.
    pub fn issue(&mut self, qty: Qty) -> Paise {
        assert!(qty.is_positive(), "issue needs a positive quantity");
        let unit = self.unit_cost();
        let cost = if self.qty.is_positive() && qty >= self.qty {
            // Taking everything (or more): the whole remaining value, plus any extra at
            // the average cost.
            self.value + (qty - self.qty).times(unit)
        } else {
            qty.times(unit)
        };
        if self.qty.is_positive() {
            self.last_unit_cost = unit;
        }
        self.qty -= qty;
        self.value -= cost;
        cost
    }

    /// Value left when nothing is on hand (from costing a deficit at an older price).
    /// The caller posts it as a stock adjustment so the books return to zero.
    pub fn residual(&self) -> Option<Paise> {
        (self.qty.is_zero() && !self.value.is_zero()).then_some(self.value)
    }

    pub fn clear_residual(&mut self) {
        if self.qty.is_zero() {
            self.value = Paise::ZERO;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weighted_average_flow() {
        let mut p = StockPosition::default();
        p.receive(Qty::units(8), Paise::from_rupees(3_360)); // 420 each
        p.receive(Qty::units(2), Paise::from_rupees(900)); // 450 each
        assert_eq!(p.unit_cost(), Paise::from_rupees(426));
        let cogs = p.issue(Qty::units(2));
        assert_eq!(cogs, Paise::from_rupees(852));
        assert_eq!(p.qty, Qty::units(8));
        assert_eq!(p.value, Paise::from_rupees(3_408));
    }

    #[test]
    fn issuing_everything_clears_value_exactly() {
        let mut p = StockPosition::default();
        p.receive(Qty::units(3), Paise(100)); // 33.333 paise each
        let a = p.issue(Qty::units(1));
        let b = p.issue(Qty::units(2));
        assert_eq!(a + b, Paise(100));
        assert_eq!(p.value, Paise::ZERO);
    }

    #[test]
    fn negative_stock_uses_last_cost_and_recovers() {
        let mut p = StockPosition::default();
        p.receive(Qty::units(1), Paise::from_rupees(500));
        assert_eq!(p.issue(Qty::units(2)), Paise::from_rupees(1_000));
        assert_eq!(p.qty, Qty::units(-1));
        assert_eq!(p.value, Paise::from_rupees(-500));
        p.receive(Qty::units(3), Paise::from_rupees(1_800)); // 600 each
        // Books: +500 -1000 +1800 = 1300 for 2 pieces.
        assert_eq!(p.qty, Qty::units(2));
        assert_eq!(p.value, Paise::from_rupees(1_300));
        assert_eq!(p.unit_cost(), Paise::from_rupees(650));
        assert_eq!(p.residual(), None);
    }
}
