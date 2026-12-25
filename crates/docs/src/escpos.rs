//! Bills and slips straight to a thermal printer as printer dots (ESC/POS raster), for
//! printers whose driver prints PDFs badly or not at all (PRD §18.2; 2026-11-21). The page is
//! laid out by the same template as the PDF, drawn at the printer's 8 dots per millimetre
//! (203 dpi), turned into black and white dots, and sent as:
//!
//! - `ESC @` to start clean;
//! - blank rows as paper feeds (`ESC J n`), so white space costs nothing to send;
//! - the rest as raster bands of at most 48 rows (`GS v 0`), small enough that a printer
//!   without flow control does not lose part of a band;
//! - a few lines of feed and a partial cut (`GS V 66 0`).
//!
//! What the printer gets is checked by [`decode`], which reads a job back into dots.

/// Dots per millimetre on 203 dpi thermal printers.
pub const DOTS_PER_MM: f64 = 8.0;

/// The most rows in one raster band.
const BAND: usize = 48;

/// A dot is black when it is at least half covered.
pub const MIDDLE_GREY: u32 = 128;

/// Black and white dots, row by row; each row is `width / 8` bytes, the leftmost dot in the
/// highest bit, 1 for black.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub bits: Vec<u8>,
}

impl Bitmap {
    fn row_bytes(&self) -> usize {
        self.width as usize / 8
    }

    fn row(&self, y: usize) -> &[u8] {
        let n = self.row_bytes();
        &self.bits[y * n..(y + 1) * n]
    }

    /// From premultiplied RGBA pixels (as the renderer draws them), each dot black when the
    /// pixel over white paper is darker than `cut`, out of 255 ([`MIDDLE_GREY`], or lighter for
    /// small words); the width is cut or padded to `width` dots (a multiple of 8).
    pub fn from_rgba(px_width: u32, px_height: u32, rgba: &[u8], width: u32, cut: u32) -> Bitmap {
        let width = width / 8 * 8;
        let n = width as usize / 8;
        let mut bits = vec![0u8; n * px_height as usize];
        for y in 0..px_height as usize {
            for x in 0..(px_width.min(width)) as usize {
                let i = (y * px_width as usize + x) * 4;
                let a = rgba[i + 3] as u32;
                // Over white: premultiplied colour plus the white showing through.
                let over = |c: u8| c as u32 + (255 - a);
                let lum = (over(rgba[i]) * 299 + over(rgba[i + 1]) * 587 + over(rgba[i + 2]) * 114) / 1000;
                if lum < cut {
                    bits[y * n + x / 8] |= 0x80 >> (x % 8);
                }
            }
        }
        Bitmap { width, height: px_height, bits }
    }
}

/// The bytes for a printer: each page in turn, then a feed and a cut when `cut`.
pub fn job(pages: &[Bitmap], cut: bool) -> Vec<u8> {
    let mut out = vec![0x1B, 0x40];
    for page in pages {
        let n = page.row_bytes();
        let mut y = 0;
        while y < page.height as usize {
            if page.row(y).iter().all(|b| *b == 0) {
                let mut blank = 0;
                while y < page.height as usize && page.row(y).iter().all(|b| *b == 0) {
                    blank += 1;
                    y += 1;
                }
                while blank > 0 {
                    let step = blank.min(255);
                    out.extend_from_slice(&[0x1B, 0x4A, step as u8]);
                    blank -= step;
                }
                continue;
            }
            let start = y;
            while y < page.height as usize && y - start < BAND && page.row(y).iter().any(|b| *b != 0) {
                y += 1;
            }
            let rows = y - start;
            out.extend_from_slice(&[0x1D, 0x76, 0x30, 0x00, (n & 0xFF) as u8, (n >> 8) as u8, (rows & 0xFF) as u8, (rows >> 8) as u8]);
            out.extend_from_slice(&page.bits[start * n..y * n]);
        }
    }
    if cut {
        out.extend_from_slice(&[0x1B, 0x64, 0x04, 0x1D, 0x56, 0x42, 0x00]);
    }
    out
}

/// Reads a job back into one bitmap (bands and feeds in order), and whether it cuts: what the
/// printer would put on paper.
pub fn decode(bytes: &[u8]) -> Option<(Bitmap, bool)> {
    let (mut i, mut width, mut bits, mut height, mut cut) = (0usize, 0u32, Vec::new(), 0u32, false);
    while i < bytes.len() {
        match bytes.get(i..i + 2)? {
            [0x1B, 0x40] => i += 2,
            [0x1B, 0x4A] => {
                let rows = *bytes.get(i + 2)? as u32;
                bits.extend(std::iter::repeat_n(0u8, (width as usize / 8) * rows as usize));
                height += rows;
                i += 3;
            }
            [0x1B, 0x64] => i += 3,
            [0x1D, 0x56] => {
                cut = true;
                i += 4;
            }
            [0x1D, 0x76] => {
                let h = bytes.get(i..i + 8)?;
                let n = h[4] as usize | (h[5] as usize) << 8;
                let rows = h[6] as usize | (h[7] as usize) << 8;
                if width == 0 {
                    width = n as u32 * 8;
                    // Feeds before the first band had no width yet.
                    bits = vec![0; n * height as usize];
                }
                bits.extend_from_slice(bytes.get(i + 8..i + 8 + n * rows)?);
                height += rows as u32;
                i += 8 + n * rows;
            }
            _ => return None,
        }
    }
    Some((Bitmap { width, height, bits }, cut))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_rows_feed_and_dark_rows_go_in_bands_of_48() {
        // 16 dots wide: 2 blank rows, 100 rows with a dot, 300 blank rows.
        let mut bits = vec![0u8; 2 * 402];
        for y in 2..102 {
            bits[y * 2] = 0x80;
        }
        let page = Bitmap { width: 16, height: 402, bits };
        let j = job(std::slice::from_ref(&page), true);
        assert_eq!(&j[..5], &[0x1B, 0x40, 0x1B, 0x4A, 2]);
        // Bands of 48, 48, and 4 rows.
        assert_eq!(&j[5..13], &[0x1D, 0x76, 0x30, 0, 2, 0, 48, 0]);
        let bands: Vec<usize> = j.windows(4).enumerate().filter(|(_, w)| w[..3] == [0x1D, 0x76, 0x30]).map(|(i, _)| j[i + 6] as usize).collect();
        assert_eq!(bands, [48, 48, 4]);
        // 300 blank rows: a feed of 255 and one of 45; then feed and cut.
        assert!(j.windows(6).any(|w| w == [0x1B, 0x4A, 255, 0x1B, 0x4A, 45]));
        assert!(j.ends_with(&[0x1B, 0x64, 0x04, 0x1D, 0x56, 0x42, 0x00]));
        // Read back, it is the page.
        let (back, cut) = decode(&j).unwrap();
        assert!(cut);
        assert_eq!(back, page);
    }

    #[test]
    fn pixels_over_white_become_dots() {
        // Black, white, mid grey, and transparent (white paper) pixels.
        let rgba = [0, 0, 0, 255, 255, 255, 255, 255, 100, 100, 100, 255, 0, 0, 0, 0];
        let b = Bitmap::from_rgba(4, 1, &rgba, 8, MIDDLE_GREY);
        assert_eq!(b.bits, [0b1010_0000]);
    }
}
