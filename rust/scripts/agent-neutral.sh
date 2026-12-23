#!/bin/sh
# Only captain-adapters knows one agent program from another (docs/ARCHITECTURE.md §7): every
# `claude_code::` elsewhere is work a second adapter would have to undo. The files that still
# have one are in rust/agent-neutral-allowlist.txt with how many; a count may fall, never rise.
# Run from rust/. `--update` lowers the counts to today's.
set -eu
LIST=agent-neutral-allowlist.txt
tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
git ls-files 'crates/*/src/*.rs' | grep -v '^crates/captain-adapters/' | while read -r f; do
  n=$(grep -c 'claude_code::' "$f" || true)
  [ "$n" -eq 0 ] || printf '%s %s\n' "$f" "$n"
done >"$tmp"

status=0
awk 'FILENAME == ARGV[1] { max[$1] = $2; next }
  $2 > max[$1] {
    print "agent-neutral: " $1 " names claude_code:: " $2 " time(s), " max[$1] + 0 " allowed. Put it behind the Adapter trait, or in a neutral module of captain-adapters."
    bad = 1
  }
  END { exit bad }' "$LIST" "$tmp" || status=1

if [ "${1:-}" = "--update" ] && [ "$status" -eq 0 ]; then cp "$tmp" "$LIST"; fi
exit "$status"
