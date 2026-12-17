# captain-ide

Captain is a task-centric, model-agnostic agent IDE for one person. You describe the work, Captain
splits it into a task tree, you review the plan, and agents run the leaves in their own worktrees
while you watch, answer questions, and step in. A background daemon (`captaind`) owns every agent
process and the database, so closing the window never stops the work.

![Captain's home screen in the terminal](docs/images/01-home.png)

**Status: early, personal tool.** macOS only for the daemon. Agents are Claude Code (the only adapter
so far). The terminal UI's own text is in Chinese for now. Design: [`docs/TECH_DESIGN.md`](docs/TECH_DESIGN.md)
(architecture, data model) and [`docs/PROTOCOL.md`](docs/PROTOCOL.md); development setup:
[`CONTRIBUTING.md`](CONTRIBUTING.md).

## How it works

```
 capi tui ─┐                       ┌─ Captain      (headless Claude Code: plans, routes, never codes)
 browser  ─┼── socket / ws ── captaind ─┼─ leaders     (one per tree node with children: hand out and review)
 capi CLI ─┘   (127.0.0.1)    │    ├─ workers     (real Claude Code in a pty, one git worktree per task)
                              │    └─ verifiers   (check a task against its acceptance criteria)
                              └─ SQLite + append-only event log, ptys, git, polled sources
```

- **The task tree is the source of truth.** Every task has a brief, acceptance criteria, a model and
  an effort; runs are separate from tasks, so the same task can be rerun with another model.
  `PLAN.md` is generated from the tree, never edited by hand.
- **One daemon, three clients.** `capi tui` is the main interface; the browser version mirrors it for
  what a terminal does badly; the `capi` CLI can do everything the UIs can, so an agent can drive
  the whole system (`--json`, stable exit codes, compare-and-set writes).
- **Rules are checked by code, not by asking the model nicely.** Agents run in a sandbox with a
  per-role policy, the CLI checks who may call what, and the daemon (not an LLM) routes external
  events to the right task.

## A tour

### Home

Top-level tasks with progress, the selected task's tree as boxes with connector lines, **Needs you**
(questions, permission asks and plans waiting for review) and the chat with Captain. Tell Captain what
you want; it sizes the work and either starts it at once or drafts a tree for you to review.

### Task page: tree, node, real terminal

![A task page: the tree, the selected node, the agent's real terminal and its links](docs/images/02-task-page.png)

One tab per top-level task (`^b 1`–`^b 9`). Left: the tree and the selected node's brief, acceptance,
status, cost and evidence. Middle: the agent's **real terminal**, not a transcript; press Enter to
take it over and `^b o` to hand it back. Right: links (PRs with CI state, evidence, the plan).
`m` opens the node menu: start, stop, rerun with another model, mark done/cancelled/blocked, verify,
add a subtask, edit, archive, delete.

`v` switches the tree between boxes and an indented list:

![The same task page with the tree as an indented list](docs/images/03-tree-list.png)

### Plan review

![The plan tab: the generated PLAN.md with an inline comment, and the plan tree](docs/images/04-plan-review.png)

A draft tree waits in Needs you. In the plan tab you read the generated `PLAN.md` (rendered, `s` for
source), comment on quoted text or on a node (`c`), edit the tree in place (add, move, delete,
dependencies, model, effort), and ask a read-only reviewer agent to check the split (`K`: missing
work, wrong dependencies, uneven sizes, untestable acceptance). Its findings land as comments.
![plan.check findings shown inline under a subtask](docs/images/05-plan-check.png)

Approve to turn the drafts into runnable tasks, or send the plan back to Captain with a note.

### Needs you

![A permission ask on the task page](docs/images/06-needs-you.png)

Anything that needs a person lands in one inbox: permission asks (shown with what the agent wants to
do), questions a leader could not answer, plans to review, PRs that need attention. `]` jumps to the
next one; `y`/`n`/`r` answer a permission ask in place.

### CLI

![capi status and capi task tree in a terminal](docs/images/07-cli.png)

`capi help` lists every command; `capi help <noun>` one area. Every UI action is a command, which is
how Captain and the leaders work too.

### Browser version

![The browser version](docs/images/08-web.png)

`capi open` signs a browser in with a one-time link to `127.0.0.1`. It has the home screen, task
details with the terminal, Needs you, the Captain chat, a simple indented tree with each node's
diff, a read-only plan with an Approve button, and the connector settings.

## What's built

**Running work**

- Per-task git worktrees and branches; a done subtask merges into its parent's branch. If it no longer
  merges cleanly, it goes back to its worker to resolve, then gets verified again.
- A scheduler that starts ready leaves (up to `CAPTAIN_MAX_WORKERS`, default 3); leaders hand out
  work and answer their workers' questions.
- Verification: the workspace's `verify` commands run in the worktree, then a verifier agent judges
  the acceptance criteria. A mid-tree task is verified once its own subtasks are done.
- When a whole tree passes, the daemon pushes its branch and opens a **draft PR**. PRs attach to their
  tasks; CI failures, reviews and conflicts wake the task's agent, and escalate to the leader or to
  you if nobody handles them.
- **Tasks without a repository** (`--no-repo`): research, writing, ops. The tree shares one plain
  directory instead of worktrees; verification compares files instead of git state.
- Several repositories in one workspace: a top-level task picks its repo (`capi repos`).
- Run costs per task and per tree, with Captain's own cost apart (`capi run cost`, the TUI header).

**Staying alive**

- Agents outlive the UI. On restart the daemon reconciles the DB with the real processes, resumes
  Claude sessions it lost, and flags stuck runs (reaper) and orphaned worktrees.
- Captain checkpoints itself every couple of hours or when its context fills, and resumes from the
  checkpoint.
- Terminal scrollback and replay keyframes for every run; `capi run screen` and `capi run log`.
- A daily online backup of the database (`capi db backups`).

**External world**

- Polled sources (GitHub PRs today) turned into events; tasks subscribe and the daemon routes them as
  code (`capi source`, `capi watch`). External text is always treated as untrusted data.
- **Connectors**: MCP servers (Jira, Confluence, Slack, ...) that the daemon signs in to with OAuth and
  proxies for the agents, which never see a token.
- Desktop notices when something needs you (bell, OSC 9, or a macOS notification in Terminal.app).

**Not built yet** (designed in TECH_DESIGN, not in the code): the wiki, the dashboard, the shared
in-app browser, model experiments (trials), adapters other than Claude Code.

## Install

You need [Claude Code](https://docs.claude.com/en/docs/claude-code) installed and signed in:
Captain's agents are `claude` processes and use its login.

There are two ways. Use the first where `github.com` and `nodejs.org` are reachable; use the second
on a locked-down machine (a company Mac where npm goes through an internal mirror).

### From a release

```sh
curl -fsSLO https://github.com/cwan209/captain-ide/releases/latest/download/install.sh
less install.sh
sh install.sh --version v0.1.0-pre.2 --workspace ~/repos
```

- Every release so far is a prerelease, and `releases/latest` skips those, so pass `--version`
  (see [Releases](https://github.com/cwan209/captain-ide/releases)).
- `--workspace` is the folder Captain works in. Without it, the daemon starts in `/`.
- The script downloads a pinned Node from `nodejs.org` and the signed tarball from GitHub. It
  installs everything under `~/.captain` and `~/.local/bin/capi`, with no sudo.
- If `github.com` is blocked but you can copy files over: put the tarball and its `.sig` next to
  `install.sh` and run `sh install.sh --from captain-darwin-arm64.tar.gz`. It still needs `nodejs.org`.
- Run it again to upgrade or repair. `capi self-update` does the same later.

### From a checkout (locked-down machine)

Follow [Behind a corporate npm mirror](CONTRIBUTING.md#behind-a-corporate-npm-mirror) first: it
covers pnpm through the mirror, versions the mirror lacks, and node-pty's `spawn-helper`.

```sh
git clone <wherever you can reach the repo> ~/repos/captain-ide && cd ~/repos/captain-ide
pnpm install
pnpm --filter @captain/ui build:web      # the browser version the daemon serves

# `capi` on your PATH. Use a small script, not a symlink: the checkout's bin finds its sources
# relative to its own path.
mkdir -p ~/.local/bin
printf '#!/bin/sh\nexec %s/packages/cli/bin/capi "$@"\n' "$PWD" > ~/.local/bin/capi
chmod +x ~/.local/bin/capi

CAPTAIN_WORKSPACE=~/repos capi daemon install   # LaunchAgent; restarts on crash and at login
capi status
```

To upgrade, pull the new `main` and run `pnpm install` if the lockfile changed. Then run
`pnpm --filter @captain/ui build:web` and `capi daemon restart`.

## Use it

```sh
capi tui        # the main interface; ^b ? lists the keys, ^b d leaves (agents keep running)
capi open       # the browser version (--print only prints the one-time link)
capi help       # every command
```

The TUI uses a tmux-style prefix, `Ctrl+b`:

| keys            | what                                                   |
| --------------- | ------------------------------------------------------ |
| `^b 0`          | Home                                                   |
| `^b 1`–`^b 9`   | the Nth top-level task                                 |
| `^b c`          | new top-level task                                     |
| `^b C`          | talk to Captain; `^b t` switches it to a real terminal |
| `^b a` or `]`   | the next thing that needs you                          |
| `^b o` / `^b z` | tree ⇄ terminal / zoom the terminal                    |
| `^b [`          | scroll back the terminal                               |
| `^b :`          | run a `capi` command                                   |
| `^b h`          | archived tasks: view, restore, delete                  |
| `^b B`          | open this page in the browser version                  |
| `^b d`          | leave the TUI                                          |

Mouse works too: click to select, double-click to open, right-click for the node menu, wheel to
scroll.

Models: Captain runs Opus by default. Set `CAPTAIN_CAPTAIN_MODEL` (or `CAPTAIN_DEFAULT_MODEL` for every
agent) in the daemon's environment to change that; a task's own model and effort win over both.

## Connectors (Jira, Confluence, Slack, other MCP servers)

A connector is an MCP server the daemon signs in to for your agents. Agents reach it through the
daemon and never see a token. Add one on the **Connectors** page of the browser version, or with the
CLI:

```sh
capi connector add atlassian https://mcp.atlassian.com/v2/mcp
capi connector login atlassian      # prints the sign-in page; the app opens it for you
```

- **Signing in on another device:** the browser ends on a `127.0.0.1:…/oauth/callback?…` page that
  won't load. Paste that address into the box on the Connectors page, or run
  `capi connector complete '<address>'`. The link is valid for 30 minutes.
- **Tools ask by default:** only the tools you list run without asking, for example
  `capi connector set atlassian --auto-approve searchJiraIssuesUsingJql --auto-approve getJiraIssue`.
  Captain itself never waits for approval, so for Captain any other tool is refused. Restart
  Captain (or the daemon) after changing the list.
- **Servers without dynamic registration (Slack):**
  1. Create a Slack app with user scopes and the redirect URL `http://127.0.0.1:4797/oauth/callback`.
  2. Turn on its MCP access under _Agents & AI Apps_.
  3. Put its client secret in `~/.captain/secrets/connectors/slack.client-secret` (mode 600). Never
     paste it into a chat or a command line.
  4. Add the connector:
     `capi connector add slack https://mcp.slack.com/mcp --client-id <id> --scopes <scope> …`
- **If a connector shows `error`:** the message says why, for example "App is not enabled for Slack
  MCP server access".

## Upkeep

- `capi doctor` checks the install: native modules and the pty, the daemon, the LaunchAgent, PATH
  clashes, `claude`, and global hooks.
- `capi self-update` installs the newest signed release; it refuses while runs are live unless
  `--force`. `capi uninstall [--purge] --yes` removes it (`--dry-run` to preview).
- If a client says the daemon is unreachable, run `capi daemon status`. If that fails, run
  `capi daemon install` once.
- Logs are in `~/.captain/logs/`, database backups in `~/.captain/backups/`.

## License

Licensed under the [Apache License 2.0](LICENSE). See [NOTICE](NOTICE).
