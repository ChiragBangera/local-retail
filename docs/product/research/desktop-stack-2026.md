# Desktop Stack Re-evaluation, 2026

| Field | Value |
| --- | --- |
| Status | Decided 2026-11-18: Rust core + Slint (PRD §21.1) |
| Version | 0.1 |
| Date reviewed | 2026-11-18 |
| Scope | Rebuild of the local-first billing, inventory, and accounting app |
| Trigger | The Electron + React implementation was deleted on 2026-11-18 so the product can be rebuilt from the PRDs. The product manager wants to evaluate a Rust-based stack |

## 1. Question

Which stack should the rebuild use? The candidates are a native Rust GUI (Slint,
egui, Iced, GPUI, Dioxus/Blitz, Floem) or Tauri, which pairs a Rust core with a
web UI. Each one is judged against what the PRD already requires.

## 2. What the PRD demands from a stack

These requirements come from the PRD and are already binding. The stack must
meet them; it doesn't get to change them.

| # | Requirement | PRD source |
| --- | --- | --- |
| R1 | Correct money, GST, stock, and double-entry posting in atomic SQLite transactions | §10, §16, §17, §21.2, §23.1 |
| R2 | Windows 11 certified first, while macOS and Linux remain supported products, not ports | Header, §4.3, AGENTS.md |
| R3 | WCAG 2.2 AA: full keyboard workflows, visible focus, screen-reader semantics, scaling, high contrast/forced colors, reduced motion | §4.3, UI/UX Foundation |
| R4 | A fast scanner-first billing workbench with a dense, editable cart table (14 px minimum) | §11.1–11.2, §4.3 |
| R5 | A4 GST invoices and 58/80 mm thermal receipts through OS printers, with a printer list, per-job printer/format/copies, preview, test page, and PDF save | §18.1–18.2 |
| R6 | Translation keys from day one; Hindi and regional languages later, so Devanagari and other Indic scripts must shape correctly in UI, invoices, and PDFs | §4.2 |
| R7 | Native menus, shortcut labels, system fonts, file dialogs, and window behavior adapted per OS | §4.3 |
| R8 | Fully offline, immediate scan/cart response on ordinary shop hardware | §23.2 |
| R9 | Least privilege: a narrow, validated boundary between UI and system/database access | §23.3 |
| R10 | Testable: domain golden tests, UI interaction tests, screenshot tests | §26 |

## 3. Decision that holds for every option: a Rust core

Whatever the UI, the parts that carry most of the product's risk fit Rust
well, and they don't depend on the GUI choice:

- **Domain crate.** Pure, dependency-light rules: money in integer paise, GST
  split and rate rules, line math, round-off, invoice numbering, weighted-average
  cost, journal balancing. Tests run against
  [`sample-data/acceptance_scenarios.csv`](../sample-data/acceptance_scenarios.csv).
- **Application/persistence crate.** Commands such as `post_purchase_bill`
  and `finalize_sale_invoice`, each owning one SQLite transaction (`rusqlite`
  with bundled SQLite, so every OS runs the same SQLite version). Numbered
  migrations, WAL, `synchronous=FULL`, foreign keys, and the online backup
  API.
- **Document crate.** Invoices rendered to PDF from Typst templates
  (`typst-as-lib` / `typst_template`, with fonts embedded in the binary). Typst
  shapes text through HarfBuzz-class shaping, so Hindi invoices are possible.
  A4 and thermal layouts come from the same data. Raw ESC/POS output (the
  `escpos` crate) stays a later option for certified printer models, as §18.2
  already says.
- **Platform crate.** Printer enumeration and print jobs: the Windows print
  spooler (`winprint` or direct Win32), CUPS on macOS/Linux, backup folders,
  file dialogs.

This layering matches PRD §21.2. It also makes the UI replaceable, which
lowers the cost of getting the next choice wrong.

## 4. UI candidates

### 4.1 Slint (native Rust, declarative `.slint` markup)

- **Maturity:** stable 1.x with a steady release cadence. 1.16 shipped in April
  2026, 1.17 in June 2026 (drag and drop, tray icons, tooltips, two-way model
  bindings), and 1.19 previews are out. 1.15 added dynamic grids for
  data-driven tables.
- **Accessibility:** AccessKit is on by default for the winit desktop backend.
  Screen-reader quality for complex widgets such as tables isn't documented and
  needs NVDA/Narrator testing on Windows.
- **Text:** shapes text with rustybuzz (a HarfBuzz port), so Devanagari should
  shape correctly. Not verified in practice.
- **Printing:** no printing API, so R5 rests on the shared document and platform
  crates in §3.
- **License:** GPLv3, or a free royalty-free desktop license that requires
  visibly disclosing Slint (an About Slint badge or screen). This fits a private
  shop app.
- **Fit:** the closest native Rust option to a forms- and tables-heavy business
  app. The risk is in R3 (forced colors, table semantics) and in building custom
  accessible widgets.

### 4.2 egui (native Rust, immediate mode)

- **Maturity:** 0.37 (October 2026). Still pre-1.0 with frequent breaking
  changes.
- **Accessibility:** AccessKit has been a mandatory dependency since 0.34, and
  roles moved to `accesskit::Role`. The README says Windows and macOS are
  implemented; Linux is unclear. The UI language isn't set on the
  accessibility tree yet (issue #8817, November 2026).
- **Fit:** excellent for tools, debug panels, and internal utilities. Its
  immediate-mode, repaint-everything model and developer-tool look work against
  the PRD's calm, large-target, older-user design. Native menus, system fonts,
  and forced-colors behavior all need custom work. **Not recommended** for the
  shop-facing UI.

### 4.3 Iced (native Rust, Elm architecture)

- **Maturity:** 0.14 (December 2025) is the latest release. 1.0 is announced
  but not shipped.
- **Accessibility:** upstream Iced has no screen-reader support yet. System76's
  COSMIC fork and the `plushie-iced` fork add AccessKit, but they're forks. The
  maintainer named centralized focus and keyboard navigation as missing (March
  2026).
- **Fit:** fails R3 today. Revisit after Iced 1.0.

### 4.4 GPUI, Dioxus/Blitz, Floem

- **GPUI (Zed):** the published crate has been frozen since October 2025,
  newer work happens only in the Zed monorepo, and community-facing work was
  paused in February 2026. Reports conflict on whether it has accessibility.
  **Not viable** for a product dependency.
- **Dioxus native/Blitz:** Blitz calls itself beta ("many bugs and missing
  features"), and the Dioxus team joined Cognition in September 2026. **Too
  early.**
- **Floem (Lapce):** 0.2, with fine-grained signals inspired by Leptos (closest
  to the "Solid-style" reactivity the product manager mentioned). Still on the
  way to v1 with breaking changes. **Too early.**

No Rust GUI called "solidcraft" was found. The closest matches are Floem
(SolidJS-like signals) and Slint.

### 4.5 Tauri 2 (Rust core + system webview UI)

- **Maturity:** stable 2.x. tauri-cli 2.11 shipped in April 2026. It uses
  WebView2 on Windows 11 (preinstalled), WKWebView on macOS, and WebKitGTK on
  Linux. Installers are far smaller than Electron's.
- **Accessibility:** the browser platform's accessibility (HTML semantics, ARIA,
  `forced-colors`, zoom, reduced motion) is the most mature of every option here
  and maps directly onto the existing UI/UX Foundation.
- **Text:** shaping and Indic scripts are handled by the browser engine and
  system fonts.
- **Printing:** the built-in webview print can't pick a printer or print
  silently. WebView2 has a native Print API with printer and settings, reachable
  from Rust. The official silent-print plugin request
  (plugins-workspace#293) hasn't shipped, and community plugins are
  Windows-only. With the Typst PDF pipeline from §3, printing is a platform-crate
  concern anyway.
- **Risks:** the UI is still TypeScript/HTML, so this isn't "Rust GUI". There
  are three engines to test (Linux WebKitGTK is the weakest). Every command
  crossing the IPC boundary needs validation, which matches R9.
- **Fit:** the lowest-risk way to meet R3, R4, R6 and R7, while moving all the
  logic to Rust.

## 5. Scorecard

`●` meets today · `◐` possible with work or unverified · `○` gap

| Requirement | Slint | egui | Iced | Tauri 2 |
| --- | --- | --- | --- | --- |
| R1 Rust core and SQLite | ● | ● | ● | ● |
| R2 Windows-first, macOS and Linux real | ● | ◐ | ◐ | ◐ (Linux webview) |
| R3 WCAG 2.2 AA, screen reader, forced colors | ◐ | ◐ | ○ | ● |
| R4 Dense editable cart table | ◐ | ◐ | ◐ | ● |
| R5 OS printing via the shared PDF pipeline | ◐ | ◐ | ◐ | ◐ |
| R6 Indic text shaping | ◐ | ◐ | ◐ | ● |
| R7 Native menus, fonts, dialogs | ◐ | ○ | ◐ | ◐ |
| R8 Speed on shop hardware | ● | ● | ● | ● |
| R9 Narrow privileged boundary | ● (single process) | ● | ● | ● (validated IPC) |
| R10 Automated UI tests | ◐ | ◐ | ◐ | ● |
| One language end to end | ● | ● | ● | ○ |
| API stability | ● 1.x | ○ 0.x | ○ 0.x | ● 2.x |

## 6. Recommendation

1. **Decide the Rust core now** (§3). It's right for every UI option, and it's
   where correctness lives.
2. **Drop egui, Iced, GPUI, Blitz, and Floem** for the shop UI in 2026.
3. **Run a short, time-boxed spike: Slint vs Tauri 2.** Build the same counter
   billing screen in both: scan field, editable cart table, totals with
   CGST/SGST, split payment, finalize, A4 and 80 mm preview. Both call the same
   Rust core. Pass/fail on Windows 11:
   - NVDA and Narrator read the scan field, cart rows/cells, totals, and dialogs
     correctly.
   - Windows contrast themes (forced colors) stay legible, and 150% scaling at
     1366 x 768 doesn't overlap.
   - Complete the bill by keyboard and USB scanner alone; a scan-to-cart update
     feels immediate.
   - A Hindi product name renders correctly on screen and in the PDF.
   - The printer list, a one-time printer/format/copies change, and a test print
     work on a real A4 printer and an 80 mm thermal printer.
   - The same checks run on macOS and one Linux distro, and every gap is written
     down.
4. **Default if the spike is inconclusive: Tauri 2.** It carries the least
   accessibility and printing risk for the shop's real users. Pick Slint if it
   passes the Windows accessibility and table checks, since one language end to
   end is a real long-term benefit.

When the product manager decides, update PRD §21, the §29 decision table, the
UI/UX Foundation's component boundary (it currently names
`react-aria-components`), the project design skill, and AGENTS.md.

## 7. Sources

- Slint: [1.17 release](https://slint.dev/blog/slint-1.17-released), [1.16 release](https://slint.dev/blog/slint-1.16-released), [1.15 release](https://slint.dev/blog/slint-1.15-released), [blog index](https://slint.dev/blog/), [licenses](https://slint.dev/terms-and-conditions), [ecosystem report on Slint](https://github.com/GoldStrikeArch/rust-gui-desktop-ecosystem-state/blob/main/report/06-slint.md), [shaping source](https://codebrowser.dev/slint/slint/internal/core/textlayout/shaping.rs.html)
- egui: [lib.rs](https://lib.rs/crates/egui), [releases](https://github.com/emilk/egui/releases), [README](https://github.com/emilk/egui), [issue #8817](https://github.com/emilk/egui/issues/8817)
- Iced: [lib.rs](https://lib.rs/crates/iced), [SE Radio 713 interview](https://se-radio.net/2026/03/se-radio-713-hector-ramon-jimenez-on-building-a-gui-library-in-rust/), [plushie-iced fork](https://lib.rs/crates/plushie-iced)
- GPUI / Blitz / Floem: [GPUI ecosystem report](https://github.com/GoldStrikeArch/rust-gui-desktop-ecosystem-state/blob/main/report/03-gpui.md), [Blitz](https://github.com/dioxuslabs/blitz), [Dioxus–Cognition coverage](https://www.beri.net/article/cognition-dioxus-acquihire-blitz-taffy-crate-owners-kitesurf-dependency), [Floem](https://github.com/lapce/floem)
- Tauri: [tauri-cli 2.11](https://v2.tauri.app/release/tauri-cli/v2.11.0/), [print plugin request #293](https://github.com/tauri-apps/plugins-workspace/issues/293), [silent printing discussion](https://github.com/tauri-apps/tauri/discussions/7832), [WebView2 printing](https://learn.microsoft.com/en-us/microsoft-edge/webview2/how-to/print), [macOS print limits](https://github.com/superbiche/marque/pull/48)
- Documents and printing: [typst-as-lib](https://github.com/Relacibo/typst-as-lib), [typst_template](https://docs.rs/typst-template/latest/typst_template/), [winprint](https://docs.rs/winprint), [tauri-plugin-printer](https://lib.rs/crates/tauri-plugin-printer), [escpos](https://docs.rs/crate/escpos/latest)

Several version and status facts come from third-party pages and should be
re-checked against official release notes during the spike.
