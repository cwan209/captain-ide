#!/bin/sh
# Install one built tarball with the real install.sh (throwaway key) into a temporary HOME and start
# its daemon, and on macOS Quoll.app, from it. release-build.yml runs it on Linux; release.ts runs
# it on the Mac before it signs. Run from the repo root; the tarball must be for this machine.
#
#   sh scripts/release/check-install.sh <tarball> [web port]
set -eu

tarball=${1:?check-install.sh <tarball> [web port]}
port=${2:-4990}
# /tmp, not $TMPDIR: that is so long on macOS that the agents' sockets would not fit in the home, and
# the daemon refuses to be installed there (checks.rs).
work=$(mktemp -d /tmp/ci.XXXXXX)
lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
daemon=""
desktop=""
# Only the two processes started below, by pid.
cleanup() {
  [ -z "$desktop" ] || kill "$desktop" 2>/dev/null || true
  [ -z "$daemon" ] || { kill "$daemon" 2>/dev/null || true; wait "$daemon" 2>/dev/null || true; }
  # install.sh told LaunchServices about this Quoll.app; `open -a Quoll` must not find it later.
  [ "$(uname)" != Darwin ] || "$lsregister" -u "$work/home/Applications/Quoll.app" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

cp "$tarball" "$work/captain.tar.gz"
node --input-type=module -e '
  import { generateKeyPairSync } from "node:crypto";
  import { readFileSync, writeFileSync } from "node:fs";
  import { sshsig } from "./scripts/release/sshsig.ts";
  const f = process.argv[1];
  const { privateKey, publicKey } = generateKeyPairSync("ed25519");
  writeFileSync(f + ".sshsig", sshsig(privateKey, readFileSync(f)));
  writeFileSync(process.argv[2], publicKey.export({ type: "spki", format: "der" }).toString("base64"));
' "$work/captain.tar.gz" "$work/pub"

export HOME="$work/home" CAPTAIN_INSTALL_TEST=1 CAPTAIN_INSTALL_TEST_PUBKEY="$(cat "$work/pub")"
mkdir -p "$HOME"
# No Node on PATH for install.sh: v2 must install without it.
env PATH=/usr/bin:/bin sh scripts/install.sh --from "$work/captain.tar.gz" --no-launchd
if [ "$(uname)" = Darwin ]; then
  # Again over an install from before 12/24, whose app was Captain.app: one app is left, and the old
  # place leads to it.
  apps="$HOME/Applications"
  mv "$apps/Quoll.app" "$apps/Captain.app"
  env PATH=/usr/bin:/bin sh scripts/install.sh --from "$work/captain.tar.gz" --no-launchd
  test -d "$apps/Quoll.app" && test ! -L "$apps/Quoll.app"
  test "$(readlink "$apps/Captain.app")" = Quoll.app
fi
export CAPTAIN_HOME="$HOME/.captain" CAPTAIN_WEB_PORT="$port"
current="$CAPTAIN_HOME/daemon/current"
"$current/bin/capi" daemon run >"$work/daemon.log" 2>&1 &
daemon=$!
for _ in $(seq 1 40); do "$HOME/.local/bin/capi" status && break; sleep 0.5; done
"$HOME/.local/bin/capi" status | grep -q "buildHash: $(cat "$current/BUILD_HASH")" \
  || { cat "$work/daemon.log"; exit 1; }

if [ "$(uname)" = Darwin ]; then
  # install.sh moved Quoll.app into ~/Applications, signed, with this build's hash.
  app="$HOME/Applications/Quoll.app"
  codesign --verify --strict --verbose=2 "$app"
  test "$(/usr/libexec/PlistBuddy -c 'Print :CaptainBuildHash' "$app/Contents/Info.plist")" \
    = "$(cat "$current/BUILD_HASH")"
  test ! -e "$current/Quoll.app"
  # It starts and stays up next to the daemon (a crash at launch exits at once). A copy with the test
  # identifier starts: macOS keeps permissions per identifier, and this Mac's owner uses Quoll.
  trial="$work/Quoll Test.app"
  cp -R "$app" "$trial"
  /usr/libexec/PlistBuddy -c 'Set :CFBundleIdentifier dev.captain.desktop.test' \
    -c 'Set :CFBundleName Quoll Test' -c 'Set :CFBundleDisplayName Quoll Test' \
    "$trial/Contents/Info.plist"
  codesign --force --sign - --timestamp=none "$trial"
  "$trial/Contents/MacOS/captain-desktop" >"$work/desktop.log" 2>&1 &
  desktop=$!
  sleep 8
  kill -0 "$desktop" || { cat "$work/desktop.log"; exit 1; }
fi
echo "check-install: $(basename "$tarball") installs and starts"
