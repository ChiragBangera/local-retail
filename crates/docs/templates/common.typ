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

// What a stitching order, or a bill not paid at once, comes to, what was paid on it and when,
// and what is still to pay, in one box with the figures large: the same on both copies of the
// slip and on the bill (the user, 2026-12-20: neither copy made clear what is owed). `fs` is
// the size of the text around it, `owed` the words beside what is left, and `unpaid` those
// when nothing is paid.
#let money-box(m, fs, owed, unpaid: "No advance paid") = block(width: 100%, stroke: 1.5pt, radius: 1mm, inset: (x: 2.2mm, y: 2mm), breakable: false, layout(size => {
  // On 58 mm paper the words and the figure still share a line.
  let narrow = size.width < 50mm
  let row(size, words, figure, big: 0pt) = grid(
    columns: (1fr, auto),
    column-gutter: 2mm,
    align: (left + horizon, right + horizon),
    text(size: size, weight: "bold", words),
    text(size: size + big, weight: "bold", figure),
  )
  set block(spacing: 1.6mm)
  row(fs + 2.5pt, "Total", m.total)
  for p in m.paid {
    row(fs + 2.5pt, p.label, p.amount)
    for w in p.when { block(above: 1mm, w) }
  }
  if m.paid.len() == 0 { text(size: fs + 2.5pt, weight: "bold", unpaid) }
  line(length: 100%, stroke: 1.2pt)
  if m.left == "" {
    align(center, text(size: fs + 8pt, weight: "bold", if m.settled == "" { "PAID IN FULL" } else { m.settled }))
  } else {
    row(fs + if narrow { 2pt } else { 3.5pt }, owed, m.left, big: if narrow { 8pt } else { 9.5pt })
  }
}))
