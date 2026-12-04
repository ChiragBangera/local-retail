//! Quantities in thousandths of a unit, so pieces and metres share one engine.

use std::fmt;
use std::iter::Sum;
use std::ops::{Add, AddAssign, Neg, Sub, SubAssign};

use crate::money::{Paise, div_round};

/// A quantity in milli-units: 1 piece = 1000, 2.5 metres = 2500.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Qty(pub i64);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QtyParseError {
    #[error("Enter a quantity, for example 1 or 2.5")]
    Empty,
    #[error("Use only digits and one decimal point")]
    Invalid,
    #[error("Use at most three digits after the decimal point")]
    TooPrecise,
}

impl Qty {
    pub const ZERO: Qty = Qty(0);
    pub const ONE: Qty = Qty(1000);

    pub const fn units(n: i64) -> Qty {
        Qty(n * 1000)
    }

    pub const fn milli(self) -> i64 {
        self.0
    }

    pub fn is_zero(self) -> bool {
        self.0 == 0
    }

    pub fn is_positive(self) -> bool {
        self.0 > 0
    }

    pub fn is_whole(self) -> bool {
        self.0 % 1000 == 0
    }

    /// Price for this quantity at a per-unit price, rounded half away from zero.
    pub fn times(self, unit_price: Paise) -> Paise {
        Paise(div_round(unit_price.0 as i128 * self.0 as i128, 1000))
    }

    pub fn parse(input: &str) -> Result<Qty, QtyParseError> {
        let s = input.trim();
        if s.is_empty() {
            return Err(QtyParseError::Empty);
        }
        let (negative, digits) = match s.strip_prefix('-') {
            Some(r) => (true, r),
            None => (false, s),
        };
        let (whole, frac) = digits.split_once('.').unwrap_or((digits, ""));
        if (whole.is_empty() && frac.is_empty())
            || !whole.chars().all(|c| c.is_ascii_digit())
            || !frac.chars().all(|c| c.is_ascii_digit())
            || whole.len() > 12
        {
            return Err(QtyParseError::Invalid);
        }
        if frac.len() > 3 {
            return Err(QtyParseError::TooPrecise);
        }
        let w: i64 = if whole.is_empty() { 0 } else { whole.parse().map_err(|_| QtyParseError::Invalid)? };
        let mut f: i64 = if frac.is_empty() { 0 } else { frac.parse().unwrap() };
        for _ in frac.len()..3 {
            f *= 10;
        }
        let v = w * 1000 + f;
        Ok(Qty(if negative { -v } else { v }))
    }
}

impl fmt::Display for Qty {
    /// `2` for whole numbers, `2.5` / `0.125` otherwise.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.0 < 0 { "-" } else { "" };
        let v = self.0.unsigned_abs();
        if v % 1000 == 0 {
            write!(f, "{sign}{}", v / 1000)
        } else {
            let frac = format!("{:03}", v % 1000);
            write!(f, "{sign}{}.{}", v / 1000, frac.trim_end_matches('0'))
        }
    }
}

impl Add for Qty {
    type Output = Qty;
    fn add(self, rhs: Qty) -> Qty {
        Qty(self.0 + rhs.0)
    }
}
impl Sub for Qty {
    type Output = Qty;
    fn sub(self, rhs: Qty) -> Qty {
        Qty(self.0 - rhs.0)
    }
}
impl Neg for Qty {
    type Output = Qty;
    fn neg(self) -> Qty {
        Qty(-self.0)
    }
}
impl AddAssign for Qty {
    fn add_assign(&mut self, rhs: Qty) {
        self.0 += rhs.0;
    }
}
impl SubAssign for Qty {
    fn sub_assign(&mut self, rhs: Qty) {
        self.0 -= rhs.0;
    }
}
impl Sum for Qty {
    fn sum<I: Iterator<Item = Qty>>(iter: I) -> Qty {
        iter.fold(Qty::ZERO, |a, b| a + b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_displays() {
        assert_eq!(Qty::parse("2"), Ok(Qty(2000)));
        assert_eq!(Qty::parse("2.5"), Ok(Qty(2500)));
        assert_eq!(Qty::parse("0.125"), Ok(Qty(125)));
        assert_eq!(Qty::parse("1.2345"), Err(QtyParseError::TooPrecise));
        assert_eq!(Qty(2500).to_string(), "2.5");
        assert_eq!(Qty(3000).to_string(), "3");
        assert_eq!(Qty(-125).to_string(), "-0.125");
    }

    #[test]
    fn multiplies_price() {
        assert_eq!(Qty::units(2).times(Paise(79_900)), Paise(159_800));
        assert_eq!(Qty(2500).times(Paise(12_000)), Paise(30_000));
        assert_eq!(Qty(333).times(Paise(100)), Paise(33));
    }
}
