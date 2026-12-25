#!/bin/sh
# Quoll.app from this checkout (macOS): builds capi and the desktop app, wraps the app in a bundle
# and puts it in ~/Applications. Run it again after every `git pull`.
#
#   sh scripts/app.sh [--test-app]
#
# Why not start rust/target/release/captain-desktop itself: macOS takes the Dock's icon and name, and
# the right to notify, from the bundle a program runs from. A bare binary is "captain-desktop" with a
# generic icon, and its notifications are shown as Script Editor's.
#
# It leaves the daemon alone: restart that the way you started it, when no agent is working.
# --test-app: another bundle identifier (package.sh), for a Mac where someone uses Quoll. Set
# CAPTAIN_APPS_DIR with it.

set -eu

die() {
  echo "app.sh: $*" >&2
  exit 1
}

test_app=""
bundle_id=dev.captain.desktop
for arg in "$@"; do
  case "$arg" in
    --test-app) test_app=--test-app; bundle_id=dev.captain.desktop.test ;;
    *) echo "usage: sh scripts/app.sh [--test-app]" >&2; exit 2 ;;
  esac
done
[ "$(uname -s)" = Darwin ] || die "Quoll.app is for macOS"

root=$(cd "$(dirname "$0")/.." && pwd)
apps="${CAPTAIN_APPS_DIR:-$HOME/Applications}"
app="$apps/Quoll.app"

# Left empty by a run that was stopped while it filled the folder (below).
rmdir "$app" 2>/dev/null || true
# Asked before the build, which takes minutes. Someone else's Quoll.app stays, as in install.sh.
if [ -e "$app" ]; then
  has=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$app/Contents/Info.plist" 2>/dev/null || true)
  [ "$has" = "$bundle_id" ] || die "$app is another app (${has:-no identifier}); move it away, or set CAPTAIN_APPS_DIR"
fi

cd "$root/rust"
cargo build --release --locked -p captain-cli -p captain-desktop
# Wherever a CARGO_TARGET_DIR or a cargo config puts it.
target=$(cargo metadata --format-version 1 --no-deps --locked | sed -n 's/.*"target_directory":"\([^"]*\)".*/\1/p')

hash=$(git rev-parse --short=12 HEAD)
[ -z "$(git status --porcelain --untracked-files=no)" ] || hash="$hash-dirty"

mkdir -p "$apps"
new="$apps/.Quoll.app.build"
trap 'rm -rf "$new"' EXIT
rm -rf "$new"
mkdir "$new"
# With capi beside it: opened from the Dock the app knows no checkout, and would start no daemon or
# an older installed one.
sh "$root/rust/crates/captain-desktop/bundle/package.sh" --bin "$target/release/captain-desktop" \
  --capi "$target/release/capi" --out "$new" --hash "$hash" ${test_app:+"$test_app"} >/dev/null

# Until 12/24 the app was Captain.app: its place becomes a hidden link to the new one, as in install.sh.
old="$apps/Captain.app"
if [ -d "$old" ] && [ ! -L "$old" ]; then
  has=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$old/Contents/Info.plist" 2>/dev/null || true)
  if [ "$has" = "$bundle_id" ]; then
    if [ -e "$app" ]; then rm -rf "$old"; else mv "$old" "$app"; fi
    ln -s Quoll.app "$old"
    chflags -h hidden "$old" 2>/dev/null || true
    echo "Captain is called Quoll now: $old became $app"
  fi
fi

icon=$(cksum 2>/dev/null <"$app/Contents/Resources/AppIcon.icns" || true)
# A Dock icon or an alias of Captain.app remembers the folder itself and does not take the link for it
# (Mac mini, 12/24). So our folder stays, at every update, and only what is in it is replaced. If that
# fails, the whole app is. One that is running keeps its old files until it quits.
if [ ! -d "$app/Contents" ] || ! { mv "$app/Contents" "$new/old" && mv "$new/Quoll.app/Contents" "$app/Contents"; }; then
  if [ -e "$app" ]; then mv "$app" "$new/old.app"; fi
  mv "$new/Quoll.app" "$app"
fi
# So Spotlight, the Dock and `open` know it before Finder has looked at the folder.
/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister \
  -f "$app" >/dev/null 2>&1 || true
# Notifications would go on showing the old icon.
sh "$root/scripts/refresh-icon.sh" "$icon" "$app" || true

echo "installed $app (build $hash)"
echo "Quit Quoll if it is open, then: open '$app'"
