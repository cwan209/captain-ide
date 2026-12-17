# Fake agent

Plays Claude Code from a YAML script, without an LLM (docs/TECH_DESIGN.md §17.3). It takes the
same argv as `claude` (`--session-id`, `--settings`, `--model`, `--messaging-socket-path`,
`--allowedTools …`, `-- <prompt>`), so the fake adapter is the Claude adapter with
`LaunchPlan.file/args` pointed here:

    node test/fake-agent/main.ts --script complete-task <the claude args>

- **Hooks**: runs the hook commands from the `--settings` file exactly as Claude does (payload JSON
  on stdin, `matcher` against the tool name). SessionStart, UserPromptSubmit and SessionEnd fire on
  their own unless `auto_hooks: false`.
- **Input**: lines on stdin (pty or pipe) and frames on the inbox socket
  (`{"type":"user","message":{"content":"…"}}`, one JSON per line). `/exit` ends the session.
- **Script**: `--script <name|path>` or `FAKE_AGENT_SCRIPT`; names resolve in
  `FAKE_AGENT_SCRIPTS_DIR` (default `scripts/`).
- **Log**: `FAKE_AGENT_LOG=<file>` or `FAKE_AGENT_LOG_DIR=<dir>` (one `<session>.jsonl` each):
  start, inputs, hooks with exit codes, tools, spawned pids, exit. The harness reads it for
  assertions and invariants.

Steps (see `script.ts` for the schema):

| step                                            | does                                                                                        |
| ----------------------------------------------- | ------------------------------------------------------------------------------------------- |
| `print: text`                                   | write to the terminal                                                                       |
| `sleep: 2s`                                     | pause (also models "long silence")                                                          |
| `emit: {hook, payload}`                         | fire any hook with extra payload fields                                                     |
| `tool: {name, input, run}`                      | PreToolUse, run `run` in sh, PostToolUse                                                    |
| `sh: cmd`                                       | `tool` with name Bash                                                                       |
| `stop: message`                                 | print, then Stop with `last_assistant_message`                                              |
| `wait_input: {contains, timeout}`               | wait for a message containing text                                                          |
| `branch: {cases: [{contains, steps}], default}` | next message decides what to do                                                             |
| `repeat: {times, steps}`                        | loop (no `times`: forever)                                                                  |
| `permission: {tool}`                            | permission dialog + Notification; Enter/1 approves, 2 declines                              |
| `trust_dialog: {}`                              | workspace trust dialog; the default (Enter) exits, as in Claude (spike §8)                  |
| `clobber_config: {}`                            | once ~/.claude.json changes, write back the copy read at start (Claude's stale write, #149) |
| `spawn_detached: cmd`                           | background process outside the process group (cleanup tests)                                |
| `git: {commit, push}`                           | `git add -A && git commit [&& git push]`                                                    |
| `spend: usd`                                    | add to the session's running cost; interactive: run the statusLine command                  |
| `exit: code`                                    | SessionEnd, then exit                                                                       |
| `crash: {signal \| code}`                       | die without SessionEnd                                                                      |

With a prompt argument the steps are the first turn's answer (UserPromptSubmit fires before them);
without one they start right away.

Top level: `prompt` (default `> `), `auto_hooks`, `end: idle|exit`, `on_sighup: exit|ignore`,
`reply` (the idle answer after the steps, `{input}` = the message; default `ok`), `turn_cost_usd`
(the running cost survives `--resume`, as in Claude Code)
(headless). A bare list is just the steps.

**Headless** (`-p --input-format stream-json --output-format stream-json`, how Captain and
verifiers run, spike §3): no terminal output; stdout is one JSON event per line instead.

- Starts with `{"type":"system","subtype":"init",…}`; the steps answer the first stdin message.
  A `branch` inside an open turn matches that turn's message instead of waiting for a new one,
  so `repeat: {steps: [branch …]}` answers every message, the first included.
- `print` and `stop` become assistant text messages, `tool`/`sh` an assistant `tool_use` plus a
  `user` `tool_result`. Each `stop` ends the turn with a `result` whose `total_cost_usd` is
  cumulative for the session. Hooks fire as in the TUI.
- stdin lines are `{"type":"user","message":{"content":"…"}}`; each one is its own turn (real
  Claude may merge a message sent mid-turn into the running turn; the fake does not).
- `{"type":"control_request","request":{"subtype":"interrupt"}}` answers with `control_response`,
  fires `Interrupt` and ends the turn with `result.subtype = error_during_execution`; the rest of
  the script is dropped and idle answers follow.
- When stdin closes it exits with code 1, like `claude -p`.

With `FAKE_AGENT_TRUST=1` and a `$HOME/.claude.json`, the agent checks workspace trust as Claude does (the working
directory or a directory above it accepted) and shows the trust dialog before starting if not.
