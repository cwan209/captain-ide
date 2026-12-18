#!/bin/zsh
# drag.sh RUNDIR FROMCOL TOCOL ROW [V]  (1-based cells; V = vertical drag, FROM/TO are rows and ROW is the column)
R=$1 a=$2 b=$3 r=$4 K=~/repos/captain-mux-r0-reports/2026-12-18/kit/k.py
pos() { [[ -n $5 ]] && echo "$r;$1" || echo "$1;$r"; }
$K $R input "\x1b[<0;$(pos $a x x x $5)M" >/dev/null
step=$(( (b - a) / 6 )); [[ $step -eq 0 ]] && step=$(( b > a ? 1 : -1 ))
c=$a; for i in 1 2 3 4 5 6; do c=$((c + step)); $K $R input "\x1b[<32;$(pos $c x x x $5)M" >/dev/null; sleep 0.25; done
$K $R input "\x1b[<32;$(pos $b x x x $5)M" >/dev/null
$K $R input "\x1b[<0;$(pos $b x x x $5)m" >/dev/null
