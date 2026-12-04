#!/usr/bin/env bash
# Builds the Windows setup .exe on this Mac, without GitHub Actions:
#
#   scripts/build-windows-on-mac.sh
#
# Uses Rust's x86_64-pc-windows-gnu target with the MinGW compiler from Homebrew, and NSIS
# in Docker (Homebrew's makensis 3.13 crashes on macOS; Docker Desktop must be running).
# CI builds with Microsoft's compiler instead; both make the same app. The setup .exe lands
# in target/x86_64-pc-windows-gnu/release/. Nothing is code-signed (SmartScreen warns once).
# One-time setup (about 1.5 GB):
#   rustup target add x86_64-pc-windows-gnu
#   brew install mingw-w64
#   cargo install cargo-packager --locked --version 0.11.8
set -euo pipefail
cd "$(dirname "$0")/.."

TARGET=x86_64-pc-windows-gnu
die() { echo "$*" >&2; exit 1; }
rustup target list --installed | grep -qx "$TARGET" || die "Run: rustup target add $TARGET"
command -v x86_64-w64-mingw32-gcc >/dev/null || die "Run: brew install mingw-w64"
docker info >/dev/null 2>&1 || die "Start Docker Desktop first (it runs NSIS's makensis)."
docker image inspect local-retail-makensis >/dev/null 2>&1 \
  || docker build -t local-retail-makensis -f packaging/docker/makensis.Dockerfile packaging/docker
# cargo-packager calls `makensis`; scripts/tools/makensis runs it in Docker.
export PATH="$PWD/scripts/tools:$PATH"
command -v cargo-packager >/dev/null || die "Run: cargo install cargo-packager --locked --version 0.11.8"

# The packager's own build step (before-packaging-command) builds for the target too.
CARGO_BUILD_TARGET="$TARGET" cargo packager --release -p retail_app -f nsis --target "$TARGET"
SETUP="$(find "target/$TARGET/release" -maxdepth 1 -name '*-setup.exe' -newer Cargo.toml -print -quit)"
[ -n "$SETUP" ] || SETUP="$(find "target/$TARGET/release" -maxdepth 1 -name '*-setup.exe' -print -quit)"
echo
echo "Windows setup: $SETUP"
