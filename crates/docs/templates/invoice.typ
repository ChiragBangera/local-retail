#import "common.typ": sans, muted, rule, pay-lines, money-box
#let d = json(bytes(sys.inputs.data))
// The order a stitching bill is for; none on a shop bill.
#let s = d.at("stitching", default: none)

#set page(paper: "a4", margin: (x: 14mm, y: 12mm))
#set text(font: sans, size: 9.5pt, lang: "en")
#set par(leading: 0.5em)

// A composition shop's bill of supply carries the law's words at the top (CGST Rule 5(1)).
#if d.at("declaration", default: "") != "" [
  #align(center)[#text(size: 10pt, weight: "bold")[#d.declaration]]
  #v(2mm)
]
#grid(
  columns: (1fr, auto),
  [
    #text(size: 16pt, weight: "bold")[#d.shop_name] \
    #if d.shop_address != "" [#d.shop_address \ ]
    #if d.shop_phone != "" [Phone #d.shop_phone \ ]
    #if d.shop_gstin != "" [*GSTIN* #d.shop_gstin]
  ],
  align(right)[
    #text(size: 13pt, weight: "bold")[#d.title] \
    *No.* #d.number \
    *Date* #d.date
  ],
)
#if d.cancelled != "" [
  #v(3mm)
  #block(width: 100%, inset: 3mm, stroke: 1.2pt + black)[
    #align(center)[#text(size: 18pt, weight: "bold")[CANCELLED] \ #d.cancelled. This bill is not valid for payment or GST.]
  ]
]

#v(4mm)
#line(length: 100%, stroke: 0.6pt + rule)
#v(2mm)

#grid(
  columns: (1fr, 1fr),
  column-gutter: 8mm,
  [
    #text(fill: muted)[Bill to] \
    #text(size: if s != none { 14pt } else { 9.5pt }, weight: "bold")[#d.customer_name] \
    #if d.customer_phone != "" [#d.customer_phone \ ]
    #if d.customer_gstin != "" [GSTIN #d.customer_gstin]
  ],
  [
    // A stitching bill names its order; a shop bill its place of supply.
    #if s != none [
      #text(fill: muted)[Stitching order] \
      *#s.order* \
      Booked #s.booked
    ] else [
      #text(fill: muted)[Place of supply] \
      #d.place_of_supply
    ]
  ],
)

#v(4mm)
// No GST column on a bill of supply.
#if s != none {
  table(
    columns: (auto, 1fr, auto, auto, auto),
    stroke: (x, y) => (bottom: if y == 0 { 0.8pt + black } else { 0.4pt + rule }),
    inset: (x: 4pt, y: 5pt),
    align: (x, y) => if x in (0, 1) { left } else { right },
    table.header([*\#*], [*Work*], [*Qty*], [*Rate*], [*Amount*]),
    ..d.lines.map(l => (l.no, l.description, l.qty, l.price, l.amount)).flatten(),
  )
} else if d.tax_rows.len() > 0 {
  table(
    columns: (auto, 1fr, auto, auto, auto, auto, auto, auto),
    stroke: (x, y) => (bottom: if y == 0 { 0.8pt + black } else { 0.4pt + rule }),
    inset: (x: 4pt, y: 5pt),
    align: (x, y) => if x in (0, 1, 2) { left } else { right },
    table.header([*\#*], [*Item*], [*HSN*], [*Qty*], [*Rate*], [*Disc.*], [*GST*], [*Amount*]),
    ..d.lines.map(l => (l.no, l.description, l.hsn, l.qty, l.price, l.discount, l.rate, l.amount)).flatten(),
  )
} else {
  table(
    columns: (auto, 1fr, auto, auto, auto, auto, auto),
    stroke: (x, y) => (bottom: if y == 0 { 0.8pt + black } else { 0.4pt + rule }),
    inset: (x: 4pt, y: 5pt),
    align: (x, y) => if x in (0, 1, 2) { left } else { right },
    table.header([*\#*], [*Item*], [*HSN*], [*Qty*], [*Rate*], [*Disc.*], [*Amount*]),
    ..d.lines.map(l => (l.no, l.description, l.hsn, l.qty, l.price, l.discount, l.amount)).flatten(),
  )
}

#v(3mm)
#grid(
  columns: (1fr, if d.money != none { 80mm } else { 62mm }),
  column-gutter: 8mm,
  [
    #if d.tax_rows.len() > 0 [
      #text(fill: muted)[Tax summary]
      #table(
        columns: if d.inter_state { (auto, 1fr, 1fr) } else { (auto, 1fr, 1fr, 1fr) },
        stroke: 0.4pt + rule,
        inset: 4pt,
        align: (x, y) => if x == 0 { left } else { right },
        ..if d.inter_state {
          ([*Rate*], [*Taxable*], [*IGST*]) + d.tax_rows.map(t => (t.rate, t.taxable, t.igst)).flatten()
        } else {
          ([*Rate*], [*Taxable*], [*CGST*], [*SGST*]) + d.tax_rows.map(t => (t.rate, t.taxable, t.cgst, t.sgst)).flatten()
        }
      )
    ]
    #v(2mm)
    *Amount in words:* #d.amount_words
    #if d.upi != none [
      #v(3mm)
      #grid(
        columns: (34mm, 1fr),
        column-gutter: 4mm,
        image(bytes(d.upi.svg), format: "svg", width: 34mm),
        align(horizon)[
          #if d.upi.mark != "" [#box(stroke: 1pt, inset: (x: 2mm, y: 1.2mm))[#text(size: 12pt, weight: "bold")[#d.upi.mark]] #v(1.5mm)]
          #text(size: 11pt, weight: "bold")[#d.upi.caption] \
          #d.upi.payee \
          #text(fill: muted)[#d.upi.note]
          #if d.upi.link != "" [ \ #v(1mm) #link(d.upi.link)[#text(weight: "bold", fill: rgb("#0B57D0"))[#d.upi.link_text]]]
        ],
      )
    ]
  ],
  if s != none { money-box(d.money, 10pt, "LEFT TO PAY") } else [
    #table(
      columns: (1fr, auto),
      stroke: none,
      inset: (x: 0pt, y: 3pt),
      align: (left, right),
      ..d.totals.map(t => (t.at(0), t.at(1))).flatten(),
    )
    #if d.money != none { money-box(d.money, 10pt, "LEFT TO PAY", unpaid: "Nothing paid yet") } else [
      #line(length: 100%, stroke: 0.8pt + black)
      #grid(columns: (1fr, auto), text(size: 12pt, weight: "bold")[Total], text(size: 12pt, weight: "bold")[#d.total])
      #v(2mm)
      #text(fill: muted)[#pay-lines(d.payments, 0.5em)]
    ]
  ],
)

#if d.policy != "" [#v(3mm) *#d.policy* (bring this bill)]
#if d.bill_bars != "" [
  #let n = d.bill_bars.len()
  #let mw = 60mm / n
  #v(2mm)
  #box(height: 10mm, width: 60mm)[
    #for (j, b) in d.bill_bars.clusters().enumerate() {
      if b == "1" { place(dx: j * mw, rect(width: mw + 0.02mm, height: 10mm, fill: black, stroke: none)) }
    }
  ]
]
#v(1fr)
#line(length: 100%, stroke: 0.4pt + rule)
#grid(
  columns: (1fr, auto),
  text(fill: muted, size: 8.5pt)[#d.footer],
  align(right)[#text(size: 8.5pt)[For #d.shop_name] \ #v(8mm) #text(size: 8.5pt, fill: muted)[Authorised signatory]],
)
