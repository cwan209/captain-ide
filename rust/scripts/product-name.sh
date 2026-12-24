#!/bin/sh
# The product is called Quoll since 12/24 (Luke); crates, types, ~/.captain and comments keep the old
# name. A text that says "Captain" (or "Capi", its name for a few hours) would show people and agents a second name. The files that must
# know the old one (texts from before, captain_protocol::renamed) are in
# rust/product-name-allowlist.txt with how many; a count may fall, never rise.
# Run from rust/. `--update` lowers the counts to today's.
set -eu
LIST=product-name-allowlist.txt
tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
# Comments and char literals are matched first, so that a quote inside one starts no string.
git ls-files 'crates/*.rs' | xargs perl -0777 -ne '
  my $n = 0;
  while (m{//[^\n]*|/\*.*?\*/|\bb?r(\#*)".*?"\1|b?"(?:\\.|[^"\\])*"|b?\x27(?:\\.[^\x27]*|[^\x27\\])\x27}gs) {
    my $s = $&;
    next if $s =~ m{^/[/*]};
    $n++ while $s =~ /(?:(?<!\w)|(?<=\\[ntr]))(?:Captain|Capi)(?!\w)|\[captain\]/g;
  }
  print "$ARGV $n\n" if $n;
' >"$tmp"

status=0
awk 'FILENAME == ARGV[1] { max[$1] = $2; next }
  $2 > max[$1] {
    print "product-name: " $1 " has " $2 " text(s) that say Captain or Capi, " max[$1] + 0 " allowed. The product is called Quoll."
    bad = 1
  }
  END { exit bad }' "$LIST" "$tmp" || status=1

if [ "${1:-}" = "--update" ] && [ "$status" -eq 0 ]; then cp "$tmp" "$LIST"; fi
exit "$status"
