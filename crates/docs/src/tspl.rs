//! Price tags straight to a label printer in TSPL, the command language of most shop label
//! printers (PRD §7.3, §18.2; 2026-11-21). The shop's old program sent TSPL to its label
//! printer as RAW data; a label printer without a good driver prints these where pictures
//! through a driver do not. Each row of labels is drawn by the same template as the PDF at the
//! printer's 8 dots per millimetre and sent as one `BITMAP`, with the settings the old program
//! used (speed 4, darkness 10, tear-off), turned half a turn so tags come out the way the old
//! ones did.
//! The size sent is a label and the gap after it (the shop's 24 mm stickers 27.4 mm apart),
//! as the old program sent: the shop's printer steps exactly that far for each label, and a
//! label size without the gap drifts by the gap on every label (seen on paper 2026-11-22).

use crate::escpos::Bitmap;

/// The commands for `rows` (one bitmap per row of labels across the roll) on a roll whose row
/// is `width_mm` × `height_mm` with `gap_mm` to the next row.
pub fn job(rows: &[Bitmap], width_mm: f64, height_mm: f64, gap_mm: f64) -> Vec<u8> {
    let mut out = format!(
        "SIZE {} mm,{} mm\r\nSPEED 4\r\nDENSITY 10\r\nDIRECTION 0,0\r\nREFERENCE 0,0\r\nOFFSET 0 mm\r\nSHIFT 0\r\nSET PEEL OFF\r\nSET CUTTER OFF\r\nSET TEAR ON\r\n",
        mm(width_mm),
        mm(height_mm + gap_mm)
    )
    .into_bytes();
    // Turned half a turn, the label's top is the far end of the step: the gap comes first.
    let y = (gap_mm * crate::escpos::DOTS_PER_MM).round() as u32;
    for row in rows {
        let n = row.width as usize / 8;
        out.extend_from_slice(format!("CLS\r\nBITMAP 0,{y},{n},{},0,", row.height).as_bytes());
        // In TSPL a 0 bit prints.
        // Turned here rather than with DIRECTION 1, as the old program did: this printer puts a
        // label turned by DIRECTION 1 about 2.5 mm low (seen on paper 2026-11-22).
        out.extend(turned(row).bits.iter().map(|b| !b));
        out.extend_from_slice(b"\r\nPRINT 1,1\r\n");
    }
    out
}

/// The bitmap turned half a turn: rows in reverse, and each row's dots in reverse.
fn turned(b: &Bitmap) -> Bitmap {
    let n = b.width as usize / 8;
    let mut bits = Vec::with_capacity(b.bits.len());
    for y in (0..b.height as usize).rev() {
        bits.extend(b.bits[y * n..(y + 1) * n].iter().rev().map(|x| x.reverse_bits()));
    }
    Bitmap { width: b.width, height: b.height, bits }
}

/// "50.8", "27.4", "25": a size as TSPL reads it.
fn mm(v: f64) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

/// Reads a job back into its rows of dots (1 for black), as the printer would print them.
pub fn decode(bytes: &[u8]) -> Option<Vec<Bitmap>> {
    let mut rows = Vec::new();
    let mut i = 0;
    while let Some(at) = find(&bytes[i..], b"BITMAP ") {
        let start = i + at + 7;
        let comma = |from: usize, k: usize| -> Option<usize> { bytes[from..].iter().enumerate().filter(|(_, b)| **b == b',').nth(k).map(|(j, _)| from + j) };
        let end = comma(start, 4)?;
        let fields: Vec<usize> = std::str::from_utf8(&bytes[start..end]).ok()?.split(',').map(|f| f.trim().parse().ok()).collect::<Option<_>>()?;
        let (n, h) = (fields[2], fields[3]);
        let data = bytes.get(end + 1..end + 1 + n * h)?;
        rows.push(turned(&Bitmap { width: (n * 8) as u32, height: h as u32, bits: data.iter().map(|b| !b).collect() }));
        i = end + 1 + n * h;
    }
    Some(rows)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_print_as_bitmaps_with_the_old_programs_settings() {
        let row = Bitmap { width: 16, height: 2, bits: vec![0x80, 0x00, 0x00, 0x01] };
        // The shop's 24 mm stickers, 3.4 mm apart: a 27.4 mm step, the label after the gap.
        let j = job(&[row.clone(), row.clone()], 50.8, 24.0, 3.4);
        let text = String::from_utf8_lossy(&j);
        assert!(text.starts_with("SIZE 50.8 mm,27.4 mm\r\nSPEED 4\r\nDENSITY 10\r\nDIRECTION 0,0\r\n"));
        assert_eq!(text.matches("PRINT 1,1").count(), 2);
        // Black is a 0 bit, and the label is sent turned half a turn: the last dot first.
        let at = find(&j, b"BITMAP 0,27,2,2,0,").unwrap() + 18;
        assert_eq!(&j[at..at + 4], &[0x7F, 0xFF, 0xFF, 0xFE]);
        let one = Bitmap { width: 16, height: 2, bits: vec![0x80, 0x00, 0x00, 0x00] };
        let j = job(std::slice::from_ref(&one), 50.8, 25.0, 0.0);
        let at = find(&j, b"BITMAP 0,0,2,2,0,").unwrap() + 17;
        assert_eq!(&j[at..at + 4], &[0xFF, 0xFF, 0xFF, 0xFE]);
        assert_eq!(decode(&j).unwrap(), vec![one]);
        assert_eq!(decode(&job(&[row.clone(), row.clone()], 50.8, 24.0, 3.4)).unwrap(), vec![row.clone(), row]);
        assert_eq!(mm(25.0), "25");
    }
}
