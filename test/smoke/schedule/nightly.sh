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
  echo "smoke: cargo not found (install rustup); the nightly builds the Rust tarball" >&2
  exit 2
fi
if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
  echo "smoke: $(pwd) has local changes; refusing to reset it" >&2
  exit 2
fi
git fetch -q origin main
git checkout -q --detach origin/main
corepack pnpm install --frozen-lockfile --silent
# The two builds (the release tarball and the app's driver build) take 7 GB (12/23), and this Mac's
# owner needs 15 free. The Mac check keeps a build around; it goes first.
node scripts/mac/kept-build.ts 23
free_gb=$(($(df -Pk "$HOME" | awk 'NR == 2 { print $4 }') / 1000000))
if [ "$free_gb" -lt 23 ]; then
  echo "smoke: only $free_gb GB free, 23 needed" >&2
  exit 2
fi
trap 'rm -rf rust/target/release-tarball rust/target/smoke-desktop' EXIT
# What Luke uses: the desktop app and `capi`, on one install, with the daemon under launchd as
# `capi daemon install` sets it up. The frozen v1 (TS) build runs by hand only (`--impl ts --cli`).
node test/smoke/run.ts --desktop --cli --impl rust --launchd --report-issue "$@"
