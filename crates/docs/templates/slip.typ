#import "common.typ": sans, muted, thermal-line, thermal-margin
#let d = json(bytes(sys.inputs.data))
#let w = if d.width == "a4" { 210mm } else { thermal-line(d.width) }
#let fs = if d.width == "58" { 7.5pt } else { 9pt }

#set page(width: w, height: auto, margin: (x: if d.width == "a4" { 3mm } else { thermal-margin }, y: 4mm))
#set text(font: sans, size: fs)
#set par(leading: 0.4em)

// Both copies carry the money (the user, 2026-12-01: the tailor copy kept with the cloth
// needs the advance and what is left to collect); the QR and "bring this slip" are the
// customer's.
#let copy(title, customer) = [
  #align(center)[#text(weight: "bold", size: fs + 2pt)[#d.shop_name] \ #title]
  #v(1mm)
  *#d.number* #h(1fr) Booked #d.booked \
  #d.customer_name #if d.customer_phone != "" [· #d.customer_phone] \
  #if d.trial != "" [Trial: *#d.trial* \ ]
  Ready by: *#d.due*
  #line(length: 100%, stroke: (dash: "dashed", thickness: 0.5pt))
  #for j in d.jobs [
    *#j.job_type* #if j.description != "" [– #j.description] #h(1fr) #j.charge \
    #if j.fabric != "" [#text(fill: muted)[#j.fabric] \ ]
    #if j.measurements.len() > 0 [
      #grid(columns: (1fr, auto, 1fr, auto), column-gutter: 2mm, row-gutter: 1mm,
        ..j.measurements.map(m => (m.at(0), [*#m.at(1)*])).flatten())
    ]
    #if j.instructions != "" [_#j.instructions _ \ ]
    #v(1mm)
  ]
  #line(length: 100%, stroke: (dash: "dashed", thickness: 0.5pt))
  Total #h(1fr) #d.total \
  Advance paid #h(1fr) #d.advance \
  *#if customer [Balance to pay] else [Balance to collect] #h(1fr) #d.balance* \
  #if customer [
    #if d.upi != none [
      #align(center)[
        #image(bytes(d.upi.svg), format: "svg", width: if d.width == "58" { 32mm } else { 36mm })
        *#d.upi.caption* \
        #d.upi.payee \
        #d.upi.note
        #if d.upi.link != "" [ \ #link(d.upi.link)[#text(weight: "bold", fill: rgb("#0B57D0"))[#d.upi.link_text]]]
      ]
    ]
    #align(center)[#text(fill: muted)[Please bring this slip when you collect.]]
  ]
]

// Two copies to part (the user, 2026-11-26): on a receipt printer each copy is its own page
// and the printer cuts after each; the scissors line shows where to tear on one without a
// cutter. On A4 both stay on one page.
#copy("Customer copy", true)
#v(3mm)
#align(center)[#text(size: fs + 2pt)[✂] #box(width: 1fr, baseline: -0.3em, line(length: 100%, stroke: (dash: "dashed", thickness: 0.8pt)))]
#if d.width == "a4" [#v(2mm)] else [#pagebreak()]
#copy("Tailor copy", false)
