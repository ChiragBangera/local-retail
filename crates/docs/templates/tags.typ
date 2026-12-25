#import "common.typ": sans
#let d = json(bytes(sys.inputs.data))
// Not `w`/`h`: `h` is Typst's horizontal space.
#let lw = d.width_mm * 1mm
#let lh = d.height_mm * 1mm
#let gap = d.gap_mm * 1mm
#let n = d.across
#let s = d.show
// Text grows on taller labels and shrinks on small ones.
#let k = calc.min(calc.max(d.height_mm / 25, 0.8), 1.5)
#set page(width: n * lw + (n - 1) * gap, height: lh, margin: 0mm)
#set text(font: sans, size: 6.5pt * k)
#set par(leading: 0.25em, justify: false)

// Small words are heavier than plain text, whose strokes are one dot wide at these sizes and
// print faint (the user, 2026-12-25). The code's font has one weight and stays as it is: an
// outline round it fills the zeros, which then read as eights.
#let small(size, body) = text(size: size, weight: "semibold", body)
#let mono(body) = text(size: 5pt * k, font: ("DejaVu Sans Mono",), body)

// Beside a QR code: one line each, top to bottom, at `f` times the base sizes. The code as
// text sits above the QR code instead (the user, 2026-11-22).
#let words(t, f) = {
  let lines = ()
  if s.shop and t.shop_name != "" { lines.push(small(5pt * f, t.shop_name)) }
  if s.brand and t.brand != "" { lines.push(text(size: 6pt * f, weight: "bold", t.brand)) }
  if s.name { lines.push(text(size: 6.5pt * f, weight: "bold", t.name)) }
  if s.detail and t.detail != "" { lines.push(small(6.5pt * f, t.detail)) }
  if t.at("extra", default: "") != "" { lines.push(small(6pt * f, t.extra)) }
  if s.price { lines.push(text(size: 9pt * f, weight: "bold", t.price)) }
  if s.mrp and t.mrp != "" { lines.push(small(5.5pt * f, t.mrp)) }
  stack(dir: ttb, spacing: 0.7mm * f, ..lines)
}

// The words as big as fit beside the QR code (2026-11-22, the user: the text and code can use
// more of the label), wrapping long names, but no bigger than a long name gets: on paper the
// user liked a long name's size better than a short name filling the label.
#let fitted(t, tw, th) = context {
  let f = 0.7
  for c in (1.3, 1.2, 1.1, 1.0, 0.9, 0.8) {
    let m = measure(block(width: tw, words(t, c)))
    if m.height <= th and m.width <= tw {
      f = c
      break
    }
  }
  words(t, f)
}

#let qr-label(t) = {
  // With the code above it, the QR shrinks to leave room for that line.
  let side = if s.code { calc.min(d.qr_mm * 1mm, lh - 3mm - 2.8mm * k) } else { d.qr_mm * 1mm }
  let code = if s.code { stack(dir: ttb, spacing: 0.4mm, mono(t.code), image(bytes(t.qr), format: "svg", width: side)) } else { image(bytes(t.qr), format: "svg", width: side) }
  grid(
    columns: (side, 1fr),
    column-gutter: 1.5mm,
    align: (center + horizon, left + horizon),
    code,
    fitted(t, lw - 3mm - side - 1.5mm, lh - 3mm),
  )
}

// Text above a barcode at `f` times the base sizes.
#let bar-words(t, f) = {
  // The brand prints even when the name does not (a label from the barcode generator may
  // have only a brand).
  let parts = ()
  if s.brand and t.brand != "" { parts.push(t.brand) }
  if s.name and t.name != "" { parts.push(t.name) }
  let name = parts.join(" ")
  let detail = s.detail and t.detail != ""
  let mrp = s.mrp and t.mrp != ""
  set text(size: 6.5pt * k * f)
  if s.shop and t.shop_name != "" [#small(5pt * k * f, t.shop_name) \ ]
  if name != "" [#text(weight: "bold")[#name]]
  if s.price [#h(1fr) #text(size: 9pt * k * f, weight: "bold")[#t.price]]
  if (name != "" or s.price) and (detail or mrp) [ \ ]
  if detail [#small(6.5pt * k * f, t.detail)]
  // As big as the details beside it: smaller, its nines fill up and read as eights.
  if mrp [#h(1fr) #small(6.5pt * k * f, t.mrp)]
  if t.at("extra", default: "") != "" {
    if name != "" or s.price or detail or mrp [ \ ]
    small(6pt * k * f, t.extra)
  }
}

// Text above a barcode, the code under it, with the text at `f` times the base sizes.
#let bar-body(t, f) = {
  bar-words(t, f)
  v(0.6mm)
  let m = t.bars.len()
  let mw = (lw - 3mm) / m
  box(height: 7mm * k, width: 100%)[
    #for (j, b) in t.bars.clusters().enumerate() {
      if b == "1" { place(dx: j * mw, rect(width: mw + 0.02mm, height: 7mm * k, fill: black, stroke: none)) }
    }
  ]
  if s.code { align(center, mono(t.code)) }
}

// The text is as big as before when the label has room; with more lines than fit (the
// barcode generator's labels can have many), it gets smaller until the whole label fits
// instead of running off its top and bottom. The bars never shrink.
#let bar-label(t) = context {
  let f = 0.6
  for c in (1.0, 0.9, 0.8, 0.7) {
    if measure(block(width: lw - 3mm, bar-body(t, c))).height <= lh - 3mm {
      f = c
      break
    }
  }
  bar-body(t, f)
}

#let label(t) = box(width: lw, height: lh, inset: 1.5mm, clip: true, align(horizon,
  if d.qr_mm > 0 { qr-label(t) } else { bar-label(t) },
))

#let turned(t) = if d.upside_down { rotate(180deg, label(t)) } else { label(t) }

// The nudge moves the printed row as the printer sees it, whichever way up the tags are.
#for (i, row) in d.tags.chunks(n).enumerate() {
  if i > 0 { pagebreak() }
  move(dx: d.nudge_x_mm * 1mm, dy: d.nudge_y_mm * 1mm, stack(dir: ltr, spacing: gap, ..row.map(turned)))
}
