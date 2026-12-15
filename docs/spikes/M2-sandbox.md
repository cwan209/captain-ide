# M2 spike: agent sandbox and the keychain (issue #29)

Measured on the Mac mini, 2026-12-15, Claude Code 2.1.347, macOS 27.2. Real Claude (haiku) runs,
both `claude -p --settings` directly and a worker started by a dev daemon in `~/.captain-dev`.

## Summary

| What the agent tries (from Bash) | Result with the per-run sandbox |
|---|---|
| read `~/.captain/user.key` | **denied** (`Operation not permitted`) |
| Read tool on `user.key` | **denied** by a `Read(//…)` permission rule (the Read tool is not sandboxed) |
| write `captain.db`, `runs/`, other Captain data | **denied** |
| write `~/Library/LaunchAgents`, `~/.claude/`, files in `$HOME` | **denied** |
| write its own worktree, `$TMPDIR` | allowed |
| `git commit` in a task worktree (writes the main repo's `.git`) | allowed (common git dir is in `allowWrite`) |
| write the repo's `.git/hooks`, `git config` | **denied** |
| connect to the daemon socket (`cap status`, `cap task log`) | allowed (the one listed socket) |
| connect to any other Unix socket | **denied** |
| `ps` / read another process's environment | **denied** (`/bin/ps: Operation not permitted`) |
| HTTPS to github.com | allowed (allow-list) |
| HTTPS to any other host | **denied** (`allowedDomains`) |
| `security find-generic-password -w` on an ordinary item | **allowed — not blocked** |

## The keychain is not closed by the sandbox

Claude Code's Seatbelt profile contains `(allow mach-lookup (global-name "com.apple.SecurityServer"))`
and no setting removes it (`allowMachLookup` only adds). Nesting our own `sandbox-exec` inside it
fails (`sandbox_apply: Operation not permitted`), and wrapping the whole `claude` process in our own
profile would also cut Claude off from its own login.

So whether an agent can read a keychain item depends only on the item's access list:

- **Items created with `/usr/bin/security`** trust `/usr/bin/security` (partition `apple-tool:`).
  Any process of the user reads them without a prompt. On the Mac mini this includes
  `Claude Code-credentials` (Claude's OAuth token) and `gh:github.com` (gh's token). Only the
  access lists were inspected, not the values.
- **Items created by a signed helper with `SecItemAdd`** trust only that helper (cdhash partition).
  Test: a 30-line Swift helper stored a dummy value; `security find-generic-password -w` then
  raised a system dialog. Luke clicked Allow twice (value returned after ~12 s), then Deny once
  (exit 128, nothing returned, 3 s). With nobody at the screen the call just waits.

Consequences for the design:

- Captain's own secrets (§18.3, §22.8) go through the helper; the helper's path is `denyRead` in
  the sandbox so an agent cannot run it to read on Captain's behalf. The dialog names `security`
  as the requester: the right answer is always Deny.
- Claude's and gh's tokens stay readable by any agent. gh's is hard to avoid anyway (agents push
  with gh). Claude's token can be stolen; the Bash network allow-list narrows where it can be sent,
  it does not stop it. Closing this needs agents in a separate macOS user: later than M2.

## Other findings

- A broad `Edit(//~/.captain/**)` deny rule is merged into the sandbox's write denials and also
  closes the worktrees under `~/.captain/worktrees/`. Deny exact paths only.
- `git push -u` pushes but fails to record the upstream (`could not lock config file`): the repo
  config is read-only to agents. Push without `-u`, or let the daemon set upstreams.
- `CAPTAIN_SANDBOX=0` turns the sandbox off for debugging; `CAPTAIN_SANDBOX_DOMAINS` adds hosts.
