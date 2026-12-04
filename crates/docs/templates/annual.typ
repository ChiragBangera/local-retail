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
#if d.check != "" [
  #v(1mm)
  #text(fill: muted)[#d.check]
]
#v(2mm)

#let section(s) = block(breakable: false, below: 5mm)[
  #text(size: 10.5pt, weight: "bold")[#s.title]
  #if s.note != "" [ \ #text(size: 7.5pt, fill: muted)[#s.note]]
  #v(1mm)
  #table(
    columns: (1fr, auto),
    stroke: (x, y) => (bottom: 0.4pt + rule),
    inset: (x: 0pt, y: 1.6mm),
    ..s.rows.map(r => (
      if r.strong [*#r.label*] else [#r.label],
      align(right)[#if r.strong [*#r.value*] else [#r.value]],
    )).flatten()
  )
]

#grid(
  columns: (1fr, 1fr),
  column-gutter: 8mm,
  [#for s in d.left { section(s) }],
  [#for s in d.right { section(s) }],
)
