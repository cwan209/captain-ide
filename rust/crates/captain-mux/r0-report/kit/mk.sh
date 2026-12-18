#!/bin/zsh
# mk.sh NAME RUNDIR CMD... -> writes RUNDIR/launch.command
name=$1 rd=$2; shift 2
mkdir -p $rd
{
  echo '#!/bin/zsh'
  echo -E "printf '\\e]0;$name\\a'"
  [[ -n $NORESIZE ]] || echo -E "printf '\\e[8;45;160t'"
  echo -E "printf '\\e[3;40;60t'"
  echo "sleep 0.5; clear"
  echo "cd /tmp/capi-mux-r0/work"
  echo "export PS1='r0 %1~ %# ' LANG=${LANG:-en_US.UTF-8}"
  echo "export PATH=$HOME/repos/captain-mux-r0/rust/target/release:\$PATH"
  printf 'exec /usr/bin/python3 -I %s %s' $HOME/repos/captain-mux-r0-reports/2026-12-18/kit/relay.py $rd
  for a in "$@"; do printf ' %q' "$a"; done; echo
} > $rd/launch.command
chmod +x $rd/launch.command
echo $rd/launch.command
