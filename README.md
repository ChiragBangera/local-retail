# Local Retail

Local-first billing, stock, tailoring, and accounting software for an Indian garment and saree shop. It runs offline on Windows, macOS, and Linux and keeps all data on the shop's own computer: no account, no cloud, no subscription.

It is built for people who are not comfortable with computers: large text, calm screens, keyboard and barcode-scanner entry, and plain words instead of accounting terms. Underneath, every sale, return, purchase, and payment is posted as a balanced double-entry journal, so the books, GST figures, and stock always agree.

It is in daily use at one family shop and is open source under the GPL-3.0.

## What it does

- **Billing at the counter:** scan or search items, customer by mobile number, split payments (cash, UPI, card), a UPI QR for the exact amount on the bill, thermal (58/80 mm) and A4 bills, returns and exchanges.
- **Stock:** products from owner-managed lists (brand, item, size, colour), vendor bills that bring in stock and print price tags, stock counts, slow stock, and stock value on any date.
- **GST:** regular and Composition schemes, HSN summaries, and GST return files to hand to an accountant.
- **Accounts:** day book, cash and bank books, profit and loss, balance sheet, customer and vendor dues.
- **Tailoring:** stitching orders with measurements, trial and delivery dates, advances, and job slips, kept as a separate business with its own books.
- **Offers and reports:** sales, combos, and clearance with a discount budget; sales, purchase, and discount reports with headline figures.
- **Safety:** PINs for owners, cashiers, and an accountant; owner approval for risky actions; an activity log; automatic backups; signed in-app updates.

## Install (for a shop)

**Windows 10 or 11** is where the app is used every day.

1. Download `local-retail-<version>-windows-x86_64-setup.exe` from this repository's [latest release](https://github.com/ChiragBangera/local-retail/releases/latest).
2. Open it. The installer is not code-signed yet, so Windows may say "Windows protected your PC": choose **More info**, then **Run anyway**. It installs for the signed-in Windows user and needs no administrator password.
3. Open **Local Retail** from the Start menu. The first run sets up the shop in about five minutes: the shop's name, address, and phone; the state, GSTIN, and GST scheme (or not registered); the owner's name and PIN; and the backup folder.
4. In **Settings → Printers**, choose the printer for bills (58 or 80 mm thermal, or A4) and for price stickers, and press **Test bill printer** before the first customer. A USB barcode scanner works as it is, like a keyboard.
5. In **Settings**, add a **Second backup folder** on a pen drive or another disk, add cashiers with their own PINs, and add the shop's bank accounts and UPI IDs for the UPI QR on bills.

**Updates:** the app checks for a new version when it opens and every few hours, and the owner presses **Update** when it suits the shop (or **Settings → Updates → Check now**). A backup is made first. Installing, updating, or uninstalling never touches the shop's data.

**macOS and Linux:** the same app runs there, but no ready-made installers are published yet. Build it from source (below), or make a `.dmg`, `.deb`, or AppImage with cargo-packager ([packaging/README.md](packaging/README.md)). They are tested less than Windows.

### Android owner app

On a compatible desktop build, open **Settings → Phones**. Scan the
download code with the phone camera or [download the signed Android APK](https://github.com/ChiragBangera/local-retail/releases/download/android-v1.1.0/local-retail-owner.apk)
on a 64-bit ARM phone running Android 8 or newer. Then select **Link phone**
on the desktop and scan the new code inside Local Retail.
See the [phone setup guide](mobile/android/README.md) for mobile data and approval alerts.
The desktop must include **Settings → Phones**. Older installers without
that page cannot pair.

## Try it from source

You need Rust 1.85 or newer (`rustup` installs it). On Linux you also need the fontconfig, xkbcommon, and OpenGL development packages.

```bash
cargo run -p retail_app -- --demo
```

`--demo` opens a made-up shop in a temporary folder and never touches real data. The demo owner PIN is **2580**.

```bash
cargo run -p retail_app -- --fresh
```

`--fresh` starts an empty throwaway shop at shop setup.

To start a real shop, run without either flag. The app walks you through setup. The live database is stored in:

| OS | Location |
| --- | --- |
| Windows | `%APPDATA%\Local Retail\shop.sqlite3` |
| macOS | `~/Library/Application Support/Local Retail/shop.sqlite3` |
| Linux | `$XDG_DATA_HOME/local-retail/shop.sqlite3` (normally `~/.local/share`) |

Backups go to `Documents/Local Retail Backups` by default, and saved bills go to `Documents/Local Retail Bills`. You can change the backup folder in the app.

## Check it

```bash
cargo test --workspace
```

```bash
cargo run -p retail_app -- --selftest
```

- `cargo test` runs the domain rules (money, GST, costing, journals) and the store tests (full shop loop, returns, dues, UPI, reports), all with balanced-books and stock checks.
- `--selftest` drives the real screens on a throwaway database, from shop setup through billing, returns, purchases, reports, and printing (as a dry run).

To render a screen to PNG for visual review:

```bash
cargo run -p retail_app -- --demo --size 1366x705 --snapshot bill:demo /tmp/bill.png
```

## Build a release

```bash
cargo build --release -p retail_app
```

The binary is `target/release/local-retail` (`local-retail.exe` on Windows). Installers (Windows setup, macOS .dmg, Linux .deb and AppImage) are made with cargo-packager; see [packaging/README.md](packaging/README.md).

Installed copies update themselves only with installers signed by the maintainer's update key. If you ship your own build, make your own key with `scripts/make-update-key.sh` and point `crates/app/src/update.rs` at your own update feed.

## Layout

| Path | What it holds |
| --- | --- |
| `crates/domain` | Pure rules: paise money, GST, bill math, weighted-average costing, journals. No I/O |
| `crates/store` | SQLite schema and migrations, and one command per business action, each in one transaction with a balanced journal |
| `crates/docs` | Typst templates for bills, receipts, slips, statements, reports, and price tags |
| `crates/app` | The Slint desktop app: `ui/` holds the screens and design tokens, `src/` connects them to the store |
| `crates/link` | The encrypted link between the shop PC and the owner's phone (iroh), used by both |
| `crates/phone` | The phone app's Rust core, given to Kotlin through UniFFI |
| `mobile/android` | The owner's Android app (Kotlin, Jetpack Compose); see its README |
| `docs/product` | Design foundation, research notes, and made-up sample data |
| `packaging`, `scripts` | Installers, icons, the update key and publishing scripts |

## Contributing

Issues and pull requests are welcome. Before sending a change:

- run `cargo test --workspace` and `cargo run -p retail_app -- --selftest`;
- keep every business action in `crates/store`, as one transaction with a balanced journal (screens never write tables);
- follow the design foundation in [docs/product/design/ui-ux-foundation.md](docs/product/design/ui-ux-foundation.md) for any screen;
- use made-up shops, people, and numbers in tests and examples.

## Privacy

Never commit real shop databases, backups, bills, exports, or credentials. `.gitignore` blocks the usual file types, and the app keeps its data outside the source folder.

## License

Local Retail is free software under the GNU General Public License, version 3 ([LICENSE](LICENSE)). You may use, study, change, and share it; if you share a changed version, share its source under the same license.

It is built with [Slint](https://slint.dev) (used under its GPL-3.0 option), [Typst](https://typst.app) for documents, and SQLite. The DejaVu Sans Mono font in `crates/docs/fonts` has its own license ([DejaVu-LICENSE.txt](crates/docs/fonts/DejaVu-LICENSE.txt)).
