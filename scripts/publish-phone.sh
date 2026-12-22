#!/usr/bin/env bash
# Signs the owner's phone app and puts it on GitHub Releases.
#
#   1. Raise versionCode and versionName in mobile/android/app/build.gradle.kts.
#   2. In mobile/android: ./gradlew assembleRelease lintRelease testDebugUnitTest
#   3. Commit and push, write the release message in a file, then:
#        scripts/publish-phone.sh 1.1.2 message.md
#
# It shows the message, waits for Return, and asks for the Android key's password. Then it
# puts the app in the "android" release too, whose address never changes: phones look there
# for updates (Update.kt) and the PC's download code opens it (OWNER_APK). It never
# becomes the "latest" release: that one is the desktop updater's feed. When it stops, run
# it again: a signed app is kept and a published one is only checked.
set -euo pipefail
notes="$(cd "$(dirname "${2:?Usage: scripts/publish-phone.sh 1.1.2 message.md}")" && pwd)/$(basename "$2")"
version="${1#v}"
cd "$(dirname "$0")/.."

REPO=ChiragBangera/local-retail
TAG="android-v$version"
NEWEST=android
KEY="${LOCAL_RETAIL_ANDROID_KEY:-$HOME/.local-retail-release/android-owner.p12}"
ALIAS=local-retail-owner
# Phones only take an update signed with the key of the app they already have.
CERT=24badf408cac5b41a83b380b7f67141dcdf0a7d8b47de647de05de1a38317db1
gradle=mobile/android/app/build.gradle.kts
unsigned=mobile/android/app/build/outputs/apk/release/app-release-unsigned.apk
out="target/phone-release/$version"
apk="$out/local-retail-owner.apk"

die() { printf '\n%s\n' "$*" >&2; exit 1; }
export JAVA_HOME="${JAVA_HOME:-/opt/homebrew/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home}"
sdk="$(sed -n 's/^sdk.dir=//p' mobile/android/local.properties)"
tools="$(find "$sdk/build-tools" -mindepth 1 -maxdepth 1 | sort -V | tail -1)"
code="$(sed -n 's/^ *versionCode = //p' "$gradle")"

# Each tool's words are read in full before looking at them: "tool | grep -q" under pipefail
# fails whenever grep finds its line before the tool has finished (2026-12-19).
right_version() {
  local about
  about="$("$tools/aapt2" dump badging "$1")" || return 1
  case "$about" in "package: name='in.localretail.owner' versionCode='$code' versionName='$version'"*) ;; *) return 1 ;; esac
}
right_key() {
  local certs
  certs="$("$tools/apksigner" verify --print-certs "$1")" || return 1
  case "$certs" in *"certificate SHA-256 digest: $CERT"*) ;; *) return 1 ;; esac
}

if ! gh release view "$TAG" -R "$REPO" >/dev/null 2>&1; then
  [ -t 0 ] || die "Run this in a terminal: it asks for a password. Nothing was published."
  [ -s "$notes" ] || die "The release message is empty. Nothing was published."
  grep -q "versionName = \"$version\"" "$gradle" || die "$gradle is not version $version. Nothing was published."
  [ -z "$(git status --porcelain)" ] || die "There are changes that are not committed. Nothing was published."
  commit="$(git rev-parse HEAD)"
  git fetch -q origin main
  git merge-base --is-ancestor "$commit" origin/main || die "Push the newest commit first. Nothing was published."

  printf '\nLocal Retail for Android %s. This message goes on GitHub:\n\n' "$version"
  cat "$notes"
  printf '\n'
  read -rp "Press Return to sign and publish it, or Ctrl+C to stop. " _

  if [ ! -e "$apk" ]; then
    [ -f "$unsigned" ] || die "Build it first: ./gradlew assembleRelease in mobile/android."
    right_version "$unsigned" || die "The built phone app is not $version. Build it again."
    [ -f "$KEY" ] || die "The Android key is not at $KEY. Copy it back from the pen drive."
    while true; do
      read -rsp "Password for the Android key (nothing shows while you type): " pass; echo
      STORE_PASS="$pass" "$JAVA_HOME/bin/keytool" -list -alias "$ALIAS" -keystore "$KEY" \
        -storetype PKCS12 -storepass:env STORE_PASS >/dev/null 2>&1 && break
      echo "That password does not open the Android key. Try again, or press Ctrl+C to stop."
    done
    mkdir -p "$out"
    STORE_PASS="$pass" "$tools/apksigner" sign --ks "$KEY" --ks-key-alias "$ALIAS" \
      --ks-pass env:STORE_PASS --key-pass env:STORE_PASS --v4-signing-enabled false \
      --out "$out/signing.apk" "$unsigned"
    unset pass
    "$tools/zipalign" -c -P 16 4 "$out/signing.apk" || die "The signed app is not aligned. Nothing was published."
    right_key "$out/signing.apk" || die "That is not the key of the app phones already have. Nothing was published."
    mv "$out/signing.apk" "$apk"
  fi
  right_version "$apk" || die "$apk is not version $version. Nothing was published."
  right_key "$apk" || die "$apk is not signed with the Local Retail key. Nothing was published."
  (cd "$out" && shasum -a 256 local-retail-owner.apk > local-retail-owner.apk.sha256)
  echo "Publishing the phone app..."
  gh release create "$TAG" -R "$REPO" --target "$commit" --latest=false \
    --title "Local Retail for Android $version" --notes-file "$notes" "$apk" "$apk.sha256"
fi

# What a phone downloads is what was signed here, and the desktop feed still answers.
[ -s "$apk" ] || die "$TAG is on GitHub, but the signed app is no longer on this Mac to compare it with."
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
curl -fsSL --retry 5 --retry-all-errors -o "$tmp/app.apk" "https://github.com/$REPO/releases/download/$TAG/local-retail-owner.apk"
cmp "$tmp/app.apk" "$apk" || die "The phone app on GitHub differs from the one signed here."

# The newest version, at an address that never changes: the app first, then the line that
# tells phones about it.
base="https://github.com/$REPO/releases/download/$NEWEST"
right_version "$apk" || die "mobile/android/app/build.gradle.kts is no longer version $version. Phones were not told about it."
sum="$(shasum -a 256 "$apk" | cut -d' ' -f1)"
echo "LRA1 $code $version $(wc -c < "$apk" | tr -d ' ') $sum" > "$tmp/phone-latest.txt"
if ! gh release view "$NEWEST" -R "$REPO" >/dev/null 2>&1; then
  gh release create "$NEWEST" -R "$REPO" --target main --latest=false --title "Local Retail for Android" \
    --notes "Always the newest phone app: \`local-retail-owner.apk\` below. Installed apps look here for updates. What is new is in each version's own release."
fi
offered="$(curl -fsSL "$base/phone-latest.txt" 2>/dev/null || true)"
offered_code="$(echo "$offered" | cut -d' ' -f2)"
[ "${offered_code:-0}" -le "$code" ] || die "Phones are already offered a newer version than $version. Nothing was changed."
if [ "$offered" != "$(cat "$tmp/phone-latest.txt")" ]; then
  gh release upload "$NEWEST" -R "$REPO" --clobber "$apk"
  gh release upload "$NEWEST" -R "$REPO" --clobber "$tmp/phone-latest.txt"
fi
curl -fsSL --retry 5 --retry-all-errors -o "$tmp/newest.apk" "$base/local-retail-owner.apk"
curl -fsSL --retry 5 --retry-all-errors -o "$tmp/newest.txt" "$base/phone-latest.txt"
cmp "$tmp/newest.apk" "$apk" && cmp "$tmp/newest.txt" "$tmp/phone-latest.txt" || die "The newest app on GitHub is not the one signed here. Run this again."
curl -fsSL --retry 5 --retry-all-errors -o "$tmp/latest.json" "https://github.com/$REPO/releases/latest/download/latest.json"
python3 -c 'import json, sys; print("The phone app is online. The desktop feed answers:", json.load(open(sys.argv[1]))["version"])' "$tmp/latest.json"
