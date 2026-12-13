// A short note on the bill printer: a title, one big line (the owner's recovery code) or a QR
// with lines in a fixed-width font (the backup recovery key), a few lines under it, and a footer.
#import "common.typ": sans, muted, thermal-line, thermal-margin
#let d = json(bytes(sys.inputs.data))
#let w = thermal-line(d.width)
#let fs = if d.width == "58" { 7.5pt } else { 8.5pt }

#set page(width: w, height: auto, margin: (x: thermal-margin, y: 4mm))
#set text(font: sans, size: fs)
#set par(leading: 0.4em)

#align(center)[
  #text(size: fs + 3pt, weight: "bold")[#d.shop_name] \
  #v(1mm)
  *#d.title*
]
#line(length: 100%, stroke: (dash: "dashed", thickness: 0.5pt))
#if d.big != "" [#align(center)[#text(size: fs + 6pt, weight: "bold", tracking: 0.08em)[#d.big]]]
#if d.qr != "" [
  #align(center)[#image(bytes(d.qr), format: "svg", width: if d.width == "58" { 30mm } else { 38mm })]
]
#if d.code.len() > 0 [
  #align(center)[#text(font: "DejaVu Sans Mono", size: fs + 1.5pt, weight: "bold")[#for c in d.code [#c \ ]]]
]
#line(length: 100%, stroke: (dash: "dashed", thickness: 0.5pt))
#for l in d.lines [#l \ ]
#if d.footer != "" [
  #v(1mm)
  #text(size: fs - 0.5pt)[#d.footer]
]
