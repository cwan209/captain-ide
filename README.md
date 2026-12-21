# captain-ide

Captain is a task-first agent IDE for one person. You tell Captain what you want. It splits the
work into a task tree, and you review the plan. Agents then do each task in its own git worktree.
A background daemon owns every agent, so closing the app never stops the work.

![Home: tasks on the left, what needs you in the middle, Captain on the right](docs/images/desktop-01-home.png)

**Status:** early, personal tool, in daily use by its author. Agents are
[Claude Code](https://docs.claude.com/en/docs/claude-code). The UI text is Chinese for now.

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
`~/.local/bin/capi` and, on macOS, `~/Applications/Captain.app` (no sudo, no Node). Open
Captain.app; it starts the daemon if it isn't running. Upgrade later with `capi upgrade`.

> **The desktop app is not in a published release yet.** The latest release (v0.2.0) installs the
> CLI and daemon only. Until the next release, build both from source on a Mac:
>
> ```sh
> cd rust && cargo build --release -p captain-cli -p captain-desktop
> target/release/captain-desktop   # starts target/release/capi as the daemon if none is running
> ```
>
> Don't point a source build at an older installed daemon: the app needs the same protocol version.

## How a task goes

**1. Ask Captain.** Type in the Captain panel, or press `⌘N` for a new task. Choose 直接跑 (just
run it) or 先做计划 (plan first). For anything non-trivial, Captain drafts a task tree.

**2. Review the plan.** You get the generated `PLAN.md` next to the tree. Select any text to comment
on it, change a subtask's model or size, then approve. A checker agent reviews the plan first,
and its findings show up inline.

![Plan review: a comment on the plan text, and the task tree](docs/images/desktop-02-plan.png)

**3. Agents work.** Each task gets a real Claude Code terminal in its own worktree. Click into the
terminal to take it over, or type in the box under it (made for Chinese input).

![A worker's live terminal under the task tree](docs/images/desktop-03-terminal.png)

**4. Answer what needs you.** Permission requests, questions and plans waiting for approval all
land in **等你处理** (Needs you), in red. Answer them in place.

![A worker's question in Needs you, answered in place](docs/images/desktop-04-needs-you.png)

**5. Check the result.** A verifier checks each task against its acceptance criteria. Done
subtasks merge into their parent. When a tree with a GitHub remote passes, you get a draft PR.

| Code: the task's diff                                             | Tree: the whole task tree as boxes                    |
| ----------------------------------------------------------------- | ----------------------------------------------------- |
| ![Split diff of a finished task](docs/images/desktop-05-diff.png) | ![Task tree diagram](docs/images/desktop-06-tree.png) |

A task page has five tabs: 工作 (work: tree and terminals), 计划 (plan), 代码 (code), 报告
(report: time, tokens and cost per step) and 评测 (evals: rerun a task with other models, compare them with the original work and pick
the best; `capi eval`).

![Report: where the time and money went](docs/images/desktop-07-report.png)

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
| `⌘N`        | new top-level task                |
| `⌘K`        | find a task by name               |
| `⌘,`        | settings (theme: dark by default) |
| `]`         | next card that needs you          |

## Command line

`capi help` lists every command, and `--json` makes the output easy for scripts and agents. A few:

```sh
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
- `capi upgrade` moves you to the newest signed release (the app updates with it). An install built
  from a main commit is only replaced by a release that holds that commit.
- `capi uninstall --yes` removes Captain and its app; add `--purge` to delete its data too.
- Logs are in `~/.captain/logs/`. DB backups are in `~/.captain/backups/`.

## Older UIs

`capi tui` (a terminal UI) and `capi open` (a browser UI) still ship, but they are no longer
maintained: they get no new features and no fixes. Use Captain.app or `capi`.

## Development

Design: [`docs/TECH_DESIGN.md`](docs/TECH_DESIGN.md) and the v2 plan
[`docs/proposals/V2-RUST.md`](docs/proposals/V2-RUST.md). Protocol: [`docs/PROTOCOL.md`](docs/PROTOCOL.md).
How to work in the repo: [`CONTRIBUTING.md`](CONTRIBUTING.md) and [`CLAUDE.md`](CLAUDE.md). The
TypeScript packages under `packages/` are the frozen v1 and hold the protocol snapshot.

## License

[Apache License 2.0](LICENSE). See [NOTICE](NOTICE).
