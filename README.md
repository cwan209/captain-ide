# captain-ide

Captain is a task-first agent IDE for one person. You tell Captain what you want. It splits the
work into a task tree, and you review the plan. Agents then do each task in its own git worktree.
A background daemon owns every agent, so closing the app never stops the work.

![Home: the task tree in the sidebar, Captain in the middle, what needs you and the task list on the right](docs/images/desktop-01-home.png)

**Status:** early, personal tool, in daily use by its author. Agents are
[Claude Code](https://docs.claude.com/en/docs/claude-code). The app is in Chinese by default; switch
it to English from the 语言 (Language) menu.

You use Captain in two ways:

- **Captain.app**, a native macOS desktop app (Rust, [GPUI](https://crates.io/crates/gpui)) with real
  terminals inside it. This is the main UI.
- **`capi`**, the command line, for macOS and Linux. Every action in the app is also a `capi`
  command, so scripts and agents can drive Captain too.

Both talk to the same daemon (`capi daemon run`). Everything is one Rust workspace under `rust/`.

## Install

You need Claude Code installed and signed in.

```sh
curl -fsSLO https://github.com/cwan209/captain-ide/releases/latest/download/install.sh
less install.sh && sh install.sh --workspace ~/repos
```

The installer checks the release signature, then puts everything under `~/.captain`,
`~/.local/bin/capi` and, on macOS, `~/Applications/Captain.app` (no sudo, no Node). `--workspace` is
the folder your repositories are in, or one repository; it must exist. Open Captain.app; it starts the
daemon if it isn't running. Upgrade later with `capi upgrade`.

On Linux there is no app, and nothing starts the daemon for you: keep
`CAPTAIN_WORKSPACE=~/repos capi daemon run` running in a terminal (or under systemd). `capi doctor`
says what is still missing.

Since v0.3.0 the macOS release includes Captain.app. On v0.2.0 (CLI and daemon only), run
`capi self-update` to get it; that is what `capi upgrade` was called then.

Agents start like your own Claude Code: your settings, skills, plugins and MCP servers load, and
they run in auto permission mode. Change this in settings (`⌘,`) or with `agents.userMcp`,
`agents.loadUserSettings` and `agents.permissionMode` in `~/.captain/config.json`. A worker may
use any file and any host its task calls for, with auto mode checking each command; only your own
settings and keys (shell start files, `~/.ssh`, `~/.claude`, cloud sign-ins) stay closed until you
allow it on a card. `"agents": { "workerLimits": "sandbox" }` brings the strict sandbox back, and
`"auto"` removes the rest.

## How a task goes

**1. Ask Captain.** Type in the Captain panel, or press `⌘N` and describe the task, with or
without 先做计划 (plan first). Captain works out the title, repository and done-when lines, and drafts
a task tree when there is a plan to make.

**2. Review the plan.** You get the generated `PLAN.md`, with Mermaid diagrams drawn in place, next
to the tree. Select any text to comment on it. Edit the task table (split, merge, move, change a
subtask's model, size or done-when lines), then approve. A checker agent reviews the plan first,
and its findings show up inline.

![Plan review: the plan text, with the plan check's comments and yours beside it, Captain's replies under them](docs/images/desktop-02-plan.png)

**3. Agents work.** Each task gets a real Claude Code terminal in its own worktree. Click into the
terminal to take it over, or type in the box under it (made for Chinese input).

![A worker's live terminal, with the task's brief and done-when lines on the right](docs/images/desktop-03-terminal.png)

**4. Answer what needs you.** Permission requests, questions and plans waiting for approval all
land in **等你处理** (Needs you), in red. Answer them in place, often with one click.

![A worker's question in Needs you, with suggested answers as buttons](docs/images/desktop-04-needs-you.png)

**5. Check the result.** A verifier checks each task against its acceptance criteria. Done
subtasks merge into their parent. When a tree with a GitHub remote passes, you get a draft PR.

| Code: the task's diff                                             | Tree: the whole task tree as boxes                    |
| ----------------------------------------------------------------- | ----------------------------------------------------- |
| ![Split diff of a finished task](docs/images/desktop-05-diff.png) | ![Task tree diagram](docs/images/desktop-06-tree.png) |

A task page has five tabs: 工作 (work: tree and terminals), 计划 (plan), 代码 (code), 报告
(report: time, tokens and cost per step) and 评测 (evals: rerun a task with other models, compare them with the original work and pick
the best; `capi eval`).

![Report: where the time and money went](docs/images/desktop-07-report.png)

Open a task's code in your editor from its menu, page or diff, or with `capi task open <id>`
(Cursor, Windsurf, Zed, VS Code, Sublime or JetBrains; set `CAPTAIN_EDITOR` to choose).

Also built: a wiki of specs and decisions that feeds later briefs, Artifacts, tasks without a
repository, several repos in one workspace, an archive, crash and restart recovery, Captain
checkpoints, daily DB backups, GitHub PR watching, a shared browser for agents, and desktop
notices. **Connectors** reach Jira, Confluence, Slack and other MCP servers: the daemon signs in and
proxies them for the agents, so the agents never see a token. Captain is also an
[MCP server](docs/MCP.md) for outside AI clients.

## Keys (desktop)

Right-click almost anything (tasks, tree boxes, cards) for its menu.

| keys        | what                              |
| ----------- | --------------------------------- |
| `⌘0`        | home                              |
| `⌘[` / `⌘]` | back / forward                    |
| `⌥⌘↑` `⌥⌘↓` | task above / below in the sidebar |
| `⌃Tab`      | the task viewed before this one   |
| `⌘N`        | new top-level task                |
| `⌘K`        | find a task by name               |
| `⌘J`        | Captain: chat ↔ terminal          |
| `⌘1` … `⌘9` | a task page's tabs, in order      |
| `⌘,`        | settings (theme: dark by default) |
| `⌘+` / `⌘-` | larger / smaller text             |
| `⌥⌘0`       | text at its normal size           |
| `]`         | next card that needs you          |

## Command line

`capi help` lists every command, and `--json` makes the output easy for scripts and agents. A few:

```sh
capi task new "Add dark mode" --repo shop
capi run start <id>                 # an agent starts on it
capi task list
capi ask list                       # what needs you
capi task report <id>               # time, tokens and cost
```

### Connectors

```sh
capi connector add atlassian https://mcp.atlassian.com/v2/mcp
capi connector login atlassian
capi connector set atlassian --auto-approve searchJiraIssuesUsingJql --auto-approve getJiraIssue
```

Only the tools you list run without asking. You can also add connectors on the app's 连接器 page.
Signed in on another device? Paste the `127.0.0.1/oauth/callback?…` address into that page, or run
`capi connector complete '<address>'`.

Slack has no dynamic client registration, so it needs a Slack app of your own:

1. Give the app user scopes and the redirect URL `http://127.0.0.1:4797/oauth/callback`.
2. Turn on MCP access under _Agents & AI Apps_.
3. Save the client secret to `~/.captain/secrets/connectors/slack.client-secret` (mode 600).
4. Add the connector with `capi connector add slack https://mcp.slack.com/mcp --client-id <id> --scopes <scope> …`.

### Upkeep

- `capi doctor` checks the install, Captain.app included.
- `capi upgrade` moves you to the newest signed build (the app updates with it): stable releases
  and main's signed prereleases. Add `--stable` for stable releases only, `--dry-run` to check
  without installing. An install built from a main commit is only replaced by a build that holds
  that commit.
- `capi uninstall --yes` removes Captain and its app; add `--purge` to delete its data too.
- Logs are in `~/.captain/logs/`. DB backups are in `~/.captain/backups/`.

## Older UI

`capi open` (a browser UI) still ships, but it is no longer maintained: it gets no new features and
no fixes. `capi tui`, the terminal UI, was removed. Use Captain.app or `capi`.

## Development

Architecture: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md). Design history: [`docs/TECH_DESIGN.md`](docs/TECH_DESIGN.md) and the v2 plan
[`docs/proposals/V2-RUST.md`](docs/proposals/V2-RUST.md). Protocol: [`docs/PROTOCOL.md`](docs/PROTOCOL.md).
Build from source on a Mac with
`cd rust && cargo build --release -p captain-cli -p captain-desktop`; don't point a source build
at an older installed daemon, the app needs the same protocol version. How to work in the repo: [`CONTRIBUTING.md`](CONTRIBUTING.md) and [`CLAUDE.md`](CLAUDE.md). The
`packages/` holds the protocol snapshot and the browser UI, in TypeScript.

## License

[Apache License 2.0](LICENSE). See [NOTICE](NOTICE).
