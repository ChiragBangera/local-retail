//! Barcode generator (PRD §7.3b; the owner's father, 2026-12-12): a QR code or barcode label
//! for anything outside the shop's stock, with whatever words are typed on it. A label is not
//! an item, so printing one changes no stock, bill, or book.

use crate::money::Paise;

/// The words and the code on one label, as typed. Empty words are left off the label.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Label {
    /// A barcode (Code 128) rather than a QR code.
    pub barcode: bool,
    /// What the scanner reads.
    pub code: String,
    /// The code printed as text too, for typing in when a label will not scan.
    pub show_code: bool,
    /// A small line at the top, where the shop's tags have the shop's name.
    pub top: String,
    pub brand: String,
    pub item: String,
    pub sub_item: String,
    pub model: String,
    pub size: String,
    pub colour: String,
    /// Anything else, on one line under size and colour.
    pub other: String,
    pub price: String,
    pub mrp: String,
}

/// Letters in each box: a label is 5 cm wide.
pub const MAX_WORDS: usize = 60;
/// Characters a QR code on a label carries: more makes the squares too small to scan.
pub const MAX_QR: usize = 150;
/// Characters a barcode carries; the label's width may allow fewer (checked when drawn).
pub const MAX_BARCODE: usize = 30;
/// Labels printed at one go.
pub const MAX_COPIES: i64 = 500;

/// The codes the generator makes: 99 and eight digits. All digits, an even count, so a
/// barcode prints them two to a bar pattern (wide bars that scan easily), and never the
/// shop's own item codes (13 digits starting with 2) or a brand's barcode (12 or 13 digits).
pub fn made_code(n: u64) -> String {
    format!("99{n:08}")
}

/// The number of a code the generator made, or None for any other code.
pub fn made_number(code: &str) -> Option<u64> {
    let rest = code.strip_prefix("99")?;
    (rest.len() == 8 && rest.chars().all(|c| c.is_ascii_digit())).then(|| rest.parse().ok()).flatten()
}

/// A price as it prints: a plain amount gets the rupee sign and Indian commas ("1299" is
/// "₹1,299"); anything else ("₹150 a metre") prints as typed.
pub fn amount_text(typed: &str) -> String {
    let t = typed.trim();
    match Paise::parse(t) {
        Ok(p) if !p.is_negative() => p.format_inr_short(),
        _ => t.to_string(),
    }
}

fn joined(parts: &[&str], sep: &str) -> String {
    parts.iter().map(|p| p.trim()).filter(|p| !p.is_empty()).collect::<Vec<_>>().join(sep)
}

impl Label {
    /// The bold name line: item, sub item, and model, as the shop's tags have them.
    pub fn name(&self) -> String {
        joined(&[&self.item, &self.sub_item, &self.model], " ")
    }

    /// "M · Blue".
    pub fn detail(&self) -> String {
        joined(&[&self.size, &self.colour], " · ")
    }

    pub fn price_text(&self) -> String {
        amount_text(&self.price)
    }

    /// "MRP ₹1,299", or empty.
    pub fn mrp_text(&self) -> String {
        let m = amount_text(&self.mrp);
        if m.is_empty() { m } else { format!("MRP {m}") }
    }

    /// What the list of printed labels calls it: "Jockey Vest RN · M · Blue · ₹299", or the
    /// code for a label with no words.
    pub fn title(&self) -> String {
        let t = joined(&[&joined(&[&self.brand, &self.name()], " "), &self.detail(), &self.other, &self.price_text(), &self.top], " · ");
        if t.is_empty() { self.code.trim().to_string() } else { t }
    }

    /// The boxes with their names, in the order they are on the screen.
    fn boxes(&self) -> [(&'static str, &str); 10] {
        [
            ("Brand", &self.brand),
            ("Item", &self.item),
            ("Sub item", &self.sub_item),
            ("Model or design", &self.model),
            ("Size", &self.size),
            ("Colour", &self.colour),
            ("Price", &self.price),
            ("MRP", &self.mrp),
            ("Other details", &self.other),
            ("Top line", &self.top),
        ]
    }

    /// Whether it can be printed, or what to change, in the words of the box.
    pub fn check(&self) -> Result<(), String> {
        for (name, text) in self.boxes() {
            if text.chars().count() > MAX_WORDS {
                return Err(format!("{name} is too long for a label. Keep it to {MAX_WORDS} letters."));
            }
        }
        let code = self.code.trim();
        if code.is_empty() {
            return Err("Type what the scanner should read, or press New code.".into());
        }
        if code.chars().any(char::is_control) {
            return Err("The code has a line break or tab in it. Type it on one line.".into());
        }
        if self.barcode {
            if !code.chars().all(|c| (' '..='~').contains(&c)) {
                return Err("A barcode can carry only English letters, numbers, and simple signs. Choose QR code for this.".into());
            }
            if code.chars().count() > MAX_BARCODE {
                return Err(format!("A barcode can carry up to {MAX_BARCODE} characters. Choose QR code for a longer code."));
            }
        } else if code.chars().count() > MAX_QR {
            return Err(format!("A QR code on a label can carry up to {MAX_QR} characters; more would be too small to scan."));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label() -> Label {
        Label { code: made_code(1), show_code: true, brand: "Jockey".into(), item: "Vest".into(), model: "RN".into(), size: "M".into(), colour: "Blue".into(), price: "299".into(), ..Default::default() }
    }

    #[test]
    fn made_codes_are_their_own() {
        assert_eq!(made_code(1), "9900000001");
        assert_eq!(made_code(12_345_678), "9912345678");
        assert_eq!(made_number("9900000042"), Some(42));
        // The shop's own codes and brand barcodes are not made codes.
        assert_eq!(made_number("2000000000015"), None);
        assert_eq!(made_number("8901234567890"), None);
        assert_eq!(made_number("99000001"), None);
        assert_eq!(made_number("99ABCDEFGH"), None);
    }

    #[test]
    fn the_lines_print_as_the_shops_tags_do() {
        let l = label();
        assert_eq!(l.name(), "Vest RN");
        assert_eq!(l.detail(), "M · Blue");
        assert_eq!(l.price_text(), "₹299");
        assert_eq!(l.mrp_text(), "");
        assert_eq!(Label { mrp: "1299".into(), ..l.clone() }.mrp_text(), "MRP ₹1,299");
        assert_eq!(l.title(), "Jockey Vest RN · M · Blue · ₹299");
        assert_eq!(Label { colour: String::new(), ..l.clone() }.detail(), "M");
        // A price that is not a plain amount prints as typed.
        assert_eq!(amount_text(" ₹150 a metre "), "₹150 a metre");
        assert_eq!(amount_text("1,299.50"), "₹1,299.50");
        assert_eq!(amount_text(""), "");
        // A label with only a code is called by its code.
        assert_eq!(Label { code: " 9900000007 ".into(), ..Default::default() }.title(), "9900000007");
    }

    #[test]
    fn what_cannot_print_is_explained() {
        assert!(label().check().is_ok());
        assert!(Label { code: "  ".into(), ..label() }.check().unwrap_err().contains("New code"));
        assert!(Label { brand: "x".repeat(61), ..label() }.check().unwrap_err().starts_with("Brand is too long"));
        assert!(Label { code: "कोड".into(), barcode: true, ..label() }.check().unwrap_err().contains("Choose QR code"));
        assert!(Label { code: "कोड".into(), ..label() }.check().is_ok());
        assert!(Label { code: "A".repeat(31), barcode: true, ..label() }.check().unwrap_err().contains("up to 30"));
        assert!(Label { code: "upi://pay?pa=someone@bank&pn=Someone".into(), ..label() }.check().is_ok());
        assert!(Label { code: "x".repeat(151), ..label() }.check().unwrap_err().contains("up to 150"));
    }
}
