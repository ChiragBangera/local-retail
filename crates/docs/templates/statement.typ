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
#v(2mm)
#text(size: 11pt, weight: "bold")[#d.party_name]
#if d.party_info != "" [ \ #text(fill: muted)[#d.party_info]]
#v(3mm)

#table(
  columns: (auto, 1fr, auto, auto, auto),
  stroke: (x, y) => (bottom: if y == 0 { 0.6pt + rule } else { 0.4pt + rule }),
  inset: (x: 1.2mm, y: 1.6mm),
  table.header(
    [*Date*], [*Details*], align(right)[*#d.charged_label*], align(right)[*#d.paid_label*], align(right)[*Balance*],
  ),
  [], [*#d.opening_label*], [], [], align(right)[*#d.opening*],
  ..d.rows.map(r => (
    r.date,
    [#r.what #if r.detail != "" [ \ #text(size: 7.5pt, fill: muted)[#r.detail]]],
    align(right)[#r.charged],
    align(right)[#r.paid],
    align(right)[#r.balance],
  )).flatten(),
)
#v(3mm)
#align(right)[#text(size: 11pt, weight: "bold")[#d.closing_text]]
#if d.upi != none [
  #v(3mm)
  #align(right)[
    #grid(
      columns: (auto, 34mm),
      column-gutter: 4mm,
      align(right + horizon)[
        #text(size: 11pt, weight: "bold")[#d.upi.caption] \
        #d.upi.payee \
        #text(fill: muted)[#d.upi.note]
        #if d.upi.link != "" [ \ #v(1mm) #link(d.upi.link)[#text(weight: "bold", fill: rgb("#0B57D0"))[#d.upi.link_text]]]
      ],
      image(bytes(d.upi.svg), format: "svg", width: 34mm),
    )
  ]
]
#if d.note != "" [
  #v(2mm)
  #text(size: 8pt, fill: muted)[#d.note]
]
