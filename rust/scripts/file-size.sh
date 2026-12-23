#!/bin/sh
# Keep Rust files small so parallel lines stop colliding in the same file
# (Luke 12/19: small PRs, small files).
# A file over LIMIT lines fails, unless rust/file-size-allowlist.txt lists it; a listed file may
# shrink but never grow past its recorded size. Run from rust/. `--update` rewrites the allowlist
# from the current tree, which can only drop entries or lower them. Entries started (12/19) at
# size + 150 so PRs already in flight still pass; tighten with --update once they land.
# With $CHANGED_FILES (a list of repo-relative paths, set by CI on a PR) only those files fail: two
# PRs that each fit can together push a file over, and that must not turn every other PR red
# (card.rs, 12/23). The rest is printed; main's own runs have no list and still fail.
set -eu
LIMIT=800
LIST=file-size-allowlist.txt
tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
git ls-files '*.rs' | while read -r f; do
  printf '%s %s\n' "$(wc -l <"$f" | tr -d ' ')" "$f"
done >"$tmp"

if [ "${1:-}" = "--update" ]; then
  awk -v limit="$LIMIT" 'FILENAME == ARGV[1] { max[$1] = $2; next } $1 > limit {
      if (!($2 in max)) { print "file-size: " $2 " has " $1 " lines; split it before it lands" > "/dev/stderr"; bad = 1; next }
      print $2, ($1 < max[$2] ? $1 : max[$2])
    } END { exit bad }' "$LIST" "$tmp" | sort >"$LIST.new"
  mv "$LIST.new" "$LIST"
  exit 0
fi

awk -v limit="$LIMIT" -v changed="${CHANGED_FILES:-}" '
  BEGIN { while (changed != "" && (getline f < changed) > 0) mine[f] = 1
          all = changed == "" || ("rust/file-size-allowlist.txt" in mine) }
  function fail(f) { if (all || ("rust/" f) in mine) bad = 1; else print "  (not changed by this PR, so it passes)" }
  FILENAME == ARGV[1] { max[$1] = $2; next }
  $1 > limit && !($2 in max) {
    print "file-size: " $2 " has " $1 " lines (limit " limit "). Split it by concern into " $2 "/ child modules, in its own PR."
    fail($2)
  }
  ($2 in max) && $1 > max[$2] {
    print "file-size: " $2 " grew to " $1 " lines (allowlisted at " max[$2] "). Split it before adding to it."
    fail($2)
  }
  END { exit bad }' "$LIST" "$tmp"
