# Indian Garment Retail Foundations

| Field | Value |
| --- | --- |
| Status | Research note, not legal or tax advice |
| Researched | 2026-07-16 |
| Product domain | Indian apparel/readymade retail |

## Purpose

This note records domain knowledge that should shape product decisions. Tax and
filing rules must be rechecked against official sources before implementation
and again before a production release. Product research from other retail tools
is used to identify useful workflows and metrics, not to copy their interfaces.

## Garment retail product model

The useful inventory unit is normally the sellable variant, not only the style.
A style such as `Classic Oxford Shirt` can have combinations of size and color,
and each combination can have its own SKU, barcode, stock, cost, selling price,
sales velocity, and discount history.

The initial hierarchy should be:

1. Department/category, such as Menswear, Womenswear, or Kidswear.
2. Subcategory, such as Shirts, Trousers, Dresses, or T-shirts.
3. Brand.
4. Product/style.
5. Variant, usually size and color.
6. Barcode aliases and vendor item codes.

Season, collection, fabric/material, fit, gender/age group, and occasion are
useful apparel attributes, but should remain configurable rather than mandatory
for every shop.

## Operational realities to design for

- The same style can sell very differently by size and color, so purchasing and
  reporting must preserve variant detail.
- A style can come from several vendors at different costs.
- Negotiated discounts are normal in town retail and must be quick at billing,
  but visible to the owner.
- End-of-season and aging stock often needs deliberate markdowns.
- Stock may physically arrive before perfect product master data exists, making
  the unknown-barcode resolution flow important.
- Exchanges are common and should be represented as a traceable return plus new
  sale.
- Accurate cost at the time of sale is necessary for meaningful profit reports.
- Owners frequently need simple daily and financial-year printouts, not a report
  builder.

## Essential garment retail metrics

### Sales and profit

- Gross sales: pre-discount, pre-return product selling price multiplied by
  quantity, excluding tax.
- Discounts: line discounts plus the proportional allocation of bill-level
  discounts.
- Returns/reversals: value reversed after the original sale.
- Net sales: gross sales minus discounts and sales reversals.
- Cost of goods sold: sold quantity multiplied by the effective inventory cost.
- Gross profit: net sales minus cost of goods sold.
- Gross margin percentage: gross profit divided by net sales.
- Average bill value and units per bill.

Profit must not be shown for a variant whose cost is missing; it should be marked
as incomplete instead of silently assuming zero cost. Discounts and returns must
affect net sales and margin.

### Inventory

- Stock on hand by style and variant.
- Inventory value at cost and potential retail value at listed selling price.
- Sell-through: units sold divided by units sold plus ending stock for the
  selected period. It helps identify what is moving versus remaining.
- Sales velocity: units sold per day/week.
- Inventory aging: time since receipt or last meaningful movement.
- Size/color performance: sales, stock, sell-through, and missing-size patterns
  within a style.
- ABC analysis: a simple way to identify products/variants contributing most of
  revenue, while clearly disclosing the calculation period and basis.
- Slow/dead stock, low stock, negative stock, and stock adjustments.
- Vendor sales and vendor cost history.

Benchmarks vary by business and season. The software should explain metrics and
show the shop's own trend instead of presenting generic thresholds as universal
truth.

## Discount governance design

Discounts are not all the same. A customer negotiation, clearance markdown,
damaged item, promotion, permanent price correction, return, and void must be
recorded separately.

The initial Discount Watch experience should show:

- Financial-year budget in rupees and as a percentage of gross sales.
- Discount used, remaining budget, expected pace, and projected year-end amount.
- Gross sales before discount, discount amount/rate, net sales, COGS, gross
  profit, and margin after discount.
- Category, product/style, variant, brand, cashier, reason, customer, and time
  breakdowns.
- High-discount transactions and owner overrides.
- Products where discount reduced margin below an owner-set warning level.
- Discounts on old/slow stock versus discounts on healthy fast-moving stock.

The annual budget is a management signal, not a hard stop on legitimate sales.
Ordinary negotiated discounts should remain quick; unusually high discounts can
request owner PIN approval. Exact thresholds should be chosen after observing
the parents' real selling patterns.

## Prebuilt reports

Reports should open with useful defaults and plain language. The initial report
home should include:

- Today's Business.
- This Month.
- Financial Year Summary.
- Annual Business Pack.
- Discount Watch.
- Stock Health.
- Slow/Aging Stock.
- Best Sellers.
- Size and Color Performance.
- Category and Brand Performance.
- Inventory Value at Cost and Retail.
- Money Received and Money To Pay.
- Vendor Purchases and Cost Changes.
- GST Summary.
- Profit and Gross Margin.
- Negative Stock and Adjustment Review.

Advanced filters and custom reports can exist later, but ordinary reports should
work with one-tap periods and one-click print/PDF/export.

## GST findings relevant to apparel

The GST rate schedule changed materially in September 2025. Official GST Council
materials and Notification 9/2025-Central Tax (Rate) indicate, for qualifying
articles of apparel in Chapters 61 and 62:

- Sale value not exceeding INR 2,500 per piece: 5% GST total.
- Sale value exceeding INR 2,500 per piece: 18% GST total.
- The change took effect from 2025-09-22 for the listed goods.

The application therefore needs effective-dated tax rules. It must preserve the
HSN, per-piece sale/taxable value, applied rule version, and rate on each posted
invoice line. Discounts can affect transaction/taxable value, so threshold
behavior needs accountant validation and golden test cases before release.

The older INR 1,000 threshold still appears on some CBIC web pages and historical
FAQs. It must not be treated as current merely because it appears in search
results. The product should display the effective date and source for configured
tax rules and support updates without rewriting old invoices.

## GST invoice and reporting data

Official GST onboarding guidance lists key invoice information including a
financial-year-unique consecutive invoice number, invoice date, supplier and
recipient details as applicable, GSTIN, place of supply, HSN, item description,
quantity/unit, total and taxable value, discounts, and CGST/SGST/IGST amounts.

GSTR-1 guidance also makes invoice-level B2B information, credit/debit notes,
state-level B2C summaries, document series, and HSN-wise outward-supply summaries
important export/reporting areas. Thresholds and exact schemas must be checked
at implementation time rather than copied permanently into the PRD.

## Accounting review checklist

Before real production use, an Indian CA/accountant should review:

- Sales and purchase posting examples.
- Input/output GST accounts and intra/inter-state treatment.
- Apparel sale-value threshold calculation after discounts.
- Returns, exchanges, credit/debit notes, cancellations, and filed-period
  corrections.
- Round-off policy and money precision.
- Weighted-average inventory valuation and COGS reconciliation.
- Opening stock and opening balances.
- Customer dues, vendor payables, UPI/card clearing, and expenses.
- Trial balance, P&L, balance sheet, GST summaries, HSN summaries, and annual
  outputs.
- Composition-scheme behavior if the target shop uses it.
- E-invoice/e-way bill applicability for the target taxpayer at release time.

This review is a production release gate, not a blocker to building the product
foundation and test engine.

## Sources

- [GST Council 56th meeting rate-change press release (September 2025)](https://www.gstcouncil.gov.in/sites/default/files/2025-09/press_release_press_information_bureau_0.pdf)
- [GST Council Central Tax (Rate) notification index](https://www.gstcouncil.gov.in/cgst-rate-notification)
- [GST taxpayer welcome kit and invoice-field guidance](https://tutorial.gst.gov.in/downloads/news/welcome_kit_for_new_taxpyers.pdf)
- [GST Portal GSTR-1 guidance](https://tutorial.gst.gov.in/contextualhelp/Einv/GSTR_1.htm)
- [GST Returns Offline Tool field guide](https://tutorial.gst.gov.in/downloads/invoiceuploadofflineutility.pdf)
- [Shopify inventory report definitions](https://help.shopify.com/en/manual/reports-and-analytics/shopify-reports/report-types/default-reports/inventory-reports)
- [Shopify profit report definitions](https://help.shopify.com/en/manual/reports-and-analytics/shopify-reports/report-types/profit-reports)
- [Shopify finance report definitions](https://help.shopify.com/en/manual/reports-and-analytics/shopify-reports/report-types/default-reports/finances-report)
- [Square retail sell-through report](https://squareup.com/help/us/en/article/7809-sell-through-report-with-square-for-retail)
- [Square discount, comp, and void reports](https://squareup.com/help/us/en/article/8359-view-discounts-comp-and-void-reports)

