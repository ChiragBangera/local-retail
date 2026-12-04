#import "common.typ": sans, muted, rule
#let d = json(bytes(sys.inputs.data))

#set page(paper: "a4", margin: (x: 14mm, y: 12mm), footer: context [
  #set text(size: 7.5pt, fill: muted)
  #d.generated #h(1fr) Page #counter(page).display() of #counter(page).final().first()
])
#set text(font: sans, size: 9pt, lang: "en")
#set par(leading: 0.5em)

#grid(
  columns: (1fr, auto),
  [
    #text(size: 16pt, weight: "bold")[#d.shop_name] \
    #if d.shop_gstin != "" [*GSTIN* #d.shop_gstin]
  ],
  align(right)[
    #text(size: 13pt, weight: "bold")[#d.title] \
    #d.period
  ],
)
#v(2mm)
#line(length: 100%, stroke: 0.6pt + rule)
#if d.summary != "" [
  #v(1mm)
  #text(fill: muted)[#d.summary]
]
// The headline figures, as on the screen: one box each, side by side.
#if d.figures.len() > 0 [
  #v(2mm)
  #grid(
    columns: (1fr,) * d.figures.len(),
    column-gutter: 2mm,
    ..d.figures.map(f => block(width: 100%, inset: 2mm, stroke: 0.4pt + rule, radius: 1mm)[
      #text(size: 8pt, fill: muted)[#f.label] \
      #text(size: 13pt, weight: "bold")[#f.value]
      #if f.note != "" [ \ #text(size: 7.5pt, fill: muted)[#f.note]]
    ]),
  )
]
#v(3mm)

#let n = d.columns.len()
// The row's second line (details), smaller and muted under the first cell.
#let first(r, body) = if r.sub == "" { body } else [#body \ #text(size: 7.5pt, weight: "regular", fill: muted)[#r.sub]]
#table(
  columns: d.columns.map(c => if c.wide { 1fr } else { auto }),
  align: (x, y) => if d.columns.at(x).right { right } else { left },
  stroke: (x, y) => (bottom: if y == 0 { 0.6pt + rule } else { 0.4pt + rule }),
  inset: (x: 1.2mm, y: 1.4mm),
  table.header(..d.columns.map(c => [*#c.label*])),
  ..d.rows.map(r => {
    if r.style == "group" {
      (table.cell(colspan: n, inset: (x: 1.2mm, top: 3mm, bottom: 1.4mm))[#first(r, text(size: 10pt, weight: "bold")[#r.cells.at(0)])],)
    } else if r.style == "total" {
      r.cells.enumerate().map(((i, c)) => if i == 0 { first(r, [*#c*]) } else { [*#c*] })
    } else {
      r.cells.enumerate().map(((i, c)) => if i == 0 { first(r, [#c]) } else { [#c] })
    }
  }).flatten(),
)
#if d.rows.len() == 0 [
  #v(1mm)
  #text(fill: muted)[Nothing to show.]
]
#if d.note != "" [
  #v(2mm)
  #text(size: 8pt, fill: muted)[#d.note]
]
