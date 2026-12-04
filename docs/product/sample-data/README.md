# Fictional Garment Store Acceptance Dataset

This dataset is fictional and exists to make product discussions, UI prototypes,
database design, accounting tests, and end-to-end tests concrete. It must not be
used for GST filing or treated as the parents' real business data.

## Files

- `company.csv` - company, financial-year, discount-budget, and backup defaults.
- `vendors.csv` - fictional suppliers.
- `products.csv` - apparel styles and categories.
- `variants.csv` - size/color sellable variants, prices, costs, and barcodes.
- `vendor_bills.csv` - draft/posted purchase-bill headers.
- `vendor_bill_lines.csv` - stock-in lines.
- `acceptance_scenarios.csv` - product-manager scenarios the implementation must
  eventually pass.

The return/exchange scenarios deliberately cover invoice QR and product-barcode
lookup, policy day boundaries, size exchange, damaged-stock quarantine, vendor
claims, partial/promotion returns, and controlled no-receipt exceptions.

The UI/UX scenarios use this same realistic dataset to test onboarding, billing,
settings, keyboard/scanner use, Windows scaling, accessibility, non-happy states,
and parent task completion instead of approving empty presentation mockups.

## Review requests for the product manager

- Replace or correct category, brand, size, color, price, cost, and quantity
  assumptions with realistic but non-sensitive examples.
- Confirm common discount ranges and reasons.
- Confirm the actual A4 and thermal printers later.
- Add examples of the yearly data/report output when available.
- Never add real customer phone numbers, GST credentials, or private business
  data to this tracked sample folder.

## Tax note

The sample contains apparel both below and above the researched INR 2,500
per-piece threshold and one discount scenario that crosses the threshold. The
tax behavior is an acceptance question pending accountant validation, not a
declaration of legal treatment.
