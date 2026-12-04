# Penpot Design System for Local Retail OS

| Field | Value |
| --- | --- |
| Status | Design workflow contract between Penpot and the codebase |
| Version | 0.1 |
| Owner | Product manager |
| Parent | [UI/UX Foundation](./ui-ux-foundation.md) and PRD |
| MCP | [Penpot official MCP server](https://help.penpot.app/mcp/) configured in `opencode.json` (remote, `design.penpot.app/mcp/stream`) |

## Purpose

Design first in Penpot, then translate to code. This document is the contract
between the two: every token and component name below exists on both sides, so
a Penpot design maps to the running app without reinterpretation.

Penpot acts only on the currently focused page of the connected browser tab,
so keep one page per screen and one component set per library.

## 1. Setup required before Penpot work

1. Penpot: **Your account → Integrations → MCP Server** → enable, generate MCP key.
2. `opencode.json` already reads the key from `PENPOT_MCP_TOKEN` (set in `~/.zshrc`).
3. Restart opencode so the Penpot MCP tools load.
4. In Penpot: create a design file, open it, and **File → MCP Server → Connect**.
5. Start with read-only prompts (`list`, `inspect`, `analyze`) before any write.

## 2. Penpot project layout

- Project: `Local Retail OS`
- File: `Retail OS Design System` containing the library and pages below.
- One **Components** page = the reusable library (tokens + components).
- One page per screen from section 5, named exactly as the page name.
- Layer names use kebab-case (`billing-summary-card`) so names map to code
  identifiers directly.

## 3. Global tokens

### 3.1 Color (matches `src/renderer/src/styles.css` `:root`)

| Penpot token | Hex | CSS variable | Use |
| --- | --- | --- | --- |
| Color/Canvas | `#F4F6F7` | `--bg` | App background |
| Color/Surface | `#FFFFFF` | `--surface` | Working surface |
| Color/SurfaceSubtle | `#EEF1F2` | `--surface-subtle` | Hover, table header |
| Color/SurfaceStrong | `#E2E6E8` | `--surface-strong` | Pressed, active |
| Color/Text | `#182023` | `--text` | Primary text |
| Color/TextMuted | `#59666B` | `--text-muted` | Secondary text |
| Color/Border | `#C8D0D3` | `--border` | Table and structure lines |
| Color/BorderStrong | `#8D9A9F` | `--border-strong` | Fields, control edges |
| Color/Accent | `#146C5A` | `--accent` | Primary actions, current nav |
| Color/AccentHover | `#0F594A` | `--accent-hover` | Primary hover/pressed |
| Color/AccentSoft | `#DCEFE9` | `--accent-soft` | Selected/current surface |
| Color/Focus | `#1677C8` | `--focus` | Focus ring (never color alone) |
| Color/Danger | `#B42318` | `--danger` | Destructive, failed |
| Color/DangerSoft | `#FCE8E6` | `--danger-soft` | Danger background |
| Color/Warning | `#985C00` | `--warning` | Attention without failure |
| Color/WarningSoft | `#FFF1D6` | `--warning-soft` | Warning background |
| Color/Success | `#24733E` | `--success` | Posted, paid, verified |
| Color/OnAccent | `#FFFFFF` | literal | Text on primary buttons |

Rules: status is never color alone (text + icon). No gradients. Light theme only.

### 3.2 Typography (native system stack, not a webfont)

| Penpot token | Size / line | Weight | Use |
| --- | --- | --- | --- |
| Type/PageTitle | 26 / 32 | 700 | Screen identity (`h1`) |
| Type/SectionTitle | 17 / 23 | 700 | Major section (`h2`) |
| Type/Body | 15 / 22 | 400 | Default text |
| Type/BodyStrong | 15 / 22 | 650 | Labels and emphasis |
| Type/FieldLabel | 14 / 20 | 650 | Form labels |
| Type/Caption | 13 / 18 | 400 | Helper, metadata, small text |
| Type/Eyebrow | 13 / 18 | 700, Accent | Section eyebrow |
| Type/Money | 15 / 22 | 650, tabular numerals | Money and quantities |

Font family token: `system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif`.
No user-facing text below 12 px. Sentence case everywhere.

### 3.3 Spacing, shape, control size

| Token | Value |
| --- | --- |
| Space scale | 0, 2, 4, 8, 12, 16, 20, 24, 32, 40, 48, 64 (4 px base) |
| Radius/Control | 4-5 px (inputs, buttons) |
| Radius/Container | 6-8 px (dialogs, popovers) |
| Control/Height | 40-42 px (buttons and inputs) |
| Control/IconButton | 32-34 px |
| Control/NavRow | 42 px |
| Control/TableRow | 44 px compact, 68 px standard (current implementation) |
| Shadow/Popover | one restrained level (menus/popovers) |
| Shadow/Dialog | one stronger level |

## 4. Component library (Components page)

Build each as a Penpot component with named states where listed. These map 1:1
to `src/renderer/src/components/ui.tsx` and `styles.css`:

1. `button` — variants: default, primary, quiet, danger; states: hover, pressed, focus, disabled
2. `text-input` — with label, optional marker, description, error state
3. `number-input` — money/quantity with tabular numerals
4. `select-input` — dropdown trigger with label and error
5. `choice-group` — radio list for small option sets
6. `modal-dialog` — header, body, footer; shadow/dialog elevation
7. `data-table` — header row + body rows, compact and standard density
8. `page-header` — eyebrow, title, subtitle, optional action button
9. `back-link` — arrow + text
10. `nav-rail-item` — icon + label, current state with accent
11. `form-alert` — error banner
12. `empty-state` — icon, title, one primary action (no illustrations)
13. `split-payment-row` — mode select + amount input
14. `matrix-combo-row` — variant label + SKU + barcode inputs
15. `search-result-row` — name, variant, price, stock
16. `backup-status-line` — healthy / stale states
17. `status-tag` — draft, posted, finalized, paid, due, deactivated (word + color)

## 5. Screen pages

| Penpot page | Archetype | Current implementation to match |
| --- | --- | --- |
| `Onboarding` | Guided task | `features/onboarding/OnboardingWizard.tsx` |
| `Home` | Operational launch | `features/workspace/Workspace.tsx` HomeView |
| `Billing` | Workbench | `features/billing/BillingScreen.tsx` |
| `Products` | Collection | Workspace ProductsView |
| `NewProduct` | Form + matrix | Workspace ProductForm |
| `Vendors` | Collection | Workspace VendorsView |
| `NewVendor` | Form | Workspace VendorForm |
| `VendorBills` | Workbench + list | `features/vendor-bills/VendorBillsScreen.tsx` |
| `Money` | Collection/list-detail | `features/money/MoneyView.tsx` |
| `Accounts` | Collection | `features/accounts/AccountsView.tsx` |
| `Customers` | Collection | Workspace CustomersView |
| `Settings` | Settings (two-region) | not yet built; design later |

Reference viewport: 1366 x 768 first; also check 1920 x 1080 and 1024 x 768.

## 6. Design-to-code loop

1. Design a screen in Penpot (focused page).
2. Ask opencode: analyze the focused page and produce the React component
   following the repo's patterns (`ui.tsx` primitives, `styles.css` tokens,
   `features/<name>/` structure, ARIA semantics).
3. opencode implements; you review the running app side by side with Penpot.
4. Token changes in Penpot are reported to opencode, which updates the CSS
   variables once so every screen follows.

## 7. Anti-slop for Penpot work

The foundation's anti-slop rules ([ui-ux-foundation.md §12](./ui-ux-foundation.md))
apply to Penpot designs: no gradients, no glass, no hero headings, no card
gallery dashboards, no rounded-card sections, no stock illustrations, no
hover-only commands, radius ≤ 8 px, tables stay tables.

## Revision history

| Date | Version | Change |
| --- | --- | --- |
| 2026-08-07 | 0.1 | Established the Penpot ↔ code token and component contract, screen inventory, and design-to-code loop |
