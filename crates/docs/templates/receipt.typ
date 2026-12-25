#import "common.typ": sans, thermal-line, thermal-margin, pay-lines, money-box
#let d = json(bytes(sys.inputs.data))
#let w = thermal-line(d.width)
#let fs = if d.width == "58" { 7.5pt } else { 8.5pt }

#set page(width: w, height: auto, margin: (x: thermal-margin, y: 4mm))
#set text(font: sans, size: fs)
#set par(leading: 0.4em)

#align(center)[
  // A composition shop's bill carries the law's words at the very top (CGST Rule 5(1)).
  #if d.at("declaration", default: "") != "" [#text(size: fs - 0.5pt, weight: "bold")[#d.declaration] \ #v(1mm)]
  #text(size: fs + 3pt, weight: "bold")[#d.shop_name] \
  #if d.shop_address != "" [#d.shop_address \ ]
  #if d.shop_phone != "" [#d.shop_phone \ ]
  #if d.shop_gstin != "" [GSTIN #d.shop_gstin \ ]
  #v(1mm)
  *#d.title*
  #if d.cancelled != "" [ \ #text(size: fs + 4pt, weight: "bold")[CANCELLED] \ #d.cancelled]
]
#d.number #h(1fr) #d.date \
// A stitching bill names its customer large, as its slip does, and the order it is for.
#let s = d.at("stitching", default: none)
#if s != none [
  #line(length: 100%, stroke: (dash: "dashed", thickness: 0.5pt))
  #text(size: fs + 5pt, weight: "bold")[#d.customer_name] \
  #if d.customer_phone != "" [#text(size: fs + 2pt)[#d.customer_phone] \ ]
  Order #s.order #if d.width == "58" [\ ] else [#h(1fr)] Booked #s.booked \
] else if d.customer_name != "Walk-in customer" [#d.customer_name #if d.customer_phone != "" [· #d.customer_phone] \ ]
#line(length: 100%, stroke: (dash: "dashed", thickness: 0.5pt))
#for l in d.lines [
  #l.description \
  #h(2mm) #l.qty × #l.price #if l.discount != "" [ − #l.discount] #h(1fr) #l.amount \
]
#if s != none [
  #v(1mm)
  #money-box(d.money, fs, "LEFT TO PAY")
] else [
  #line(length: 100%, stroke: (dash: "dashed", thickness: 0.5pt))
  #for t in d.totals [#t.at(0) #h(1fr) #t.at(1) \ ]
  #if d.money != none [
    #v(1mm)
    #money-box(d.money, fs, "LEFT TO PAY", unpaid: "Nothing paid yet")
  ] else [
    #text(size: fs + 3pt, weight: "bold")[Total #h(1fr) #d.total] \
    #pay-lines(d.payments, 0.4em)
    #if d.payments.len() > 0 [#v(1.6mm)]
  ]
]
#if d.upi != none [
  #line(length: 100%, stroke: (dash: "dashed", thickness: 0.5pt))
  #align(center)[
    // A bill paid by UPI keeps its QR on every copy, boxed as paid (UPI QR PRD §5.4).
    #if d.upi.mark != "" [
      #box(stroke: 1pt, inset: (x: 2mm, y: 1.2mm))[#text(size: fs + 2pt, weight: "bold")[#d.upi.mark]]
      #v(1mm)
    ]
    #image(bytes(d.upi.svg), format: "svg", width: if d.width == "58" { 32mm } else { 40mm })
    #text(size: fs + 1pt, weight: "bold")[#d.upi.caption] \
    #d.upi.payee \
    #d.upi.note
    #if d.upi.link != "" [ \ #link(d.upi.link)[#text(weight: "bold", fill: rgb("#0B57D0"))[#d.upi.link_text]]]
  ]
]
#line(length: 100%, stroke: (dash: "dashed", thickness: 0.5pt))
// One rate is named in the totals; only a bill with several rates lists each one here.
#if d.tax_rows.len() > 1 [
  #for t in d.tax_rows [
    GST #t.rate on #t.taxable #h(1fr) #if d.inter_state [IGST #t.igst] else [C #t.cgst + S #t.sgst] \
  ]
]
// Each date stays whole, so a narrow receipt breaks the line at the dot.
#if d.policy != "" [#align(center)[*#d.policy.split(" · ").map(p => box(p)).join(" · ")*]]
#if d.bill_bars != "" [
  // Each bar a whole number of printer dots (203 dpi, 0.125 mm), at most 4, so the scanner
  // reads clean edges; centred with its quiet zones.
  #let n = d.bill_bars.len()
  #let dots = calc.min(4, calc.floor((w - 2 * thermal-margin) / (0.125mm * n)))
  #let mw = 0.125mm * calc.max(1, dots)
  #v(1mm)
  #align(center)[#box(height: 8mm, width: mw * n)[
    #for (j, b) in d.bill_bars.clusters().enumerate() {
      if b == "1" { place(dx: j * mw, rect(width: mw, height: 8mm, fill: black, stroke: none)) }
    }
  ]]
]
#align(center)[#v(1mm) #d.footer]
