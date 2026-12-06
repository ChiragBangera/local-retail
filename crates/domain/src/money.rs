//! Money in integer paise. Never floating point (PRD §23.1).

use std::fmt;
use std::iter::Sum;
use std::ops::{Add, AddAssign, Neg, Sub, SubAssign};

/// An amount of Indian rupees stored as whole paise (1 rupee = 100 paise).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Paise(pub i64);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MoneyParseError {
    #[error("Enter an amount, for example 499 or 499.50")]
    Empty,
    #[error("Use only digits and one decimal point, for example 1299.50")]
    Invalid,
    #[error("Use at most two digits after the decimal point")]
    TooPrecise,
    #[error("This amount is too large")]
    TooLarge,
}

impl Paise {
    pub const ZERO: Paise = Paise(0);

    pub const fn from_rupees(rupees: i64) -> Paise {
        Paise(rupees * 100)
    }

    pub const fn get(self) -> i64 {
        self.0
    }

    pub fn is_zero(self) -> bool {
        self.0 == 0
    }

    pub fn is_negative(self) -> bool {
        self.0 < 0
    }

    pub fn abs(self) -> Paise {
        Paise(self.0.abs())
    }

    pub fn min(self, other: Paise) -> Paise {
        Paise(self.0.min(other.0))
    }

    pub fn max(self, other: Paise) -> Paise {
        Paise(self.0.max(other.0))
    }

    /// Multiply by a rate in basis points (1% = 100 bps), rounding half away from zero.
    pub fn mul_bps(self, bps: i64) -> Paise {
        Paise(div_round(self.0 as i128 * bps as i128, 10_000))
    }

    /// Rounds to the nearest whole rupee (half away from zero).
    /// Returns the rounded amount and the round-off (rounded - self).
    pub fn round_to_rupee(self) -> (Paise, Paise) {
        let rounded = div_round(self.0 as i128, 100) * 100;
        (Paise(rounded), Paise(rounded - self.0))
    }

    /// Parses user input such as `1,299.50`, `₹ 499`, `499.5`, or `-20`.
    pub fn parse(input: &str) -> Result<Paise, MoneyParseError> {
        let cleaned: String = input
            .trim()
            .trim_start_matches('₹')
            .trim_start_matches("Rs.")
            .trim_start_matches("Rs")
            .chars()
            .filter(|c| *c != ',' && !c.is_whitespace())
            .collect();
        if cleaned.is_empty() {
            return Err(MoneyParseError::Empty);
        }
        let (negative, digits) = match cleaned.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, cleaned.as_str()),
        };
        let (whole, frac) = match digits.split_once('.') {
            Some((w, f)) => (w, f),
            None => (digits, ""),
        };
        if whole.is_empty() && frac.is_empty() {
            return Err(MoneyParseError::Invalid);
        }
        if !whole.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit())
        {
            return Err(MoneyParseError::Invalid);
        }
        if frac.len() > 2 {
            return Err(MoneyParseError::TooPrecise);
        }
        if whole.len() > 13 {
            return Err(MoneyParseError::TooLarge);
        }
        let whole_value: i64 = if whole.is_empty() { 0 } else { whole.parse().map_err(|_| MoneyParseError::TooLarge)? };
        let frac_value: i64 = match frac.len() {
            0 => 0,
            1 => frac.parse::<i64>().unwrap() * 10,
            _ => frac.parse::<i64>().unwrap(),
        };
        let value = whole_value * 100 + frac_value;
        Ok(Paise(if negative { -value } else { value }))
    }

    /// Plain decimal form without symbol or grouping, e.g. `1299.50`. Used in inputs and exports.
    pub fn to_plain(self) -> String {
        let sign = if self.0 < 0 { "-" } else { "" };
        let v = self.0.unsigned_abs();
        format!("{sign}{}.{:02}", v / 100, v % 100)
    }

    /// Indian-grouped display with rupee symbol, e.g. `₹1,23,456.50`.
    pub fn format_inr(self) -> String {
        let sign = if self.0 < 0 { "-" } else { "" };
        let v = self.0.unsigned_abs();
        format!("{sign}₹{}.{:02}", group_indian(v / 100), v % 100)
    }

    /// Like `format_inr`, without `.00` for whole rupees, e.g. `₹359` or `₹359.50`: a price
    /// in a name or a sentence.
    pub fn format_inr_short(self) -> String {
        let s = self.format_inr();
        s.strip_suffix(".00").map(str::to_string).unwrap_or(s)
    }

    /// Indian-grouped display without the symbol, e.g. `1,23,456.50`.
    pub fn format_grouped(self) -> String {
        let sign = if self.0 < 0 { "-" } else { "" };
        let v = self.0.unsigned_abs();
        format!("{sign}{}.{:02}", group_indian(v / 100), v % 100)
    }
}

/// Groups an integer the Indian way: last three digits, then pairs (12,34,567).
pub fn group_indian(n: u64) -> String {
    let s = n.to_string();
    if s.len() <= 3 {
        return s;
    }
    let (head, tail) = s.split_at(s.len() - 3);
    let mut parts: Vec<&str> = Vec::new();
    let mut rest = head;
    while rest.len() > 2 {
        let (a, b) = rest.split_at(rest.len() - 2);
        parts.push(b);
        rest = a;
    }
    if !rest.is_empty() {
        parts.push(rest);
    }
    parts.reverse();
    format!("{},{}", parts.join(","), tail)
}

/// Integer division rounding half away from zero.
pub fn div_round(num: i128, den: i128) -> i64 {
    assert!(den != 0, "division by zero");
    let (num, den) = if den < 0 { (-num, -den) } else { (num, den) };
    let q = num / den;
    let r = num % den;
    let adj = if r.abs() * 2 >= den { num.signum() } else { 0 };
    (q + adj) as i64
}

impl fmt::Display for Paise {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_inr())
    }
}

impl Add for Paise {
    type Output = Paise;
    fn add(self, rhs: Paise) -> Paise {
        Paise(self.0 + rhs.0)
    }
}
impl Sub for Paise {
    type Output = Paise;
    fn sub(self, rhs: Paise) -> Paise {
        Paise(self.0 - rhs.0)
    }
}
impl Neg for Paise {
    type Output = Paise;
    fn neg(self) -> Paise {
        Paise(-self.0)
    }
}
impl AddAssign for Paise {
    fn add_assign(&mut self, rhs: Paise) {
        self.0 += rhs.0;
    }
}
impl SubAssign for Paise {
    fn sub_assign(&mut self, rhs: Paise) {
        self.0 -= rhs.0;
    }
}
impl Sum for Paise {
    fn sum<I: Iterator<Item = Paise>>(iter: I) -> Paise {
        iter.fold(Paise::ZERO, |a, b| a + b)
    }
}
impl<'a> Sum<&'a Paise> for Paise {
    fn sum<I: Iterator<Item = &'a Paise>>(iter: I) -> Paise {
        iter.fold(Paise::ZERO, |a, b| a + *b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_inputs() {
        assert_eq!(Paise::parse("499"), Ok(Paise(49_900)));
        assert_eq!(Paise::parse("499.5"), Ok(Paise(49_950)));
        assert_eq!(Paise::parse("₹ 1,299.05"), Ok(Paise(129_905)));
        assert_eq!(Paise::parse(".5"), Ok(Paise(50)));
        assert_eq!(Paise::parse("-20"), Ok(Paise(-2_000)));
        assert_eq!(Paise::parse(""), Err(MoneyParseError::Empty));
        assert_eq!(Paise::parse("12.345"), Err(MoneyParseError::TooPrecise));
        assert_eq!(Paise::parse("12a"), Err(MoneyParseError::Invalid));
        assert_eq!(Paise::parse("."), Err(MoneyParseError::Invalid));
    }

    #[test]
    fn formats_indian_grouping() {
        assert_eq!(Paise(12_345_650).format_inr(), "₹1,23,456.50");
        assert_eq!(Paise(99_900).format_inr(), "₹999.00");
        assert_eq!(Paise(-5).format_inr(), "-₹0.05");
        assert_eq!(group_indian(1_000_000_000), "1,00,00,00,000");
        assert_eq!(Paise(129_905).to_plain(), "1299.05");
    }

    #[test]
    fn rounds_half_away_from_zero() {
        assert_eq!(div_round(5, 10), 1);
        assert_eq!(div_round(-5, 10), -1);
        assert_eq!(div_round(4, 10), 0);
        assert_eq!(Paise(10_050).round_to_rupee(), (Paise(10_100), Paise(50)));
        assert_eq!(Paise(10_049).round_to_rupee(), (Paise(10_000), Paise(-49)));
        assert_eq!(Paise(10_000).mul_bps(500), Paise(500));
        assert_eq!(Paise(333).mul_bps(1_500), Paise(50));
    }
}
