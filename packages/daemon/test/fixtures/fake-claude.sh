#!/bin/sh
# Minimal stand-in for `claude` in a pty: runs the hooks from --settings like Claude would, shows a
# prompt, and treats each typed line as a turn. Messages to its inbox socket are not simulated.
settings=""; session=""; prompt=""; resume=""
while [ $# -gt 0 ]; do
  case "$1" in
    --settings) settings="$2"; shift 2 ;;
    --session-id) session="$2"; shift 2 ;;
    --resume) session="$2"; resume=1; shift 2 ;;
    --) prompt="$2"; shift; break ;;
    *) shift ;;
  esac
done
hook() { # event json
  cmd=$(node -e "const s=require(process.argv[1]);process.stdout.write(s.hooks[process.argv[2]][0].hooks[0].command)" "$settings" "$1")
  printf '%s' "$2" | sh -c "$cmd"
}
if [ -n "$resume" ] && [ -f .fake-no-session ]; then
  # What Claude does when the session file is gone.
  printf 'No conversation found with session ID: %s\r\n' "$session"
  exit 1
fi
if [ -f .fake-untrusted ]; then
  printf 'Do you trust the files in this folder?\r\n\r\n  1. Yes, I trust this folder\r\n\342\235\257 2. No, exit\r\n'
  read -r _
  exit 1
fi
hook SessionStart "{\"session_id\":\"$session\",\"source\":\"startup\"}"
turn() {
  # A brief has newlines and quotes: let node write the JSON, as Claude would.
  json=$(node -e "process.stdout.write(JSON.stringify({session_id:process.argv[1],prompt:process.argv[2]}))" "$session" "$1")
  hook UserPromptSubmit "$json"
  printf 'working on: %s\r\n' "$1"
  json=$(node -e "process.stdout.write(JSON.stringify({session_id:process.argv[1],last_assistant_message:'did '+process.argv[2],background_tasks:[]}))" "$session" "$1")
  hook Stop "$json"
  # Like the real TUI, the prompt is redrawn a moment after the Stop hook: a send must wait for it.
  sleep 0.3
}
[ -n "$prompt" ] && turn "$prompt"
while :; do
  printf '\342\235\257 '
  IFS= read -r line || exit 0
  # Like the real TUI, take a bracketed paste as plain text.
  line=$(printf '%s' "$line" | tr -d '\033' | sed 's/\[20[01]~//g')
  case "$line" in
    /exit) hook SessionEnd "{\"reason\":\"prompt_input_exit\"}"; exit 0 ;;
    *) turn "$line" ;;
  esac
done
