#!/usr/bin/env bash
# Checks out today's main with the given PR heads merged into it, and writes the files they change to
# $RUNNER_TEMP/changed-files (retest.yml, for scripts/merge.ts).
set -euo pipefail

git config user.name retest
git config user.email retest@localhost
git fetch -q origin main
git checkout -q --detach origin/main
for head in "$@"; do
  git fetch -q origin "$head"
  # merge.ts leaves it out too: GitHub reports the conflict once the ones before it landed.
  git merge -q --no-ff --no-edit "$head" || {
    git merge --abort
    echo "::warning::$head conflicts, left out"
  }
done
if [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ]; then
  echo "::error::nothing to test: every head conflicts, or is on main already"
  exit 1
fi
git diff --name-only origin/main HEAD > "$RUNNER_TEMP/changed-files"
echo "main $(git rev-parse origin/main) + $*" >> "$GITHUB_STEP_SUMMARY"
