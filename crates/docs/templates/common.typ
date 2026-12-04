// Shared document styling. Fonts fall back per glyph, so Hindi/Kannada names use the
// system's Indic font when the first choice lacks those characters.
#let sans = ("Segoe UI", "Helvetica Neue", "Arial", "Noto Sans", "DejaVu Sans", "Nirmala UI", "Kohinoor Devanagari", "Noto Sans Devanagari", "DejaVu Sans Mono")
#let muted = rgb("#4C525B")
#let rule = rgb("#B8BEC6")

// Thermal printers print a narrower line than the paper roll: 72 mm on 80 mm paper and
// 48 mm on 58 mm paper (576 and 384 dots at 203 dpi). Receipts and slips are exactly that
// wide, so they print full size whether the PDF app prints at actual size or shrinks to fit
// (PRD §18.2).
#let thermal-line(paper) = if paper == "58" { 48mm } else { 72mm }
#let thermal-margin = 1.5mm

// How a bill was paid, one line each: "Paid by UPI to SBI current account ₹750.00" keeps its
// amount on the right like the totals, even when the words wrap on 58 mm paper; a line with
// no amount (the UPI reference under a payment) is a small indented note.
#let pay-lines(payments, gap) = {
  set block(spacing: gap)
  for p in payments {
    let parts = p.split(" ₹")
    if parts.len() > 1 {
      grid(columns: (1fr, auto), column-gutter: 2mm, parts.slice(0, -1).join(" ₹"), "₹" + parts.last())
    } else {
      pad(left: 3mm, text(size: 0.9em, p))
    }
  }
}
