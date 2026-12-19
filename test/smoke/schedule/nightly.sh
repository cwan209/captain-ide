#!/bin/sh
# Nightly smoke run (test/smoke/README.md): update a dedicated checkout to origin/main, install its
# dependencies, run the smoke test, report to GitHub. launchd calls this; it also works by hand:
#
#   sh test/smoke/schedule/nightly.sh            # in the dedicated checkout
#
# The checkout must be one nobody edits: it is reset to origin/main every time.
set -eu
cd "$(dirname "$0")/../../.."
export PATH="$HOME/.local/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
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
# The nightly guards what Luke runs today: the v1 (TS) build under launchd. It moves to the Rust
# build (drop both flags) at the switch (docs/proposals/V2-RUST.md §7).
exec node test/smoke/run.ts --impl ts --launchd --report-issue "$@"
