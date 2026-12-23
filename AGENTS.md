# Project Instructions

Work only inside this repository unless the user explicitly approves another
location.

This repository is public and open source under GPL-3.0 (`LICENSE`). Everything
committed here is published. It must never contain real shop databases, backups,
invoices, attachments, exports, logs, or credentials, nor anything that identifies
a real shop or person: names, phone numbers, UPI IDs, GSTINs, sales figures, or how
a shop handles its tax. Tests, the demo, and examples use made-up shops and people.
Public commits use the GitHub noreply email.

The maintainer's product documents live in `docs/private/`, a separate private git
repository that this one ignores. When it is present:

- Read `docs/private/PRD.md` first: what is left, where to continue, and the rules
  that stand. Product decisions discussed with the user must be added there the same
  day, with a row under its Changes.
- Older documents are in `docs/private/archive/`, for reading only. Section numbers in
  code comments and commits ("PRD §18.1", "module §11") mean the archived ones.
- Commit those documents inside `docs/private` (`git -C docs/private …`), never in
  this repository, and never quote them in public code, comments, or commits
  beyond a section reference such as "PRD §18.1".

Without it (a contributor's checkout), skip those steps; the design foundation
below is public.

For every UI, UX, frontend, screen, component, theme, design-system,
accessibility, responsive, platform, or usability task, load and follow:

- `.agents/skills/oss-product-design/SKILL.md`
- `docs/product/design/ui-ux-foundation.md`
- `docs/product/research/ui-ux-systems-2026.md`

Development happens on macOS. The application is OS-agnostic and must support
Windows, macOS, and Linux. Windows 11 is the first shop hardware certification
target, not the development host or visual design language. Preserve one product
identity while adapting native system fonts, menus, shortcuts, windows, dialogs,
the product light theme, high-contrast/forced-color modes, printing, and accessibility behavior
per OS. A passing macOS run does
not replace Windows/Linux packaging, VM, CI, and real-hardware validation.


## Building and checking (Rust + Slint)

- Run the demo: `cargo run -p retail_app -- --demo` (owner PIN 2580). It uses a
  temporary database and never touches real shop data.
- Try it from scratch: `cargo run -p retail_app -- --fresh`, an empty throwaway shop
  that starts at shop setup (also never the real data).
- Before finishing a change: `cargo test --workspace` and
  `cargo run -p retail_app -- --selftest` must pass, and screens you touched
  should be checked with `--demo --size 1366x705 --snapshot <page> <out.png>`:
  a 1366 × 768 screen leaves that much under Windows' taskbar and title bar. On a
  Mac check windows with `SLINT_DEFAULT_FONT=/System/Library/Fonts/Geneva.ttf` too:
  text on Windows is taller than the Mac's own.
- Every business action lives in `crates/store` as one transaction with a
  balanced journal; screens never write tables. Tests must keep
  `books_balance()` true and `stock_reconciles()` equal.
- Keep `target/` small: the dev profile has no debug info and no incremental cache.
- The app on the Mac: `scripts/mac-app.sh` builds the newest commit into
  `/Applications/Local Retail.app` (the only copy), with its own data (not the demo's); with
  `--hook` it rebuilds by itself after every commit on main (log:
  `target/mac-app/build.log`).
