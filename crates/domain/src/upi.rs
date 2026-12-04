//! UPI payment links for the QR printed on bills, slips, and statements (UPI QR PRD §6).
//!
//! The QR holds a standard `upi://pay` link: the shop's UPI ID, the payee name the
//! customer's app shows, the exact amount, INR, and a note naming the document. No
//! customer data goes in it.

use crate::money::Paise;

/// Checks a UPI ID (virtual payment address) such as `demosilks@sbi` and returns it in
/// lower case without spaces. The part before `@` is letters, digits, dots, hyphens, or
/// underscores; the part after is the bank's or app's handle (letters and digits, maybe
/// with dots).
pub fn validate_upi_id(input: &str) -> Result<String, String> {
    let id = input.trim().to_ascii_lowercase();
    if id.is_empty() {
        return Err("Enter the UPI ID, like demosilks@sbi".into());
    }
    if id.chars().any(char::is_whitespace) {
        return Err("A UPI ID has no spaces, like demosilks@sbi".into());
    }
    let Some((name, handle)) = id.split_once('@') else {
        return Err("A UPI ID has an @ in it, like demosilks@sbi".into());
    };
    if handle.contains('@') {
        return Err("A UPI ID has only one @, like demosilks@sbi".into());
    }
    let name_ok = (2..=256).contains(&name.len()) && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if !name_ok {
        return Err("The part before @ can only have letters, numbers, dots, hyphens, or underscores".into());
    }
    let handle_ok = (2..=64).contains(&handle.len())
        && handle.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
        && handle.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && !handle.ends_with('.');
    if !handle_ok {
        return Err("The part after @ is the bank's or app's name, like sbi, okhdfcbank, or ybl".into());
    }
    Ok(id)
}

/// What a UPI QR asks the customer's app to pay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpiRequest {
    /// The shop's UPI ID (`pa`).
    pub upi_id: String,
    /// The name the customer's app shows (`pn`).
    pub payee_name: String,
    /// The exact amount (`am`), in rupees and paise.
    pub amount: Paise,
    /// The note (`tn`), e.g. "Bill INV/2026-27/0042".
    pub note: String,
    /// The document number as the transaction reference (`tr`), sent only with a
    /// merchant category code, because some apps refuse merchant fields on personal IDs.
    pub reference: String,
    /// The merchant category code the bank gave a business UPI ID (`mc`), or empty.
    pub merchant_code: String,
}

impl UpiRequest {
    /// The `upi://pay` link, with every value percent-encoded.
    pub fn link(&self) -> String {
        let mut out = format!(
            "upi://pay?pa={}&pn={}&am={}&cu=INR",
            encode(&self.upi_id),
            encode(self.payee_name.trim()),
            self.amount.to_plain()
        );
        if !self.merchant_code.trim().is_empty() {
            out.push_str(&format!("&mc={}", encode(self.merchant_code.trim())));
            if !self.reference.trim().is_empty() {
                out.push_str(&format!("&tr={}", encode(self.reference.trim())));
            }
        }
        if !self.note.trim().is_empty() {
            out.push_str(&format!("&tn={}", encode(self.note.trim())));
        }
        out
    }
}

/// Percent-encodes everything but letters, digits, `-._~`, and the `@` of a UPI ID.
fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'@') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A payment-reference number (UTR) typed from the shop's phone: 12 digits for UPI. Empty
/// is allowed, since it is optional.
pub fn validate_utr(input: &str) -> Result<String, String> {
    let t: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    if t.is_empty() {
        return Ok(t);
    }
    if t.len() != 12 || !t.chars().all(|c| c.is_ascii_digit()) {
        return Err("The UPI reference (UTR) is 12 digits. Leave it empty if you do not have it".into());
    }
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upi_ids() {
        assert_eq!(validate_upi_id(" DemoSilks@SBI ").unwrap(), "demosilks@sbi");
        assert_eq!(validate_upi_id("ravi.kumar-1_x@okhdfcbank").unwrap(), "ravi.kumar-1_x@okhdfcbank");
        assert_eq!(validate_upi_id("9876543210@ybl").unwrap(), "9876543210@ybl");
        for bad in ["", "demosilks", "demo silks@sbi", "a@sbi", "demo@@sbi", "demo@s", "demo@sbi.", "demo@1sbi", "de#mo@sbi", "demo@sb-i"] {
            assert!(validate_upi_id(bad).is_err(), "{bad} should be refused");
        }
    }

    #[test]
    fn link_has_exact_amount_and_note() {
        let r = UpiRequest {
            upi_id: "demosilks@sbi".into(),
            payee_name: "Demo Silks".into(),
            amount: Paise(149_900),
            note: "Bill INV/2026-27/0042".into(),
            reference: "INV/2026-27/0042".into(),
            merchant_code: String::new(),
        };
        assert_eq!(r.link(), "upi://pay?pa=demosilks@sbi&pn=Demo%20Silks&am=1499.00&cu=INR&tn=Bill%20INV%2F2026-27%2F0042");
        let m = UpiRequest { merchant_code: "5651".into(), amount: Paise(49_950), ..r };
        assert_eq!(m.link(), "upi://pay?pa=demosilks@sbi&pn=Demo%20Silks&am=499.50&cu=INR&mc=5651&tr=INV%2F2026-27%2F0042&tn=Bill%20INV%2F2026-27%2F0042");
        let hindi = UpiRequest { payee_name: "श्री".into(), note: String::new(), merchant_code: String::new(), amount: Paise(100), ..m };
        assert_eq!(hindi.link(), "upi://pay?pa=demosilks@sbi&pn=%E0%A4%B6%E0%A5%8D%E0%A4%B0%E0%A5%80&am=1.00&cu=INR");
    }

    #[test]
    fn utr() {
        assert_eq!(validate_utr("").unwrap(), "");
        assert_eq!(validate_utr(" 4321 0987 6543 ").unwrap(), "432109876543");
        assert!(validate_utr("12345").is_err());
        assert!(validate_utr("12345678901a").is_err());
    }
}
