//! QR codes for UPI payment links (UPI QR PRD §6, §7): the same matrix is drawn as SVG on
//! printed documents and as pixels on screen, so what the customer scans is identical.

use qrcodegen::{QrCode, QrCodeEcc};

/// A QR code's dark and light modules, without the quiet zone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    /// Modules per side.
    pub size: usize,
    /// Row by row, `true` for a dark module.
    pub dark: Vec<bool>,
}

impl QrMatrix {
    /// Encodes `text` with medium error correction (about 15% of the code can be damaged or
    /// smudged and it still scans), which keeps a UPI link small enough to print 25 mm wide
    /// on a 58 mm receipt.
    pub fn encode(text: &str) -> Result<QrMatrix, String> {
        let qr = QrCode::encode_text(text, QrCodeEcc::Medium).map_err(|_| "The payment link is too long for a QR code".to_string())?;
        let size = qr.size() as usize;
        let mut dark = Vec::with_capacity(size * size);
        for y in 0..size as i32 {
            for x in 0..size as i32 {
                dark.push(qr.get_module(x, y));
            }
        }
        Ok(QrMatrix { size, dark })
    }

    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        x < self.size && y < self.size && self.dark[y * self.size + x]
    }

    /// SVG with a 4-module white quiet zone, one path of unit squares, and crisp edges.
    pub fn svg(&self) -> String {
        self.svg_with_quiet(4)
    }

    /// SVG with `quiet` white modules on every side.
    pub fn svg_with_quiet(&self, quiet: usize) -> String {
        let n = self.size + 2 * quiet;
        let mut path = String::new();
        for y in 0..self.size {
            for x in 0..self.size {
                if self.is_dark(x, y) {
                    path.push_str(&format!("M{} {}h1v1h-1z", x + quiet, y + quiet));
                }
            }
        }
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {n} {n}\" shape-rendering=\"crispEdges\"><rect width=\"{n}\" height=\"{n}\" fill=\"#fff\"/><path d=\"{path}\" fill=\"#000\"/></svg>"
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upi_link_fits_a_small_qr() {
        let link = "upi://pay?pa=demosilks@sbi&pn=Demo%20Silks&am=1499.00&cu=INR&tn=Bill%20INV%2F2026-27%2F0042";
        let m = QrMatrix::encode(link).unwrap();
        // Version 6 or smaller: 41 modules plus the quiet zone, so each is about 0.65 mm when
        // printed 32 mm wide on a 58 mm receipt (five dots on a 203 dpi thermal printer).
        assert!(m.size <= 41, "{} modules", m.size);
        // Finder pattern in the top-left corner: a dark 7×7 ring around a light ring.
        assert!(m.is_dark(0, 0) && m.is_dark(6, 6) && !m.is_dark(1, 1) && m.is_dark(3, 3));
        let svg = m.svg();
        assert!(svg.starts_with("<svg") && svg.contains("crispEdges") && svg.contains("M4 4h1v1h-1z"));
    }
}
