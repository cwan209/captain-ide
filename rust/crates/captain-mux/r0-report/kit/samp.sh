#!/bin/zsh
# samp.sh OUT label=pid ... : sample %cpu,rss every 0.5s until OUT.stop
out=$1; shift; rm -f $out.stop; : > $out
while [[ ! -e $out.stop ]]; do
  ts=$(python3 -c 'import time;print(round(time.time(),2))')
  for kv in "$@"; do l=${kv%%=*}; p=${kv#*=}; v=$(ps -o %cpu=,rss= -p $p 2>/dev/null | xargs); echo "$ts $l $v" >> $out; done
  sleep 0.5
done
