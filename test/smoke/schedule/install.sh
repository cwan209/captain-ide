#!/bin/sh
# Install or remove the nightly smoke LaunchAgent (dev.captain.smoke) on this Mac.
#
#   sh test/smoke/schedule/install.sh <checkout> [HH:MM]   # default 03:00 local time
#   sh test/smoke/schedule/install.sh --remove
#
# <checkout> is a dedicated clone or worktree of captain-ide that nightly.sh resets to origin/main.
set -eu
label=dev.captain.smoke
plist="$HOME/Library/LaunchAgents/$label.plist"
domain="gui/$(id -u)"
if [ "${1:-}" = --remove ]; then
  launchctl bootout "$domain/$label" 2>/dev/null || true
  rm -f "$plist"
  echo "removed $label"
  exit 0
fi
checkout=$(cd "${1:?usage: install.sh <checkout> [HH:MM]}" && pwd)
at=${2:-03:00}
hour=$(echo "$at" | cut -d: -f1 | sed 's/^0//')
minute=$(echo "$at" | cut -d: -f2 | sed 's/^0//')
logs="$HOME/.captain-smoke/logs"
mkdir -p "$logs" "$HOME/Library/LaunchAgents"
cat >"$plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>$label</string>
  <key>ProgramArguments</key>
  <array><string>/bin/sh</string><string>$checkout/test/smoke/schedule/nightly.sh</string></array>
  <key>StartCalendarInterval</key>
  <dict><key>Hour</key><integer>${hour:-0}</integer><key>Minute</key><integer>${minute:-0}</integer></dict>
  <key>StandardOutPath</key><string>$logs/nightly.out.log</string>
  <key>StandardErrorPath</key><string>$logs/nightly.err.log</string>
</dict>
</plist>
PLIST
launchctl bootout "$domain/$label" 2>/dev/null || true
launchctl bootstrap "$domain" "$plist"
echo "installed $label: every day at $at, checkout $checkout"
echo "run it now: launchctl kickstart $domain/$label"
