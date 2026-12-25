//! Price tags straight to a label printer in TSPL, the command language of most shop label
//! printers (PRD §7.3, §18.2; 2026-11-21). The shop's old program sent TSPL to its label
//! printer as RAW data; a label printer without a good driver prints these where pictures
//! through a driver do not. Each row of labels is drawn by the same template as the PDF at the
//! printer's 8 dots per millimetre and sent as one `BITMAP`, with how dark it prints ([`Heat`])
//! and tear-off, turned half a turn so tags come out the way the old program's did.
//! The printer gets to the next label in one of two ways ([`Feed`]). By steps, the size sent is
//! a label and the gap after it (the shop's 24 mm stickers 27.4 mm apart), as the old program
//! sent: the shop's printer steps exactly that far for each label, and a label size without the
//! gap drifts by the gap on every label (seen on paper 2026-11-22). By gaps, the label and the
//! gap are sent apart and the printer's sensor finds each label's edge, so a small error in
//! every step does not add up down the roll (the user, 2026-12-19: tags slid up and down).

use crate::escpos::Bitmap;

/// How the printer gets from one label to the next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feed {
    /// A label and its gap at a time, by the motor alone, as the shop's old program did.
    Steps,
    /// To the next label's edge, which the printer's gap sensor finds. With `learn` it first
    /// feeds a few labels to measure them and their gaps (the test sticker).
    Gaps { learn: bool },
}

/// How dark the printer prints: its heat (0 to 15) and its speed in inches a second. A slower
/// roll takes more of the ribbon, so darker is both hotter and slower.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Heat {
    pub density: u8,
    pub speed: u8,
}

impl Heat {
    /// What the shop's old program used.
    pub const NORMAL: Heat = Heat { density: 10, speed: 4 };
    pub const DARK: Heat = Heat { density: 12, speed: 3 };
    pub const DARKEST: Heat = Heat { density: 15, speed: 2 };
}

/// The commands for `rows` (one bitmap per row of labels across the roll) on a roll whose row
/// is `width_mm` × `height_mm` with `gap_mm` to the next row. A roll without gaps has no edges
/// to find, so it always goes by steps.
pub fn job(rows: &[Bitmap], width_mm: f64, height_mm: f64, gap_mm: f64, feed: Feed, heat: Heat) -> Vec<u8> {
    let find = matches!(feed, Feed::Gaps { .. }) && gap_mm > 0.0;
    // The gap is always sent, so the printer never goes by one it was given before. 0,0 is a
    // roll without gaps: it steps the size alone.
    let size = if find {
        format!("SIZE {} mm,{} mm\r\nGAP {} mm,0 mm\r\n", mm(width_mm), mm(height_mm), mm(gap_mm))
    } else {
        format!("SIZE {} mm,{} mm\r\nGAP 0,0\r\n", mm(width_mm), mm(height_mm + gap_mm))
    };
    // Measuring may change the size and gap the printer holds, so both are sent again after it.
    let learn = if find && feed == (Feed::Gaps { learn: true }) { format!("{size}GAPDETECT\r\n") } else { String::new() };
    let Heat { density, speed } = heat;
    let mut out = format!(
        "{learn}{size}SPEED {speed}\r\nDENSITY {density}\r\nDIRECTION 0,0\r\nREFERENCE 0,0\r\nOFFSET 0 mm\r\nSHIFT 0\r\nSET PEEL OFF\r\nSET CUTTER OFF\r\nSET TEAR ON\r\n"
    )
    .into_bytes();
    // Turned half a turn, the label's top is the far end of the step: the gap comes first. From
    // an edge the sensor found, the label starts straight away.
    let y = if find { 0 } else { (gap_mm * crate::escpos::DOTS_PER_MM).round() as u32 };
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
        let j = job(&[row.clone(), row.clone()], 50.8, 24.0, 3.4, Feed::Steps, Heat::NORMAL);
        let text = String::from_utf8_lossy(&j);
        assert!(text.starts_with("SIZE 50.8 mm,27.4 mm\r\nGAP 0,0\r\nSPEED 4\r\nDENSITY 10\r\nDIRECTION 0,0\r\n"));
        assert_eq!(text.matches("PRINT 1,1").count(), 2);
        // Black is a 0 bit, and the label is sent turned half a turn: the last dot first.
        let at = find(&j, b"BITMAP 0,27,2,2,0,").unwrap() + 18;
        assert_eq!(&j[at..at + 4], &[0x7F, 0xFF, 0xFF, 0xFE]);
        let one = Bitmap { width: 16, height: 2, bits: vec![0x80, 0x00, 0x00, 0x00] };
        let j = job(std::slice::from_ref(&one), 50.8, 25.0, 0.0, Feed::Steps, Heat::NORMAL);
        let at = find(&j, b"BITMAP 0,0,2,2,0,").unwrap() + 17;
        assert_eq!(&j[at..at + 4], &[0xFF, 0xFF, 0xFF, 0xFE]);
        assert_eq!(decode(&j).unwrap(), vec![one]);
        assert_eq!(decode(&job(&[row.clone(), row.clone()], 50.8, 24.0, 3.4, Feed::Steps, Heat::NORMAL)).unwrap(), vec![row.clone(), row]);
        assert_eq!(mm(25.0), "25");
    }

    /// Each darkness sends its own heat and speed, once and after any measuring of the roll,
    /// and the dots stay the same.
    #[test]
    fn darker_tags_are_hotter_and_slower() {
        let row = Bitmap { width: 16, height: 2, bits: vec![0x80, 0x00, 0x00, 0x01] };
        for feed in [Feed::Steps, Feed::Gaps { learn: true }] {
            for (heat, lines) in [(Heat::NORMAL, "SPEED 4\r\nDENSITY 10\r\n"), (Heat::DARK, "SPEED 3\r\nDENSITY 12\r\n"), (Heat::DARKEST, "SPEED 2\r\nDENSITY 15\r\n")] {
                let j = job(std::slice::from_ref(&row), 50.8, 24.0, 3.4, feed, heat);
                let text = String::from_utf8_lossy(&j);
                assert!(text.matches("SPEED").count() == 1 && text.matches("DENSITY").count() == 1, "{text}");
                assert!(text.find(lines) > text.find("GAPDETECT"), "{text}");
                assert_eq!(decode(&j).unwrap(), vec![row.clone()]);
            }
        }
    }

    /// Lined up on every label (2026-12-19): the label and its gap go apart, the label starts at
    /// the edge the sensor finds, and only the test sticker makes the printer measure the roll.
    #[test]
    fn the_sensor_finds_every_label() {
        let row = Bitmap { width: 16, height: 2, bits: vec![0x80, 0x00, 0x00, 0x01] };
        let rows = [row.clone(), row.clone(), row];
        let print = job(&rows, 50.8, 24.0, 3.4, Feed::Gaps { learn: false }, Heat::NORMAL);
        let text = String::from_utf8_lossy(&print);
        assert!(text.starts_with("SIZE 50.8 mm,24 mm\r\nGAP 3.4 mm,0 mm\r\nSPEED 4\r\n"), "{text}");
        assert!(!text.contains("GAPDETECT"));
        assert_eq!(text.matches("BITMAP 0,0,2,2,0,").count(), 3);
        assert_eq!(decode(&print).unwrap(), rows);
        // The test sticker: the size and gap, the measuring, then the same job from the top.
        let test = job(&rows, 50.8, 24.0, 3.4, Feed::Gaps { learn: true }, Heat::NORMAL);
        assert_eq!(test.strip_prefix(b"SIZE 50.8 mm,24 mm\r\nGAP 3.4 mm,0 mm\r\nGAPDETECT\r\n".as_slice()).unwrap(), print);
        // No gaps on the roll: nothing to find or measure, so it steps.
        assert_eq!(job(&rows, 50.8, 24.0, 0.0, Feed::Gaps { learn: true }, Heat::NORMAL), job(&rows, 50.8, 24.0, 0.0, Feed::Steps, Heat::NORMAL));
    }
}
