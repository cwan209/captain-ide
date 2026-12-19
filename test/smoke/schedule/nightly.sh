#!/bin/sh
# Nightly smoke run (test/smoke/README.md): update a dedicated checkout to origin/main, install its
# dependencies, run the smoke test, report to GitHub. launchd calls this; it also works by hand:
#
#   sh test/smoke/schedule/nightly.sh            # in the dedicated checkout
#
# The checkout must be one nobody edits: it is reset to origin/main every time.
set -eu
cd "$(dirname "$0")/../../.."
# launchd starts this with a bare PATH: add where rustup puts cargo (the Rust build needs it), Node
# and Homebrew.
export PATH="$HOME/.cargo/bin:$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
if ! command -v cargo >/dev/null 2>&1; then
  echo "smoke: cargo not found (install rustup); the nightly builds the Rust v2 tarball" >&2
  exit 2
fi
if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
  echo "smoke: $(pwd) has local changes; refusing to reset it" >&2
  exit 2
fi
git fetch -q origin main
git checkout -q --detach origin/main
corepack pnpm install --frozen-lockfile --silent
# Playwright may want a Chromium build that was never downloaded; fall back to the newest one in
# its cache rather than download from a nightly job.
if [ -z "${PW_CHROMIUM_PATH:-}" ]; then
  for c in $(ls -d "$HOME"/Library/Caches/ms-playwright/chromium-* 2>/dev/null | sort -t- -k3 -n -r); do
    for b in "$c"/chrome-mac*/Chromium.app/Contents/MacOS/Chromium \
      "$c"/chrome-mac*/Google\ Chrome\ for\ Testing.app/Contents/MacOS/Google\ Chrome\ for\ Testing; do
      if [ -x "$b" ]; then PW_CHROMIUM_PATH=$b; export PW_CHROMIUM_PATH; break 2; fi
    done
  done
fi
# The nightly guards what Luke runs today: the v2 (Rust) build, full tier (the TUI v2 journey and the
# light web check), with the daemon under launchd as `capi daemon install` sets it up. The frozen v1
# (TS) build no longer runs nightly: a second full run doubles the time and the Claude cost for code
# that only changes when Luke asks for a fix; run `node test/smoke/run.ts --impl ts` by hand then.
exec node test/smoke/run.ts --impl rust --launchd --report-issue "$@"
