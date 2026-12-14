//! Local dates and timestamps as stable text (`YYYY-MM-DD`, `YYYY-MM-DD HH:MM:SS`).

use time::{Date, Month, OffsetDateTime, UtcOffset};

use crate::{StoreResult, invalid};

fn now() -> OffsetDateTime {
    // India Standard Time when the OS offset is unavailable (common on some Linux setups).
    OffsetDateTime::now_local().unwrap_or_else(|_| {
        OffsetDateTime::now_utc().to_offset(UtcOffset::from_hms(5, 30, 0).expect("valid offset"))
    })
}

pub fn today() -> Date {
    now().date()
}

pub fn now_string() -> String {
    let n = now();
    format!(
        "{} {:02}:{:02}:{:02}",
        fmt_date(n.date()),
        n.hour(),
        n.minute(),
        n.second()
    )
}

/// Seconds since a fixed day for a time written by `now_string` (`YYYY-MM-DD HH:MM:SS`), to
/// tell how far apart two such times are.
pub fn seconds_of(at: &str) -> Option<i64> {
    let (day, time) = at.split_once(' ')?;
    let date = Date::parse(day, &time::macros::format_description!("[year]-[month]-[day]")).ok()?;
    let mut hms = time.split(':').map(|p| p.parse::<i64>().ok());
    let (h, m, s) = (hms.next()??, hms.next()??, hms.next()??);
    Some(date.to_julian_day() as i64 * 86_400 + h * 3600 + m * 60 + s)
}

pub fn fmt_date(d: Date) -> String {
    format!("{:04}-{:02}-{:02}", d.year(), d.month() as u8, d.day())
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

/// Parses `YYYY-MM-DD`, `DD-MM-YYYY`, `DD/MM/YYYY`, and the way the app shows dates,
/// `05 Apr 2026` (also `5 April 2026`, `05-Apr-2026`). A missing year means this year.
pub fn parse_date(s: &str) -> StoreResult<Date> {
    let s = s.trim();
    let bad = || invalid(format!("'{s}' is not a date. Use DD-MM-YYYY, for example 05-04-2026"));
    let parts: Vec<&str> = s.split(['-', '/', '.', ' ', ',']).filter(|p| !p.is_empty()).collect();
    if parts.len() < 2 || parts.len() > 3 {
        return bad();
    }
    // Month written as a word: "05 Apr 2026".
    if let Some(mi) = parts.iter().position(|p| p.chars().next().is_some_and(|c| c.is_ascii_alphabetic())) {
        let word = parts[mi].to_ascii_lowercase();
        let Some(m) = MONTHS.iter().position(|m| word.starts_with(m)) else { return bad() };
        let nums: Vec<&str> = parts.iter().enumerate().filter(|(i, _)| *i != mi).map(|(_, p)| *p).collect();
        let day: u8 = match nums.first().and_then(|d| d.parse().ok()) {
            Some(d) => d,
            None => return bad(),
        };
        let year: i32 = match nums.get(1) {
            Some(y) => match y.parse() {
                Ok(y) => y,
                Err(_) => return bad(),
            },
            None => today().year(),
        };
        let Ok(month) = Month::try_from(m as u8 + 1) else { return bad() };
        return Date::from_calendar_date(year, month, day).or_else(|_| bad());
    }
    if parts.len() != 3 {
        return bad();
    }
    let nums: Vec<i32> = match parts.iter().map(|p| p.parse::<i32>()).collect() {
        Ok(v) => v,
        Err(_) => return bad(),
    };
    let (y, m, d) = if parts[0].len() == 4 { (nums[0], nums[1], nums[2]) } else { (nums[2], nums[1], nums[0]) };
    let y = if y < 100 { 2000 + y } else { y };
    let Ok(month) = Month::try_from(m as u8) else { return bad() };
    Date::from_calendar_date(y, month, d as u8).or_else(|_| bad())
}

/// `05 Apr 2026` for screens and printouts.
pub fn display_date(d: Date) -> String {
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{:02} {} {}", d.day(), M[d.month() as usize - 1], d.year())
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    #[test]
    fn parses_both_orders() {
        assert_eq!(parse_date("2026-04-05").unwrap(), date!(2026 - 04 - 05));
        assert_eq!(parse_date("05/04/2026").unwrap(), date!(2026 - 04 - 05));
        assert!(parse_date("31-02-2026").is_err());
        assert_eq!(parse_date("05 Apr 2026").unwrap(), date!(2026 - 04 - 05));
        assert_eq!(parse_date("5 april 2026").unwrap(), date!(2026 - 04 - 05));
        assert_eq!(parse_date("05-Apr-2026").unwrap(), date!(2026 - 04 - 05));
        assert_eq!(parse_date("05/04/26").unwrap(), date!(2026 - 04 - 05));
        assert!(parse_date("05 Foo 2026").is_err());
        // Whatever the app displays must parse back.
        let d = date!(2026 - 11 - 19);
        assert_eq!(parse_date(&display_date(d)).unwrap(), d);
        assert_eq!(display_date(date!(2026 - 04 - 05)), "05 Apr 2026");
    }
}
