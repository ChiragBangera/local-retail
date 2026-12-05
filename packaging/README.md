# Packaging

Installers are built by CI (`.github/workflows/ci.yml`): the Windows one on every push,
macOS and Linux only for `v…` release tags or when the workflow is run by hand
(`gh workflow run CI -f systems="linux and macos"`, or `linux`, `macos`, `all`). CI uses
[cargo-packager](https://github.com/crabnebula-dev/cargo-packager) 0.11.8 with the
settings in `crates/app/Cargo.toml` under `[package.metadata.packager]`.

| OS | Installer | Command CI runs |
| --- | --- | --- |
| Windows | `Local Retail_<version>_x64-setup.exe` (NSIS, installs for the current user, no admin password) | `cargo packager --release -p retail_app -f nsis` |
| macOS | `Local Retail.app` and a `.dmg` | `cargo packager --release -p retail_app -f app,dmg` |
| Linux | `.deb` and `.AppImage` | `cargo packager --release -p retail_app -f deb,appimage` |

Download them from the run's **Artifacts** on GitHub. Nothing is code-signed yet, so
Windows SmartScreen and macOS Gatekeeper will warn on first open.

## The Windows setup built on a Mac (no GitHub minutes)

`scripts/build-windows-on-mac.sh` makes the same Windows setup .exe on the Mac:
Rust's `x86_64-pc-windows-gnu` target with the MinGW compiler, and NSIS's `makensis`
in a small Docker image (`docker/makensis.Dockerfile`; Homebrew's makensis 3.13 crashes
on macOS). One-time setup: `rustup target add x86_64-pc-windows-gnu`,
`brew install mingw-w64`, `cargo install cargo-packager --locked --version 0.11.8`, and
Docker Desktop running. The setup lands in
`target/x86_64-pc-windows-gnu/release/local-retail_<version>_x64-setup.exe`. It needs
only DLLs that come with Windows 10 and 11. `scripts/publish-update.sh <version>
"notes" --local` publishes it as an update without CI.

## Updates

Installed copies update themselves from the releases of this repository (`ChiragBangera/local-retail`): each version's
release carries the signed installers and a `latest.json` naming the newest version
(`crates/app/src/update.rs`, from 1.0.18). Copies of 1.0.17 and earlier asked the older
`ChiragBangera/local-retail-updates` repository instead, which has versions up to 1.0.18;
`OLD_FEED_REPO=ChiragBangera/local-retail-updates scripts/publish-update.sh …` would
publish there as well, for a copy still on 1.0.17.
Every installer is signed with the update key; `update-key.pub` here is its public half,
built into the app. Make the key once with `scripts/make-update-key.sh` (the private key
stays in `~/.local-retail-release/`, never in this repository). A fork that ships its own
builds needs its own key and feed address. Publish a version with:

1. Set `version` in the root `Cargo.toml`, commit, push.
2. `git tag v1.0.1 && git push origin v1.0.1` and wait for CI.
3. `scripts/publish-update.sh 1.0.1 "What is new"`.

On macOS CI also saves the app as `local-retail.app.tar.gz`, which the updater needs.

## The shop's data is never in the install folder

The database, backups, bills, and reports live in the user's folders
(`%APPDATA%\Local Retail` on Windows, see `crates/app/src/paths.rs`). Installing,
upgrading, or uninstalling the app never touches them, and the uninstaller has no
"delete data" option.

## Icons

`icons/app.svg` is the app icon (also used for the window, from
`crates/app/ui/icons/app.svg`). `icons/app-small.svg` is a bolder version for 16–32 px.
The PNG, `.icns`, and `.ico` files were rendered from these SVGs with resvg and packed
with `iconutil` (macOS) and a small script that stores the PNGs in an `.ico`. If the
SVGs change, regenerate every size: 16, 24, 32 (small SVG) and 48–1024 (main SVG).
Branding is still deferred, so this is a neutral rupee-receipt mark.

The Windows `.exe` gets `icon.ico` embedded by `crates/app/build.rs` (winresource), so
Explorer, the taskbar, and shortcuts show it.
