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
  # Left out, it passed untested and broke main (#1653 with #1659, 12/24): in GitHub's eyes it may still
  # merge, once the others have landed as squashed commits.
  git merge -q --no-ff --no-edit "$head" || {
    echo "::error::$head conflicts with main or a head before it: nothing was tested"
    exit 1
  }
done
if [ "$(git rev-parse HEAD)" = "$(git rev-parse origin/main)" ]; then
  echo "::error::nothing to test: every head is on main already"
  exit 1
fi
git diff --name-only origin/main HEAD > "$RUNNER_TEMP/changed-files"
echo "main $(git rev-parse origin/main) + $*" >> "$GITHUB_STEP_SUMMARY"
