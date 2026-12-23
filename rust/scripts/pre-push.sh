#!/bin/sh
# The pre-push hook's Rust half: clippy and the tests of the crates this branch changed and of those
# that depend on them, as CI's `rust` job picks them (.github/scripts/rust-scope.py). A branch that
# changes nothing under rust/ skips it: CI still runs that job on every PR. Run from rust/, through
# clean-git-env.sh.
set -eu
pkgs=--workspace
if files=$(git diff --name-only origin/main...HEAD 2>/dev/null) && [ -n "$files" ]; then
  if ! printf '%s\n' "$files" | grep -q '^rust/'; then
    echo "nothing under rust/ changed: skipped"
    exit 0
  fi
  if scope=$(cd .. && printf '%s\n' "$files" | python3 .github/scripts/rust-scope.py) && [ "$scope" != all ]; then
    pkgs=$scope
  fi
fi
echo "crates: $pkgs"
# shellcheck disable=SC2086 # several arguments on purpose
cargo clippy $pkgs --all-targets --locked -q -- -D warnings
# shellcheck disable=SC2086
cargo test $pkgs --locked -q
