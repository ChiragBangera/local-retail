# Billing and Inventory Market Review, 2026

| Field | Value |
| --- | --- |
| Status | Research note; feeds PRD §1.1 and §28 |
| Researched | 2026-11-18 |
| Product domain | Single-store Indian readymade garment/apparel retail |
| Caveat | Most sources are vendor pages, resellers, or affiliate comparison blogs. Prices and feature tiers conflict across sources. Treat them as directional and verify on vendor sites before quoting. Tax points are not legal advice |

## 1. Purpose

Learn what modern billing and inventory products do well, where their users
struggle, and which ideas this product should adopt, defer, or reject. The aim
is to learn from workflows and gaps, not to copy anyone's interface.

## 2. Landscape

### 2.1 Indian SMB billing and accounting

| Product | Positioning | Deployment | Strengths seen | Weaknesses seen |
| --- | --- | --- | --- | --- |
| Vyapar | Small shops, all-in-one GST billing | Android + Windows, full offline mode | Easy to use, good value, offline, decent inventory | Slow, inconsistent support; bugs (WhatsApp invoices sent as blank files); shallow accounting; weak multi-user/branch; no multi-language; awkward date format |
| myBillBook | Simplest GST billing | Reported cloud-only since 2025 | Low entry price, simple | Too basic for complex inventory/accounting; no offline version drove users to Vyapar; e-invoice/e-way bill only in the top tier |
| TallyPrime (6.x–7.x) | Accounting-first, CA standard | Windows desktop | Accounting depth; 6.0 Connected Banking, bank-statement vouchers and reconciliation; 6.1 HSN summary and audit logs | Expensive, keyboard-heavy learning curve, no built-in WhatsApp sharing, not a counter POS |
| Busy | Traders/distributors, heavy GST and inventory | Windows desktop | Inventory and GST depth | Built for distribution more than retail counters |
| Marg ERP | Pharma/FMCG distribution | Desktop | Batch/expiry, Tally integration | Off-domain for apparel |

### 2.2 Indian apparel-specific

| Product | Positioning | Notes |
| --- | --- | --- |
| Ginesys | Multi-store/franchise fashion chains | Native style-size-colour matrix through POS, orders and reporting; enterprise pricing, no free trial |
| GoFrugal ApparelEasy | Small to mid-size garment retail | Native matrix, loyalty/CRM, multi-store, marketplace sync (Shopify/Amazon/Flipkart/Myntra); weaker wholesale lot tracking; subscription per store |
| Long-tail garment billing tools (RetailMaster, Setuverse, Fyond, Clotouch, XYZBill, and others) | Single garment shops | Common bundle: size-colour variants with a barcode per variant, barcode tag printing (brand/MRP/size), alteration job tracking with WhatsApp "ready" alerts, WhatsApp bills, loyalty points, automatic 5%/18% GST switch at ₹2,500 per piece |

### 2.3 Global retail POS

| Product | Notes for us |
| --- | --- |
| Lightspeed Retail | Best-in-class matrix inventory for apparel: purchase orders, special orders, bulk edits, low-stock alerts, stock counting. Expensive |
| Shopify POS (Winter '26) | POS Pro adds demand forecasting, low-stock alerts, transfers, and **Quick count** (scan items directly into a stock adjustment). Online-first |
| Square for Retail | Free tier with variants and low-stock alerts; advanced inventory is paid |
| Odoo POS (LGPL) | Mature offline-then-sync POS, self-hostable; ERP-sized setup |
| ERPNext (GPL, v16) | Full ERP; offline POS support is contested between sources |
| Loyverse | Free/cheap, offline-capable, closed source; light accounting |

## 3. Features that recur across the market

| Feature | Market status | This PRD today |
| --- | --- | --- |
| GST billing with CGST/SGST/IGST, HSN, round-off | Table stakes | Covered (§17) |
| Apparel GST 5%/18% switch at ₹2,500 per piece | Table stakes for garment tools | Covered (effective-dated tax rules) |
| Size × colour matrix with a barcode per variant | Table stakes for apparel | Covered (§7) |
| Barcode/price **tag label printing** | Table stakes for garment shops (stock often arrives without usable codes) | **Open decision** (late Phase 1 or Phase 3) — market evidence says Phase 1 |
| A4 + thermal invoices | Table stakes | Covered (§18) |
| WhatsApp bill sharing | Table stakes in India | Covered as PDF + WhatsApp Web handoff (§18.3); no paid provider |
| Customer dues/khata | Table stakes | Covered (§14); reminders deferred |
| Vendor bills → stock-in | Table stakes | Covered (§9) |
| Low-stock alerts / reorder | Common | Covered in intelligence module |
| **Scan-to-count stock audit** | Rising (Shopify Quick count, Lightspeed counts) | Only stocktake corrections mentioned; no guided count workflow |
| **Alteration jobs** (customer, item, charge, due date, status, ready message) | Common in garment-specific tools | **Not covered** |
| Loyalty points | Common | Deferred (§14) |
| Bank reconciliation / bank-statement import | Tally 6.x headline | Not covered |
| Accountant/Tally export | Commonly requested by CAs | Not explicit |
| E-invoice / e-way bill | Mid/high-tier feature | Deferred and open (§17, §28) |
| Multi-store transfers, marketplace sync | Chains/online sellers | Out of scope for one store |
| Offline operation | A real differentiator (cloud-only tools lose users) | Core principle |

## 4. What users complain about, and our answer

| Pain point (from reviews) | Product response |
| --- | --- |
| Support is slow and can't fix problems | The app must explain its own errors and recovery in plain language; local backups and restore need no vendor (already §2.3, §20) |
| Visible bugs in sharing and printing | Printer setup wizard with a test page and confirmation; preview before print (§18.2); real-hardware certification |
| Too shallow for real accounting | Full double-entry from day one (§16) — a genuine edge over Vyapar/myBillBook |
| Too complex / Tally learning curve | Plain-language actions, guided setup, no accounting terms on owner screens (§4.2) |
| Cloud-only, internet required | Fully offline local-first (§2.1, §23.2) |
| No regional languages | Translation keys from day one; bundled Devanagari font (§4.2, UI/UX Foundation §7.1) |
| Subscription per store/year | Free to run locally (§1) |

## 5. Counter speed patterns

- Treat the scanner as keyboard input ending in Enter. An exact barcode adds one
  unit and focus returns to the scan field. Re-scanning increments the line (§11.2
  already says this).
- Experienced cashiers tap at least twice as fast as typical users, so the
  screen must serve both: visible buttons for beginners, keyboard shortcuts
  (for example F-keys) for speed.
- Vendors cite scan → payment mode → print in under about 10 seconds as the bar
  for keyboard-first billing. Remove redundant confirmation screens on the
  normal path; keep confirmations for consequences (§4.2).
- For older users, the fear is looking confused in front of a customer more
  than the technology itself. Calm, predictable screens and no surprise dialogs
  at the counter matter more than features.

## 6. GST compliance reading (verify against CBIC before release)

- B2C retail bills to unregistered customers do not need an e-invoice (IRN).
- E-invoicing applies to B2B invoices, exports, and credit/debit notes above the
  ₹5 crore aggregate turnover threshold.
- The B2C dynamic QR obligation applies only above ₹500 crore turnover.
- E-way bill applicability for a small garment retailer was not settled by this
  research. Keep it on the §28 open list.

For a single garment store below ₹5 crore, the MVP needs correct GST invoices
and GSTR-1/3B-ready summaries, not IRN integration.

## 7. Recommendations for the PRD

Adopt now (positioning, consistent with existing principles):

1. Position the product as **offline, owner-owned, no subscription, real
   double-entry, and simple at the counter**. No single competitor combines all
   five.
2. Set concrete counter-speed targets. Proposed: a scan appears in the cart
   with no perceptible delay (target under 100 ms on shop hardware), and a
   simple cash bill can be completed and printed by keyboard in about 10
   seconds.

Raise as product-manager decisions:

3. Move barcode tag label printing into Phase 1.
4. Add a guided scan-to-count stock audit workflow (Phase 2).
5. Add alteration and stitching jobs. The shop offers tailoring (confirmed
   2026-11-18), now specified in the tailoring module.
6. Add an accountant export (Tally-compatible XML or clean CSV/Excel) for the CA.
7. Decide when loyalty and due reminders arrive (currently deferred).
8. Bank-statement import/reconciliation: later, after the core loop.

Reject for this product: marketplace sync, multi-store transfers, franchise
features, and paid messaging bundled by default.

## 8. Sources

- Indian SMB comparisons: [Petpooja price comparison](https://blog.petpooja.com/industry-business-guides/retail-billing-software-price-india/), [Petpooja best retail billing](https://blog.petpooja.com/industry-business-guides/best-billing-software-retail-shop-india/), [Accountune retail](https://accountune.com/best-billing-software-retail-shops-india), [Accountune invoice](https://accountune.com/best-invoice-software-in-india), [ToolsLake](https://toolslake.com/best-accounting-software), [Scale Saathi](https://scalesaathi.in/guides/billing-software-for-retail-shop/)
- Reviews: [Capterra Vyapar](https://www.capterra.com/p/180579/Vyapar/reviews/), [Capterra myBillBook](https://www.capterra.com/p/202732/FloBooks/reviews/), [Capterra comparison](https://www.capterra.com/compare/180579-202732/Vyapar-vs-FloBooks), [Techjockey Vyapar](https://www.techjockey.com/reviews/vyapar), [ProfitBooks Vyapar review](https://profitbooks.net/vyapar-review/)
- Tally: [TallyPrime 6 release notes](https://help.tallysolutions.com/release-notes-tallyprime-6/), [TallyPrime 6.1 update](https://tallysolutions.com/darpan/product-update-tallyprime-6-1-your-business-now-smarter-than-ever), [What's new](https://tallysolutions.com/whats-new/)
- Apparel: [Ginesys matrix article](https://www.ginesys.in/blog/style-size-color-matrix-why-generic-software-fails), [Ginesys retail ERP](https://www.ginesys.in/products/retail-erp), [Textile shop software 2026](https://codingclave.com/guides/best-textile-shop-software-india-2026), [Inventory software India 2026](https://codingclave.com/blog/best-inventory-management-software-india-2026), [RetailMaster](https://retailmaster.in/garment-store-billing-software/), [Setuverse](https://www.setuverse.com/garment-shop-billing-software), [Fyond](https://www.fyond.com/garment-management-software), [Clotouch](https://clotouch.com/clothing-store-pos-software-india/), [XYZBill](https://www.xyzbill.com/the-ultimate-garment-billing-pos-software-in-india/), [Accountune garment](https://accountune.com/best-billing-software-for-garment-shop)
- Global POS: [Shopify POS 2026 guide](https://askphill.com/blogs/blog/shopify-pos-whitepaper), [Lightspeed vs Shopify](https://koronapos.com/blog/shopify-pos-vs-lightspeed/), [NerdWallet inventory POS](https://www.nerdwallet.com/best/small-business/inventory-pos-systems), [TechnologyAdvice retail POS](https://technologyadvice.com/point-of-sale-software/)
- Open source: [Self-hosted POS comparison](https://www.pistack.xyz/posts/2026-06-05-self-hosted-pos-systems-ospos-odoo-erpnext-guide/), [Odoo POS review](https://www.posusa.com/odoo-pos-review/), [Magestore open-source POS](https://www.magestore.com/blog/open-source-pos/)
- GST: [GST Munshi e-invoicing rules](https://gstmunshi.com/blog/gst-e-invoicing-rules-turnover-limit-json-irn-qr-code-guide), [CA Vijay Singh on B2C](https://cavijaysingh.com/questions-answers/e-invoicing-b2c/), [TaxBuddy B2B/B2C](https://www.taxbuddy.com/blog/b2b-and-b2c-large-and-small-invoices-in-gst)
- Counter UX: [POS UX 16 factors](https://medium.com/uxjournal/pos-ux-design-part-one-the-16-ux-factors-in-point-of-sale-b94661936eea), [Snabble POS UX](https://snabble.io/en/latest/efficient-ux-design-for-modern-pos-systems), [KORONA fast checkout](https://koronapos.com/blog/8-tips-fast-retail-checkout-experience/)
