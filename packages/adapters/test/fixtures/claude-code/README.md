# Claude Code signal fixtures

- `recorded-hooks.json`: **recorded** from Claude Code 2.1.347 on the Mac mini (12/15), one real
  pty run through captaind (spawn → tools → Stop → SessionEnd) with `CAPTAIN_RECORD_FIXTURES=1`, plus
  two `claude -p` calls for `PermissionRequest` and `PostToolUseFailure`. Home paths are scrubbed to
  `/Users/me`; nothing else is edited except `Stop.last_assistant_message`.
- `hooks.json`: hand-written cases recording can't produce on demand (a PR URL in Bash output,
  background tasks, StopFailure, Interrupt). Their shape follows the recorded payloads.
- `stream.jsonl`: hand-written headless stream lines (spike §3).

What the recording showed, compared with the hand-written versions:

- `PermissionRequest` has **no** `tool_use_id` (it has `permission_suggestions`), so the adapter's
  request id falls back to `<run>:<tool>`.
- `PostToolUse` fires only for calls that succeeded. A failed call fires `PostToolUseFailure`
  (`error: "Exit code 1\n…"`, `is_interrupt`), which Captain does not hook yet.
- Edit's `tool_response` has no `success` flag; Bash's has no exit code, and `stdout` loses its
  trailing newline.
- `effort` is an object (`{"level":"medium"}`), not a string. Every event also carries `cwd`,
  `transcript_path`, `prompt_id`, `permission_mode`, `model` and `context_window` where relevant.

To record again: start captaind with `CAPTAIN_RECORD_FIXTURES=1` (it passes the variable to agents)
and `cap hook` appends every payload to `$CAPTAIN_HOME/fixtures/<event>.jsonl`.
