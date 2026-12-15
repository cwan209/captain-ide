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

| step                                            | does                                                                       |
| ----------------------------------------------- | -------------------------------------------------------------------------- |
| `print: text`                                   | write to the terminal                                                      |
| `sleep: 2s`                                     | pause (also models "long silence")                                         |
| `emit: {hook, payload}`                         | fire any hook with extra payload fields                                    |
| `tool: {name, input, run}`                      | PreToolUse, run `run` in sh, PostToolUse                                   |
| `sh: cmd`                                       | `tool` with name Bash                                                      |
| `stop: message`                                 | print, then Stop with `last_assistant_message`                             |
| `wait_input: {contains, timeout}`               | wait for a message containing text                                         |
| `branch: {cases: [{contains, steps}], default}` | next message decides what to do                                            |
| `repeat: {times, steps}`                        | loop (no `times`: forever)                                                 |
| `permission: {tool}`                            | permission dialog + Notification; Enter/1 approves, 2 declines             |
| `trust_dialog: {}`                              | workspace trust dialog; the default (Enter) exits, as in Claude (spike §8) |
| `spawn_detached: cmd`                           | background process outside the process group (cleanup tests)               |
| `git: {commit, push}`                           | `git add -A && git commit [&& git push]`                                   |
| `exit: code`                                    | SessionEnd, then exit                                                      |
| `crash: {signal \| code}`                       | die without SessionEnd                                                     |

With a prompt argument the steps are the first turn's answer (UserPromptSubmit fires before them);
without one they start right away.

Top level: `prompt` (default `> `), `auto_hooks`, `end: idle|exit`, `on_sighup: exit|ignore`.
A bare list is just the steps.

Not yet: headless `-p` stream-json mode (needed for the Captain dock tests, M2).
