//! Financial years and document numbers (PRD §17: financial-year series).

use time::{Date, Month};

/// Indian financial year containing `day`, starting on `start_month` 1st (normally April).
/// Returns the label `2026-27` and the first day of that year.
pub fn financial_year(day: Date, start_month: Month) -> (String, Date) {
    let start_year = if day.month() as u8 >= start_month as u8 { day.year() } else { day.year() - 1 };
    let start = Date::from_calendar_date(start_year, start_month, 1).expect("valid date");
    let label = if start_month == Month::January {
        format!("{start_year}")
    } else {
        format!("{start_year}-{:02}", (start_year + 1) % 100)
    };
    (label, start)
}

/// Formats a document number like `INV/2026-27/0001`.
pub fn document_number(prefix: &str, fy_label: &str, seq: i64) -> String {
    format!("{prefix}/{fy_label}/{seq:04}")
}

/// The short, all-digit code printed as a bill's barcode (2026-11-21, so it scans on 58 mm
/// paper): the year's digits and the serial, `INV/2026-27/0001` is `26270001`. Code 128 prints
/// digits two to a symbol, so it is about a third as wide as the full number. The serial is
/// padded to an even count of digits (at least four).
pub fn bill_scan_code(number: &str) -> Option<String> {
    let mut parts = number.rsplitn(3, '/');
    let seq = parts.next()?;
    let label = parts.next()?;
    if seq.is_empty() || !seq.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let year = match label.split_once('-') {
        Some((a, b)) if a.len() == 4 && b.len() == 2 && a.chars().chain(b.chars()).all(|c| c.is_ascii_digit()) => format!("{}{b}", &a[2..]),
        None if label.len() == 4 && label.chars().all(|c| c.is_ascii_digit()) => label.to_string(),
        _ => return None,
    };
    let n: u64 = seq.parse().ok()?;
    let mut digits = format!("{n:04}");
    if digits.len() % 2 == 1 {
        digits.insert(0, '0');
    }
    Some(format!("{year}{digits}"))
}

/// The end of the bill number a scanned bill code stands for (`26270001` is `/2026-27/0001`),
/// or None when it is not one.
pub fn bill_number_end(code: &str) -> Option<String> {
    let code = code.trim();
    if code.len() < 8 || code.len() % 2 == 1 || !code.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let (y1, y2) = (&code[..2], &code[2..4]);
    let seq: u64 = code[4..].parse().ok()?;
    let (a, b): (u32, u32) = (y1.parse().ok()?, y2.parse().ok()?);
    let label = if (a + 1) % 100 == b { format!("20{y1}-{y2}") } else { format!("{y1}{y2}") };
    Some(format!("/{label}/{seq:04}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn bill_codes_are_short_digits_and_read_back() {
        use super::{bill_number_end, bill_scan_code};
        assert_eq!(bill_scan_code("INV/2026-27/0001").as_deref(), Some("26270001"));
        assert_eq!(bill_scan_code("INV/2026-27/12345").as_deref(), Some("2627012345"));
        assert_eq!(bill_scan_code("INV/2026/0042").as_deref(), Some("20260042"));
        assert_eq!(bill_scan_code("not a bill"), None);
        assert_eq!(bill_number_end("26270001").as_deref(), Some("/2026-27/0001"));
        assert_eq!(bill_number_end("2627012345").as_deref(), Some("/2026-27/12345"));
        assert_eq!(bill_number_end("20260042").as_deref(), Some("/2026/0042"));
        assert_eq!(bill_number_end("2627001"), None, "odd length");
        assert_eq!(bill_number_end("8901234567890"), None, "an item barcode is odd length");
    }

    use super::*;
    use time::macros::date;

    #[test]
    fn indian_financial_year() {
        assert_eq!(financial_year(date!(2026 - 04 - 01), Month::April).0, "2026-27");
        assert_eq!(financial_year(date!(2027 - 03 - 31), Month::April).0, "2026-27");
        assert_eq!(financial_year(date!(2026 - 03 - 31), Month::April), ("2025-26".to_string(), date!(2025 - 04 - 01)));
        assert_eq!(financial_year(date!(2099 - 12 - 31), Month::April).0, "2099-00");
        assert_eq!(document_number("INV", "2026-27", 7), "INV/2026-27/0007");
    }
}
