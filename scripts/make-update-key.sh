#!/usr/bin/env bash
# Makes the key that signs updates (PRD §24 Updates). Run it once, yourself, in a terminal:
#
#   scripts/make-update-key.sh
#
# It asks for a password for the key. The private key stays outside this repository
# (~/.local-retail-release/update.key unless LOCAL_RETAIL_UPDATE_KEY says otherwise); only
# its public half goes into packaging/update-key.pub, which is built into the app. Installed
# copies accept only updates signed with this key, so keep the key and its password safe,
# with a copy on a pen drive. A lost key means shops must install the next version by hand.
set -euo pipefail
cd "$(dirname "$0")/.."

KEY="${LOCAL_RETAIL_UPDATE_KEY:-$HOME/.local-retail-release/update.key}"
if [ -e "$KEY" ]; then
  echo "A key already exists at $KEY. Keep using it: a new key would stop installed copies from accepting updates." >&2
  exit 1
fi
if ! command -v cargo-packager >/dev/null; then
  echo "Installing cargo-packager 0.11.8 (the tool CI makes the installers with)…"
  cargo install cargo-packager --locked --version 0.11.8
fi
mkdir -p "$(dirname "$KEY")"
chmod 700 "$(dirname "$KEY")"
cargo packager signer generate --path "$KEY"
chmod 600 "$KEY"
cp "$KEY.pub" packaging/update-key.pub
echo
echo "Done. The private key is $KEY (keep it and its password safe, with a copy on a pen drive)."
echo "The public key is in packaging/update-key.pub; commit it so the next build can install updates."
