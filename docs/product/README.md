# Product Documentation

The public design and research notes behind Local Retail. The maintainer keeps
the product requirements and build notes privately, because they describe a real
shop; references such as "PRD §18.1" in code comments point there.

## Design

- [UI/UX Foundation](./design/ui-ux-foundation.md) - the binding design system:
  screen archetypes, tokens, colour, motion, accessibility, and review gates
- [Penpot design system](./design/penpot-design-system.md) - how the tokens and
  components map to a Penpot library
- [Project design skill](../../.agents/skills/oss-product-design/SKILL.md) - the
  workflow an AI coding agent loads before any UI work

## Research

- [2026 UI/UX design-systems review](./research/ui-ux-systems-2026.md) - Apple,
  Fluent/Windows, GNOME, React Aria, GOV.UK, W3C, and others, behind the
  cross-platform design direction
- [Desktop stack re-evaluation, 2026](./research/desktop-stack-2026.md) - why a
  Rust core with Slint was chosen over Tauri 2, egui, Iced, and GPUI
- [Billing and inventory market review, 2026](./research/billing-inventory-market-2026.md) -
  Indian, apparel, global, and open-source billing and inventory products
- [Garment retail foundations](./research/garment-retail-foundations.md) -
  domain, reporting, GST, and accounting research
- [Pricing and inventory evidence review](./research/pricing-inventory-evidence-review.md) -
  research findings, an algorithm registry, and the gates before any pricing
  advice reaches a shop

## Sample data

- [Sample data](./sample-data/README.md) - a made-up shop's acceptance dataset
