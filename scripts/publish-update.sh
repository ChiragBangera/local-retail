#!/usr/bin/env bash
# Publishes a new version for the app's updater (PRD §24 Updates).
#
#   1. Set the version in Cargo.toml ([workspace.package] version), commit, and push.
#   2. Tag it and push the tag; CI builds the installers for all three systems:
#        git tag v1.0.1 && git push origin v1.0.1
#   3. When that CI run has finished:
#        scripts/publish-update.sh 1.0.1 "Bills print faster. Fixed the GST total on returns."
#
# Without CI (no GitHub minutes): build the Windows setup on this Mac with
# scripts/build-windows-on-mac.sh, then publish only that one with --local:
#        scripts/publish-update.sh 1.0.1 "What is new" --local
# (the tag is still made and pushed first, so the code for every version is kept).
#
# The script downloads the run's installers, signs them with the update key (it asks for
# the key's password), writes latest.json, and makes a release on this repository. Shops'
# apps find it within a few hours, or at once with Settings → Updates → Check now.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION="${1:?Usage: scripts/publish-update.sh 1.0.1 \"What is new, in a sentence or two\"}"
VERSION="${VERSION#v}"
NOTES="${2:-}"
LOCAL="${3:-}"
# Releases go on the public code repository, which copies from 1.0.18 on ask. Copies of
# 1.0.17 and earlier asked the old updates repository instead; 1.0.18 went there too, and
# from 2026-12-05 (every shop on 1.0.18) nothing does. To reach a copy still on 1.0.17,
# run with OLD_FEED_REPO=ChiragBangera/local-retail-updates (while it is not archived).
CODE_REPO="ChiragBangera/local-retail"
UPDATES_REPO="$CODE_REPO"
OLD_FEED_REPO="${OLD_FEED_REPO-}"
KEY="${LOCAL_RETAIL_UPDATE_KEY:-$HOME/.local-retail-release/update.key}"

die() { echo "$*" >&2; exit 1; }

grep -q "^version = \"$VERSION\"" Cargo.toml || die "Cargo.toml's version is not $VERSION. Set it, commit, tag v$VERSION, and let CI build first."
[ -s packaging/update-key.pub ] || die "No update key yet. Run scripts/make-update-key.sh first."
[ -f "$KEY" ] || die "The update key is not at $KEY (set LOCAL_RETAIL_UPDATE_KEY if it is elsewhere)."
command -v gh >/dev/null || die "Needs the GitHub command line tool, gh."
if ! command -v cargo-packager >/dev/null; then
  echo "Installing cargo-packager 0.11.8…"
  cargo install cargo-packager --locked --version 0.11.8
fi
if gh release view "v$VERSION" -R "$UPDATES_REPO" >/dev/null 2>&1; then
  die "v$VERSION is already published on $UPDATES_REPO."
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
if [ "$LOCAL" = "--local" ]; then
  git rev-parse -q --verify "refs/tags/v$VERSION" >/dev/null || die "Tag v$VERSION first: git tag v$VERSION && git push origin v$VERSION"
  SETUP_EXE="$(find target/x86_64-pc-windows-gnu/release -maxdepth 1 -name "*_${VERSION}_*-setup.exe" -print -quit 2>/dev/null)"
  [ -n "$SETUP_EXE" ] || die "No Windows setup for $VERSION. Run scripts/build-windows-on-mac.sh first."
  mkdir -p "$WORK/ci"
  cp "$SETUP_EXE" "$WORK/ci/"
  echo "Using the Windows setup built on this Mac: $SETUP_EXE"
else
  RUN="$(gh run list -R "$CODE_REPO" --workflow CI --branch "v$VERSION" --status success --limit 1 --json databaseId -q '.[0].databaseId')"
  [ -n "$RUN" ] || die "No finished CI run for the tag v$VERSION. Push it (git tag v$VERSION && git push origin v$VERSION), wait for CI to finish, then run this again. Without GitHub minutes, build on this Mac and add --local."
  echo "Downloading the installers from CI run ${RUN}…"
  gh run download "$RUN" -R "$CODE_REPO" -D "$WORK/ci"
fi

# Plain names: GitHub turns spaces in file names into dots, which would break the links.
OUT="$WORK/out"
mkdir -p "$OUT"
pick() { find "$WORK/ci" -name "$1" -print -quit; }
WIN="$(pick '*-setup.exe')"
MAC="$(pick '*.app.tar.gz')"
LIN="$(pick '*.AppImage')"
DMG="$(pick '*.dmg')"
DEB="$(pick '*.deb')"
[ -n "$WIN" ] || die "The CI run has no Windows setup .exe."
cp "$WIN" "$OUT/local-retail-$VERSION-windows-x86_64-setup.exe"
[ -n "$MAC" ] && cp "$MAC" "$OUT/local-retail-$VERSION-macos-aarch64.app.tar.gz"
[ -n "$LIN" ] && cp "$LIN" "$OUT/local-retail-$VERSION-linux-x86_64.AppImage"
[ -n "$DMG" ] && cp "$DMG" "$OUT/local-retail-$VERSION-macos-aarch64.dmg"
[ -n "$DEB" ] && cp "$DEB" "$OUT/local-retail-$VERSION-linux-x86_64.deb"

# The password needs a real terminal. Without one, or with a wrong password (the signer's
# message went to /dev/null), the script used to stop without a word (2026-12-11).
[ -t 0 ] || die "This needs a terminal to type the update key's password in. Run it in the Terminal panel (type it there), not from Claude's ! box. Nothing was published."
read -rsp "Password for the update key: " CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD || die $'\nNo password was read. Nothing was published.'
echo
export CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD
for f in "$OUT"/*-setup.exe "$OUT"/*.app.tar.gz "$OUT"/*.AppImage; do
  [ -e "$f" ] || continue
  # The signer says what went wrong (such as a wrong password) on its standard output,
  # which is otherwise only the signature: show it when signing fails.
  signed="$(cargo packager signer sign -k "$KEY" "$f" 2>&1)" \
    || die "Could not sign $(basename "$f"): $(printf '%s' "$signed" | grep -i 'error' | head -3). Nothing was published; run it again."
done
unset CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD

# The file every installed copy reads: the newest version and, per system, where its
# signed installer is. Each repository gets its own, pointing at its own downloads.
feed_for() {
python3 - "$OUT" "$VERSION" "$NOTES" "$1" "$2" <<'PY'
import json, os, sys, datetime
out, version, notes, repo, dest = sys.argv[1:6]
base = f"https://github.com/{repo}/releases/download/v{version}/"
kinds = {
    "windows-x86_64": ("-windows-x86_64-setup.exe", "nsis"),
    "macos-aarch64": ("-macos-aarch64.app.tar.gz", "app"),
    "linux-x86_64": ("-linux-x86_64.AppImage", "appimage"),
}
platforms = {}
for target, (suffix, fmt) in kinds.items():
    name = f"local-retail-{version}{suffix}"
    path = os.path.join(out, name)
    if os.path.exists(path):
        with open(path + ".sig") as f:
            platforms[target] = {"url": base + name, "signature": f.read().strip(), "format": fmt}
feed = {
    "version": version,
    "notes": notes,
    "pub_date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "platforms": platforms,
}
os.makedirs(dest, exist_ok=True)
with open(os.path.join(dest, "latest.json"), "w") as f:
    json.dump(feed, f, indent=2)
print(f"latest.json for {repo} lists:", ", ".join(platforms))
PY
}

publish() {
  local repo="$1" feed="$WORK/feed-${1//\//-}"
  feed_for "$repo" "$feed"
  echo "Publishing v$VERSION on ${repo}…"
  gh release create "v$VERSION" -R "$repo" --title "Local Retail $VERSION" --notes "${NOTES:-Local Retail $VERSION}" "$OUT"/* "$feed/latest.json"
}
publish "$UPDATES_REPO"
if [ -n "$OLD_FEED_REPO" ] && ! gh release view "v$VERSION" -R "$OLD_FEED_REPO" >/dev/null 2>&1; then
  publish "$OLD_FEED_REPO"
fi
echo "Done. Installed copies will offer version $VERSION."
