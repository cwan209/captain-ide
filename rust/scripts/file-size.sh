#!/bin/sh
# Keep Rust files small so parallel lines stop colliding in the same file
# (Luke 12/19: small PRs, small files).
# A file over LIMIT lines fails, unless rust/file-size-allowlist.txt lists it; a listed file may
# shrink but never grow past its recorded size. Run from rust/. `--update` rewrites the allowlist
# from the current tree, which can only drop entries or lower them. Entries started (12/19) at
# size + 150 so PRs already in flight still pass; tighten with --update once they land.
#
# BASE=<commit>: a file that is over there already, and no bigger here, is only warned about. Two PRs
# can each stay under the limit and be over it together (#1310): that is for a change to that file to
# mend, not for every other PR. CI sets it on PRs; its runs on main do not, so main turns red.
set -eu
LIMIT=800
LIST=file-size-allowlist.txt
tmp=$(mktemp)
over=$(mktemp)
trap 'rm -f "$tmp" "$over"' EXIT
git ls-files '*.rs' | while read -r f; do
  printf '%s %s\n' "$(wc -l <"$f" | tr -d ' ')" "$f"
done >"$tmp"

if [ "${1:-}" = "--update" ]; then
  awk -v limit="$LIMIT" 'NR == FNR { max[$1] = $2; next } $1 > limit {
      if (!($2 in max)) { print "file-size: " $2 " has " $1 " lines; split it before it lands" > "/dev/stderr"; bad = 1; next }
      print $2, ($1 < max[$2] ? $1 : max[$2])
    } END { exit bad }' "$LIST" "$tmp" | sort >"$LIST.new"
  mv "$LIST.new" "$LIST"
  exit 0
fi

# "<lines> <file> <allowed>" for each file that is too long.
awk -v limit="$LIMIT" 'NR == FNR { max[$1] = $2; next }
  { allowed = ($2 in max) ? max[$2] : limit }
  $1 > allowed { print $1, $2, allowed }' "$LIST" "$tmp" >"$over"

bad=0
while read -r lines f allowed; do
  before=0
  if [ -n "${BASE:-}" ] && git cat-file -e "$BASE:./$f" 2>/dev/null; then
    before=$(git show "$BASE:./$f" | wc -l | tr -d ' ')
  fi
  if [ "$lines" -le "$before" ]; then
    echo "::warning::file-size: $f has $lines lines (allowed $allowed), $before already before this change."
    continue
  fi
  bad=1
  if [ "$allowed" -gt "$LIMIT" ]; then
    echo "file-size: $f grew to $lines lines (allowlisted at $allowed). Split it before adding to it."
  else
    echo "file-size: $f has $lines lines (limit $LIMIT). Split it by concern into child modules, in its own PR."
  fi
done <"$over"
exit "$bad"
