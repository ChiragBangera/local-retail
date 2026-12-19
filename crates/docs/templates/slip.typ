#import "common.typ": sans, thermal-line, thermal-margin, money-box
#let d = json(bytes(sys.inputs.data))
#let narrow = d.width == "58"
#let fs = if narrow { 7.5pt } else { 9pt }

#set page(width: thermal-line(d.width), height: auto, margin: (x: thermal-margin, y: 3mm))
#set text(font: sans, size: fs)
#set par(leading: 0.4em, spacing: 1.8mm)
#set block(spacing: 1.8mm)

#let dashes = line(length: 100%, stroke: (dash: "dashed", thickness: 0.5pt))

// Both copies say the same, the money in one large box near the top (the user, 2026-12-20:
// the shop keeps the tailor copy in its stitching book to know what to collect, and customers
// often come without theirs). Only the words beside what is left differ; the QR and "bring
// this slip" are the customer's.
#let copy(title, owed, customer) = [
  #align(center)[
    #text(size: fs + 3pt, weight: "bold")[#d.shop_name] \
    #title
  ]
  *#d.number* #if narrow [\ ] else [#h(1fr)] Booked #d.booked
  #dashes
  #text(size: fs + 6pt, weight: "bold")[#d.customer_name]
  #if d.customer_phone != "" [ \ #text(size: fs + 2pt)[#d.customer_phone]]

  #if d.trial != "" [Trial #h(1fr) #text(size: fs + 2pt, weight: "bold")[#d.trial] \ ]
  Ready by #h(1fr) #text(size: fs + 3pt, weight: "bold")[#d.due]
  #if d.money != none [#money-box(d.money, fs, owed)]
  #for j in d.jobs [
    #dashes
    #text(size: fs + 2pt, weight: "bold")[#j.job_type #h(1fr) #j.charge] \
    #if j.description != "" [#j.description \ ]
    #j.fabric
    #if j.measurements.len() > 0 [
      #grid(
        columns: (1fr, auto, 1fr, auto),
        column-gutter: (2mm, 7mm, 2mm),
        row-gutter: 1.3mm,
        align: (left, right, left, right),
        ..j.measurements.map(m => (m.at(0), text(size: fs + 1pt, weight: "bold", m.at(1)))).flatten()
      )
    ]
    #if j.instructions != "" [*#j.instructions*]
  ]
  #dashes
  #if customer [
    #align(center)[
      #if d.upi != none [
        #image(bytes(d.upi.svg), format: "svg", width: if narrow { 32mm } else { 36mm })
        *#d.upi.caption* \
        #d.upi.payee \
        #d.upi.note
        #if d.upi.link != "" [ \ #link(d.upi.link)[#text(weight: "bold", fill: rgb("#0B57D0"))[#d.upi.link_text]]]

      ]
      Please bring this slip when you collect.
    ]
  ]
]

// Two copies to part (the user, 2026-11-26): each copy is its own page and the printer cuts
// after each; the scissors line shows where to tear on one without a cutter.
#copy("Customer copy", "LEFT TO PAY", true)
#align(center)[#text(size: fs + 2pt)[✂] #box(width: 1fr, baseline: -0.3em, line(length: 100%, stroke: (dash: "dashed", thickness: 0.8pt)))]
#pagebreak()
#copy("Tailor copy", "TO COLLECT", false)
