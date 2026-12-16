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
exec node test/smoke/run.ts --report-issue "$@"
