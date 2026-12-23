# Captain as an MCP server

Outside AI clients (Claude Code, Claude Desktop, other agents) can read Captain and, if you allow
it, change tasks in one subtree. Agents that Captain itself runs keep using `capi`.

## 1. Issue a token

```sh
capi token create "claude desktop"                                   # read-only, 24 h
capi token create "outside claude" --writes --scope t_7f3a --ttl-hours 8   # may change t_7f3a's subtree
capi token list
capi token revoke tk_1a2b
```

The bearer value (`tk_….<secret>`) is shown once. Only its hash is kept (`~/.captain/tokens.json`).

## 2. Connect a client

Streamable HTTP, served by the daemon on its loopback web port (4797 for `~/.captain`):

```sh
claude mcp add --transport http captain http://127.0.0.1:4797/captain/mcp \
  --header "Authorization: Bearer tk_….<secret>"
```

stdio, for clients that only start programs (Claude Desktop):

```json
{ "mcpServers": { "captain": { "command": "capi", "args": ["mcp"],
  "env": { "CAPTAIN_TOKEN": "tk_….<secret>" } } } }
```

`capi mcp` forwards to the same endpoint (`CAPTAIN_MCP_URL` overrides it).

## What a client can do

- Tools are generated from the protocol snapshot: every method an `external` caller may call.
  Reads (task tree, task, brief, history, report, plan, Needs-you asks, runs and their screens,
  events, code diff/read/search, wiki, trials) work with any token.
- Writes (create/update/move/log tasks, dependencies, start/stop/message runs, ask a question) need
  a token with `--writes`, and only touch tasks under its `--scope` (or anywhere with `--all-tasks`).
  A task whose plan is not approved yet cannot be started: that waits for your approval.
- Never through MCP, whatever the token: approving plans, answering your asks, verdicts, deleting
  tasks, take-over, connectors, the browser, messages to Captain itself. Those stay yours.
- Events record the client as `token:<id>`.

With Claude Code, also keep it from going around the token: on the Mac mini check (12/20) Claude's
first move with a read-only token was to run `capi` in Bash, which acts as you. Start it with
`--disallowedTools Bash` for such sessions, or add a permission rule that denies `Bash(capi *)`.

Honest limit: a local client with a shell (Claude Code) can read `~/.captain/user.key` and use
`capi` as you. The token boundary is real for clients without a shell, and for the rest it keeps
mistakes in scope and makes the event log say who did what.
