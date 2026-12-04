#!/usr/bin/env bash
# The app on this Mac, kept at the newest commit, to try every feature with its own data
# (~/Library/Application Support/Local Retail), not the demo's throwaway one:
#
#   scripts/mac-app.sh             build the newest commit and install it now
#   scripts/mac-app.sh --hook      also rebuild after every commit on main, in the background
#   scripts/mac-app.sh --no-hook   stop rebuilding after commits
#
# It installs "Local Retail" in /Applications, the one copy on the Mac (the user, 2026-12-01:
# a second copy showed up in Spotlight): the build's own copy in target/release and an older
# one in ~/Applications are removed. The build is of the commit, from its own
# checkout in target/mac-app/src, so files being edited never get into it; it uses the
# release profile (an optimized app, like the shop's) and shares target/ with every build.
# One build at a time: a commit during a build makes it build once more when done. A commit
# that changes no code (docs only) builds nothing. When the app is open, it keeps running the
# old version until it is quit and opened again; a notification says so. Log:
# target/mac-app/build.log.
set -euo pipefail
# A git hook runs with git's own settings for the main checkout (GIT_INDEX_FILE=.git/index…);
# they would point the build's checkout at the wrong index.
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX GIT_OBJECT_DIRECTORY GIT_COMMON_DIR
cd "$(dirname "$0")/.."
REPO="$PWD"
STATE="$REPO/target/mac-app"
SRC="$STATE/src"
LOG="$STATE/build.log"
DEST="/Applications/Local Retail.app"
OLD_DEST="$HOME/Applications/Local Retail.app"
HOOK="$(git rev-parse --git-path hooks)/post-commit"
mkdir -p "$STATE"

die() { echo "$*" >&2; exit 1; }
notify() { osascript -e "display notification \"$1\" with title \"Local Retail\"" >/dev/null 2>&1 || true; }

case "${1:-}" in
  --hook)
    cat > "$HOOK" <<'SH'
#!/bin/sh
# Rebuilds the Mac app after each commit on main, in the background (scripts/mac-app.sh).
[ "$(git rev-parse --abbrev-ref HEAD)" = "main" ] || exit 0
nohup scripts/mac-app.sh --background >/dev/null 2>&1 &
exit 0
SH
    chmod +x "$HOOK"
    echo "After every commit on main, the Mac app now rebuilds itself (log: target/mac-app/build.log)."
    ;;
  --no-hook)
    rm -f "$HOOK"
    echo "Commits no longer rebuild the Mac app."
    exit 0
    ;;
  --background)
    exec >>"$LOG" 2>&1
    ;;
  "") ;;
  *) die "Usage: scripts/mac-app.sh [--hook | --no-hook]" ;;
esac

[ "$(uname)" = "Darwin" ] || die "This is for a Mac."
command -v cargo-packager >/dev/null || die "Run: cargo install cargo-packager --locked --version 0.11.8"

# One build at a time; a lock left by a build that was stopped (the Mac switched off) is
# taken over.
if ! mkdir "$STATE/lock" 2>/dev/null; then
  if kill -0 "$(cat "$STATE/lock/pid" 2>/dev/null || echo 0)" 2>/dev/null; then
    touch "$STATE/again"
    echo "$(date '+%F %T') a build is running; it builds again when done"
    exit 0
  fi
fi
echo $$ > "$STATE/lock/pid"
trap 'rm -rf "$STATE/lock"' EXIT
trap 'echo "$(date "+%F %T") stopped at line $LINENO"; notify "The Mac app build stopped. See target/mac-app/build.log."' ERR

while :; do
  rm -f "$STATE/again"
  COMMIT="$(git -C "$REPO" rev-parse HEAD)"
  SHORT="$(git -C "$REPO" rev-parse --short HEAD)"
  LAST="$(cat "$STATE/installed.txt" 2>/dev/null || true)"
  if [ -d "$DEST" ] && [ -n "$LAST" ] && git -C "$REPO" diff --quiet "$LAST" "$COMMIT" -- crates Cargo.toml Cargo.lock packaging 2>/dev/null; then
    echo "$(date '+%F %T') $SHORT changes no code; the app is already $(git -C "$REPO" rev-parse --short "$LAST")"
  else
    echo "$(date '+%F %T') building $SHORT: $(git -C "$REPO" log -1 --format=%s "$COMMIT")"
    # The commit's own checkout: git rewrites only the files that changed, so cargo rebuilds
    # only what they touch.
    if [ ! -e "$SRC/.git" ]; then
      git -C "$REPO" worktree prune
      rm -rf "$SRC"
      git -C "$REPO" worktree add --detach "$SRC" "$COMMIT" >/dev/null
    fi
    git -C "$SRC" checkout --detach --force --quiet "$COMMIT"
    if (cd "$SRC" && CARGO_TARGET_DIR="$REPO/target" cargo packager --release -p retail_app -f app); then
      APP="$REPO/target/release/Local Retail.app"
      [ -d "$APP" ] || die "The build made no Local Retail.app in target/release."
      rm -rf "$DEST"
      ditto "$APP" "$DEST"
      # One copy only: not the build's, nor where it used to be installed.
      rm -rf "$APP" "$OLD_DEST"
      echo "$COMMIT" > "$STATE/installed.txt"
      echo "$(date '+%F %T') installed $SHORT in $DEST"
      if pgrep -f "$DEST/Contents/MacOS/" >/dev/null; then
        notify "Updated to $SHORT. Quit it and open it again to use the new version."
      else
        notify "Updated to $SHORT."
      fi
    else
      echo "$(date '+%F %T') the build of $SHORT failed"
      notify "The build of $SHORT failed. See target/mac-app/build.log."
    fi
  fi
  [ -f "$STATE/again" ] || break
done
