//! Price tag design (PRD §7.3, switch-over module §3a): the label size, how many labels sit
//! across the roll, QR code or barcode, and which lines print. The shop sets it once for its
//! label printer and changes it when the printer or the label roll changes.
//!
//! Lengths are kept in tenths of a millimetre so a 50.8 × 27.4 mm roll is exact.

use std::fmt;

/// The longest scanned code the app keeps: a maker's QR code can be a long web address.
pub const MAX_CODE: usize = 1000;

/// A scanned code as kept and looked up: what a scanner adds that is not part of it (control
/// characters, as GS1 codes carry) dropped, line breaks and runs of spaces as one space, and
/// the ends trimmed. A maker's QR code is kept whole, whatever it says (the owner,
/// 2026-11-29: "I cannot register the QR code").
pub fn tidy_scan(raw: &str) -> String {
    let spaced: String = raw.chars().map(|c| if matches!(c, '\n' | '\r' | '\t') { ' ' } else { c }).filter(|c| !c.is_control()).collect();
    spaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether text that matched nothing is a scanned code rather than words typed to search: a
/// web address, a long line, or six or more characters with a digit and no spaces.
pub fn looks_scanned(text: &str) -> bool {
    let t = text.trim();
    let n = t.chars().count();
    n >= 6 && (t.contains("://") || n > 30 || (!t.contains(char::is_whitespace) && t.chars().any(|c| c.is_ascii_digit())))
}

/// Whether a code can print as the shop's own tag: short and plain. A maker's long or unusual
/// code is kept beside the shop's own code instead.
pub fn prints_on_a_tag(code: &str) -> bool {
    !code.is_empty() && code.len() <= 30 && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// What carries the item's code on the tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagCode {
    /// A square QR code: smaller on the label; needs a 2D scanner.
    Qr,
    /// A Code 128 barcode: any scanner reads it; needs a wider label.
    Barcode,
}

/// Which lines print on each tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TagLines {
    pub shop: bool,
    pub brand: bool,
    pub name: bool,
    /// Size and colour.
    pub detail: bool,
    pub price: bool,
    /// MRP, printed only when it differs from the price.
    pub mrp: bool,
    /// The code as text, for typing in when a tag will not scan.
    pub code: bool,
}

impl Default for TagLines {
    fn default() -> Self {
        TagLines { shop: true, brand: true, name: true, detail: true, price: true, mrp: false, code: true }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TagLayout {
    /// One label, in tenths of a millimetre.
    pub width: u32,
    pub height: u32,
    /// Labels side by side on the roll: 1, 2, or 3.
    pub across: u32,
    /// Space between labels side by side, in tenths of a millimetre.
    pub gap: u32,
    /// Space between one label and the next down the roll, in tenths of a millimetre. A label
    /// printer sent TSPL steps a label and this gap at a time (the shop's: 24 + 3.4 = 27.4 mm),
    /// or looks for the gap when it lines up on every sticker.
    pub gap_down: u32,
    pub code: TagCode,
    /// The QR code's side, in tenths of a millimetre.
    pub qr: u32,
    pub lines: TagLines,
    /// Turn every tag round, for printers that feed the roll the other way up.
    pub upside_down: bool,
    /// Moves everything right/down (negative: left/up) when the printer prints off centre,
    /// in tenths of a millimetre.
    pub nudge_x: i32,
    pub nudge_y: i32,
}

/// The shop's own roll, so a new shop starts on the stickers it already uses: 50.8 × 24 mm
/// stickers 27.4 mm apart (the old program's 27.4 mm was sticker and gap together; measured
/// with a printed ruler 2026-11-22), the QR size the size picker gives it, and moved up 1 mm
/// because the shop's label printer starts printing about 1.2 mm below a sticker's top edge.
impl Default for TagLayout {
    fn default() -> Self {
        TagLayout {
            width: 508,
            height: 240,
            across: 1,
            gap: 20,
            gap_down: 34,
            code: TagCode::Qr,
            qr: 180,
            lines: TagLines::default(),
            upside_down: false,
            nudge_x: 0,
            nudge_y: -10,
        }
    }
}

/// Label sizes offered as one-click choices: (width, height) in tenths of a millimetre.
pub const SIZE_PRESETS: [(u32, u32); 4] = [(508, 240), (500, 250), (380, 250), (600, 400)];

/// Limits for what a desktop label printer can print.
pub const MIN_WIDTH: u32 = 200;
pub const MIN_HEIGHT: u32 = 100;
pub const MAX_HEIGHT: u32 = 800;
/// The whole row (labels across plus gaps) must fit a 4-inch print head with roll edges.
pub const MAX_ROW: u32 = 1180;
pub const MAX_GAP: u32 = 100;
pub const MIN_QR: u32 = 60;
pub const MAX_NUDGE: i32 = 50;
/// Space kept clear on each edge of a label.
pub const EDGE: u32 = 15;

/// "50.8" → 508 tenths. Accepts up to one decimal place, a comma, and a trailing "mm".
pub fn parse_mm(text: &str) -> Option<i32> {
    let t = text.trim().trim_end_matches("mm").trim().replace(',', ".");
    let (neg, t) = match t.strip_prefix('-') {
        Some(rest) => (true, rest.trim().to_string()),
        None => (false, t),
    };
    if t.is_empty() {
        return None;
    }
    let (whole, frac) = match t.split_once('.') {
        Some((w, f)) => (w, f),
        None => (t.as_str(), ""),
    };
    if !whole.chars().all(|c| c.is_ascii_digit()) || !frac.chars().all(|c| c.is_ascii_digit()) || frac.len() > 1 || (whole.is_empty() && frac.is_empty()) {
        return None;
    }
    let w: i32 = if whole.is_empty() { 0 } else { whole.parse().ok()? };
    let f: i32 = if frac.is_empty() { 0 } else { frac.parse().ok()? };
    let v = w.checked_mul(10)?.checked_add(f)?;
    Some(if neg { -v } else { v })
}

/// 508 → "50.8", 500 → "50".
pub fn show_mm(tenths: i32) -> String {
    let sign = if tenths < 0 { "-" } else { "" };
    let t = tenths.unsigned_abs();
    if t % 10 == 0 { format!("{sign}{}", t / 10) } else { format!("{sign}{}.{}", t / 10, t % 10) }
}

fn mm(tenths: u32) -> String {
    show_mm(tenths as i32)
}

impl TagLayout {
    /// The printed row: labels across plus the gaps between them.
    pub fn row_width(&self) -> u32 {
        self.width * self.across + self.gap * self.across.saturating_sub(1)
    }

    /// The biggest QR that fits inside the label's clear edges.
    pub fn max_qr(&self) -> u32 {
        self.height.min(self.width).saturating_sub(2 * EDGE)
    }

    /// Checks the design can be printed; the message says what to change.
    pub fn validate(&self) -> Result<(), String> {
        if self.width < MIN_WIDTH {
            return Err(format!("A label must be at least {} mm wide", mm(MIN_WIDTH)));
        }
        if self.height < MIN_HEIGHT || self.height > MAX_HEIGHT {
            return Err(format!("A label must be {} to {} mm tall", mm(MIN_HEIGHT), mm(MAX_HEIGHT)));
        }
        if !(1..=3).contains(&self.across) {
            return Err("Choose 1, 2, or 3 labels across".into());
        }
        if self.gap > MAX_GAP || self.gap_down > MAX_GAP {
            return Err(format!("The gap between labels can be at most {} mm", mm(MAX_GAP)));
        }
        if self.row_width() > MAX_ROW {
            return Err(format!(
                "{} labels of {} mm with the gaps come to {} mm, wider than a label printer prints ({} mm)",
                self.across,
                mm(self.width),
                mm(self.row_width()),
                mm(MAX_ROW)
            ));
        }
        if self.code == TagCode::Qr && (self.qr < MIN_QR || self.qr > self.max_qr()) {
            return Err(format!("On this label the QR code can be {} to {} mm", mm(MIN_QR), mm(self.max_qr().max(MIN_QR))));
        }
        if self.code == TagCode::Barcode && self.width < 300 {
            return Err("A barcode needs a label at least 30 mm wide. Choose QR code for smaller labels".into());
        }
        if !self.lines.name && !self.lines.price {
            return Err("A tag needs at least the name or the price".into());
        }
        if self.nudge_x.abs() > MAX_NUDGE || self.nudge_y.abs() > MAX_NUDGE {
            return Err(format!("Move the print by at most {} mm each way", mm(MAX_NUDGE as u32)));
        }
        Ok(())
    }

    /// One line for the Settings page: "QR code · 50.8 × 27.4 mm · 1 across".
    pub fn summary(&self) -> String {
        let code = match self.code {
            TagCode::Qr => "QR code",
            TagCode::Barcode => "Barcode",
        };
        let mut s = format!("{code} · {} × {} mm · {} across", mm(self.width), mm(self.height), self.across);
        if self.upside_down {
            s.push_str(" · upside down");
        }
        s
    }

    /// Saved form, one `key=value` per setting separated by `;`.
    pub fn to_setting(&self) -> String {
        let l = &self.lines;
        let mut show = Vec::new();
        for (on, name) in [(l.shop, "shop"), (l.brand, "brand"), (l.name, "name"), (l.detail, "detail"), (l.price, "price"), (l.mrp, "mrp"), (l.code, "code")] {
            if on {
                show.push(name);
            }
        }
        format!(
            "w={};h={};across={};gap={};down={};code={};qr={};show={};flip={};dx={};dy={}",
            self.width,
            self.height,
            self.across,
            self.gap,
            self.gap_down,
            if self.code == TagCode::Qr { "qr" } else { "barcode" },
            self.qr,
            show.join(","),
            u8::from(self.upside_down),
            self.nudge_x,
            self.nudge_y
        )
    }

    /// Reads a saved design. Anything missing or unreadable keeps its default, so an older or
    /// damaged setting still prints.
    pub fn from_setting(text: &str) -> TagLayout {
        let mut t = TagLayout::default();
        for part in text.split(';') {
            let Some((k, v)) = part.split_once('=') else { continue };
            let v = v.trim();
            match k.trim() {
                "w" => t.width = v.parse().unwrap_or(t.width),
                "h" => t.height = v.parse().unwrap_or(t.height),
                "across" => t.across = v.parse().unwrap_or(t.across),
                "gap" => t.gap = v.parse().unwrap_or(t.gap),
                "down" => t.gap_down = v.parse().unwrap_or(t.gap_down),
                "code" => t.code = if v == "barcode" { TagCode::Barcode } else { TagCode::Qr },
                "qr" => t.qr = v.parse().unwrap_or(t.qr),
                "show" => {
                    let has = |n: &str| v.split(',').any(|x| x.trim() == n);
                    t.lines = TagLines { shop: has("shop"), brand: has("brand"), name: has("name"), detail: has("detail"), price: has("price"), mrp: has("mrp"), code: has("code") };
                }
                "flip" => t.upside_down = v == "1",
                "dx" => t.nudge_x = v.parse().unwrap_or(0),
                "dy" => t.nudge_y = v.parse().unwrap_or(0),
                _ => {}
            }
        }
        t
    }

    /// The design for a label size from before tag design existed ("50x25"): a QR code,
    /// since new tags are QR codes (decided 2026-11-20).
    pub fn from_old_size(size: &str) -> TagLayout {
        let mut t = TagLayout::default();
        if let Some((w, h)) = size.split_once('x').and_then(|(w, h)| Some((w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?))) {
            t.width = w * 10;
            t.height = h * 10;
            t.qr = t.qr.min(t.max_qr());
        }
        t
    }
}

impl fmt::Display for TagLayout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.summary())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_makers_qr_code_is_kept_whole() {
        let url = "https://qr.example.in/p/8901326123456?size=M&colour=Navy%20Blue";
        assert_eq!(tidy_scan(&format!(" {url}\r\n")), url);
        assert_eq!(tidy_scan("MRP 599\r\nSIZE M\u{1d}NAVY"), "MRP 599 SIZE MNAVY");
        assert!(looks_scanned(url) && looks_scanned("8901326123456") && looks_scanned("(01)08901326123456(21)A1"));
        assert!(!looks_scanned("blue kurti") && !looks_scanned("kurti") && !looks_scanned("DEMO-TEA-L"));
        assert!(prints_on_a_tag("2000000000015") && !prints_on_a_tag(url));
    }

    #[test]
    fn millimetres_read_and_show_with_one_decimal() {
        assert_eq!(parse_mm("50.8"), Some(508));
        assert_eq!(parse_mm(" 27,4 mm"), Some(274));
        assert_eq!(parse_mm("50"), Some(500));
        assert_eq!(parse_mm("-1.5"), Some(-15));
        assert_eq!(parse_mm(".5"), Some(5));
        assert_eq!(parse_mm("50.85"), None);
        assert_eq!(parse_mm("abc"), None);
        assert_eq!(parse_mm(""), None);
        assert_eq!(show_mm(508), "50.8");
        assert_eq!(show_mm(500), "50");
        assert_eq!(show_mm(-15), "-1.5");
    }

    #[test]
    fn the_default_is_a_qr_tag_that_validates() {
        let t = TagLayout::default();
        assert_eq!(t.code, TagCode::Qr);
        assert!(t.validate().is_ok());
        assert_eq!(t.summary(), "QR code · 50.8 × 24 mm · 1 across");
    }

    #[test]
    fn the_shops_roll_and_two_across_fit() {
        let shop = TagLayout { width: 508, height: 274, qr: 180, ..Default::default() };
        assert!(shop.validate().is_ok());
        let two = TagLayout { width: 500, height: 250, across: 2, gap: 30, ..Default::default() };
        assert_eq!(two.row_width(), 1030);
        assert!(two.validate().is_ok());
        let three = TagLayout { width: 380, height: 250, across: 3, gap: 30, ..Default::default() };
        assert_eq!(three.row_width(), 1200);
        assert!(three.validate().unwrap_err().contains("120 mm"));
    }

    #[test]
    fn impossible_designs_say_what_to_change() {
        let base = TagLayout { width: 500, height: 250, ..TagLayout::default() };
        assert!(TagLayout { width: 150, ..base }.validate().unwrap_err().contains("20 mm wide"));
        assert!(TagLayout { height: 900, ..base }.validate().unwrap_err().contains("10 to 80 mm"));
        assert!(TagLayout { across: 4, ..base }.validate().is_err());
        assert!(TagLayout { qr: 240, ..base }.validate().unwrap_err().contains("6 to 22 mm"));
        assert!(TagLayout { qr: 40, ..base }.validate().is_err());
        assert!(TagLayout { code: TagCode::Barcode, width: 250, ..base }.validate().unwrap_err().contains("QR code"));
        let nothing = TagLines { name: false, price: false, ..Default::default() };
        assert!(TagLayout { lines: nothing, ..base }.validate().unwrap_err().contains("name or the price"));
        assert!(TagLayout { nudge_x: 60, ..base }.validate().is_err());
        // A barcode ignores the QR size.
        assert!(TagLayout { code: TagCode::Barcode, qr: 10, ..base }.validate().is_ok());
    }

    #[test]
    fn a_saved_design_reads_back_exactly() {
        let t = TagLayout {
            width: 508,
            height: 274,
            across: 2,
            gap: 25,
            gap_down: 30,
            code: TagCode::Barcode,
            qr: 170,
            lines: TagLines { shop: false, mrp: false, ..Default::default() },
            upside_down: true,
            nudge_x: -15,
            nudge_y: 5,
        };
        let s = t.to_setting();
        assert_eq!(s, "w=508;h=274;across=2;gap=25;down=30;code=barcode;qr=170;show=brand,name,detail,price,code;flip=1;dx=-15;dy=5");
        assert_eq!(TagLayout::from_setting(&s), t);
        assert_eq!(t.summary(), "Barcode · 50.8 × 27.4 mm · 2 across · upside down");
    }

    #[test]
    fn damaged_or_old_settings_still_print() {
        let t = TagLayout::from_setting("w=abc;h=300;nonsense;code=??");
        assert_eq!(t.width, 508);
        assert_eq!(t.height, 300);
        assert_eq!(t.code, TagCode::Qr);
        let old = TagLayout::from_old_size("38x25");
        assert_eq!((old.width, old.height, old.code), (380, 250, TagCode::Qr));
        assert!(old.validate().is_ok());
        let big = TagLayout::from_old_size("60x40");
        assert_eq!(big.qr, 180);
        assert_eq!(TagLayout::from_old_size("junk"), TagLayout::default());
    }
}
