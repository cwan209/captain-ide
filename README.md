# Quoll

Run a dozen coding agents at once and you become their dispatcher: a dozen terminals to watch, each
with its own progress, questions and half-finished work, and most of it is noise. Quoll is there to
keep that noise away from you. You look at tasks, not at agents, and it calls you when something needs
**you**.

What reaches you is a decision: a plan to approve, a question only you can answer, a permission, a
result nobody could fully check. The rest is meant to be settled without you:

- A worker's question goes to the agent leading its task tree first, and to you only when that agent
  can't answer it.
- A merge conflict, red CI or a failed check goes back to the agent that did the work.
- Progress is a bar in the sidebar, not a message.

It is early, and some cards still come up that should not. Each of those counts as a bug.

![Home: your tasks and their progress in the sidebar, the talk with Quoll in the middle, a question that needs you on the right](docs/images/desktop-01-home.png)

Quoll is a task-first agent IDE for one person. You tell it what you want, it splits the work into a
task tree, and you review the plan. Agents then do each task in its own git worktree, and a separate
agent checks the result. A background daemon owns every agent, so closing the app never stops the work.

**Status:** a personal tool, in daily use by its author. Agents are
[Claude Code](https://docs.claude.com/en/docs/claude-code). The app is in Chinese by default; switch
it to English from the 语言 (Language) menu.

This page and its screenshots describe `main`. The latest release, v0.3.3, looks older in places and
does not have these yet: the task page's 任务树 (tree) and 结果 (result) tabs and its pull request strip,
the terminal on Home, the Markdown reader, text size, the keys marked † below, and the looser worker
limits (its workers run in the strict sandbox).

You use Quoll in two ways:

- **Quoll.app**, a native macOS desktop app (Rust, [GPUI](https://crates.io/crates/gpui)) with real
  terminals inside it. This is the main UI.
- **`quoll`**, the command line, for macOS and Linux. Every action in the app is also a command, so
  scripts and agents can drive Quoll too. Its older name `capi` goes on working, and is the only one in
  releases up to v0.3.3, so the examples below use it.

Both talk to the same daemon (`capi daemon run`). Everything is one Rust workspace under `rust/`.

## Install

You need macOS (Apple silicon or Intel) or Linux x64, `git`, and Claude Code installed and signed in.
For pull requests, also the [GitHub CLI](https://cli.github.com), signed in (`gh auth login`).

```sh
curl -fsSLO https://github.com/cwan209/captain-ide/releases/latest/download/install.sh
less install.sh && sh install.sh --workspace ~/repos
```

The installer checks the release signature, then puts everything under `~/.captain`,
`~/.local/bin` (`quoll` and `capi`) and, on macOS, `~/Applications/Quoll.app` (no sudo, no Node). `--workspace` is
the folder your repositories are in, or one repository; it must exist. Open Quoll.app; it starts the
daemon if it isn't running. Upgrade later with `capi upgrade`.

Quoll was called Captain until December 2026. Releases up to v0.3.3 still install `Captain.app`; the next
one turns it into `Quoll.app` in the same place. Folders and settings keep the old name (`~/.captain`,
`CAPTAIN_*`), and so does this repository.

On Linux there is no app, and nothing starts the daemon for you: keep
`CAPTAIN_WORKSPACE=~/repos capi daemon run` running in a terminal (or under systemd). `capi doctor`
says what is still missing.

On v0.2.0, run `capi self-update` instead: that is what `capi upgrade` was called then.

Agents start like your own Claude Code: your settings, skills, plugins and MCP servers load, and
they run in auto permission mode. Change this in settings (`⌘,`) or with `agents.userMcp`,
`agents.loadUserSettings` and `agents.permissionMode` in `~/.captain/config.json`. Quoll works
through hooks, so your own hooks run in agents too, even with `disableAllHooks` set. A worker may
use any file, host and sign-in of yours, with only Claude's auto mode checking each command: there is
no sandbox around it, and auto mode is a model's judgement, not a wall. `"agents": { "workerLimits":
"personal" }` closes your own settings and keys (shell start files, `~/.ssh`, `~/.claude`, cloud
sign-ins) until you allow it on a card, and `"sandbox"` is the strict sandbox.

## How a task goes

**1. Ask Quoll.** Type on Home, or press `⌘N` and describe the task, with or without 先做计划 (plan
first). You can paste pictures too. Quoll asks what it needs to know, then works out the title,
repository and done-when lines. When there is a plan to make, the task's leader agent drafts it. A
follow-up goes into the task tree it belongs to.

**2. Review the plan.** You get the goal, the decisions with the alternative to each, Mermaid diagrams
drawn in place, and the task table. Select any text to comment on it, or switch a decision to its
alternative. Edit the table (split, merge, move, change a subtask's model, size or done-when lines),
then approve. A checker agent reviews the split first, and its findings show up as comments.

![Plan review: the decisions with a comment under one of them, and the buttons to approve or ask for changes](docs/images/desktop-02-plan.png)

**3. Agents work.** Each task gets a real Claude Code terminal in its own worktree. Click into the
terminal to take it over, or type in the box under it (made for Chinese input). A finished run stays
readable, and you can still ask its agent questions.

![A worker's terminal after it finished, its draft PR above, the verdict, brief and done-when lines on the right](docs/images/desktop-03-terminal.png)

**4. Answer what needs you.** Permission requests, questions, plans waiting for approval and results
that could not be fully checked all land in **等你处理** (Needs you), in red. Answer them in place,
often with one click.

![A result with one criterion nobody could check: accept it, say what to change, or verify again](docs/images/desktop-04-needs-you.png)

**5. Check the result.** A verifier checks each task against its done-when lines, and done subtasks
merge into their parent. When the whole tree passes you get a draft PR, or one PR per subtask if you
asked for that. Quoll then watches it: the agent comes back for a conflict, red CI or a requested
change. Without a GitHub remote, the work lands on your default branch.

![The result tab: what was built, how to try it and what to know, with the PR above](docs/images/desktop-05-result.png)

A task page has these tabs:

- **任务树** (task tree, main tasks only): the main task and its subtasks, with state and cost.
- **工作区** (workspace): the agents' terminals, the brief and the files the task made.
- **结果** (result): what the agent says it did, and what the verifier found.
- **计划** (plan): the review page from step 2.
- **代码** (code): the diff. Comment on lines, and the task's agent gets the comments.
- **报告** (report): where the time, tokens and money went, with hints on what to make faster or cheaper.
- **评测** (eval): run a task again with other models, compare the versions, and pick one if the task
  has no work of its own yet (`capi eval`).

| Task tree                                                                  | Code: a comment on a line of the diff                                  |
| -------------------------------------------------------------------------- | ---------------------------------------------------------------------- |
| ![A main task tied to its three subtasks](docs/images/desktop-07-tree.png) | ![A comment box under a changed line](docs/images/desktop-06-diff.png) |

| Report                                                                           | Eval                                                                          |
| -------------------------------------------------------------------------------- | ----------------------------------------------------------------------------- |
| ![Time, cost, hints and a timeline per agent](docs/images/desktop-08-report.png) | ![The original work beside two other models](docs/images/desktop-09-eval.png) |

Open a task's code in your editor from its menu, page or diff, or with `capi task open <id>`
(Cursor, Windsurf, Zed, VS Code, Sublime or JetBrains; set `CAPTAIN_EDITOR` to choose).

Also built: a library (资料) with a wiki of specs and decisions that feeds later briefs, and the files
your tasks made; tasks without a repository, several repos in one workspace, an archive, crash and
restart recovery, Quoll checkpoints, daily DB backups, a shared browser for agents, and desktop
notices. Markdown files open inside the app, and Home has an ordinary terminal of your own.

**Connectors** reach Jira, Confluence, Slack and other MCP servers: the daemon signs in and proxies
them for the agents, so the agents never see a token. Quoll is also an [MCP server](docs/MCP.md)
for outside AI clients.

## Keys (desktop)

Right-click almost anything (tasks, tree boxes, cards) for its menu.

| keys        | what                                |
| ----------- | ----------------------------------- |
| `⌘0`        | home                                |
| `⌘[` / `⌘]` | back / forward                      |
| `⌥⌘↑` `⌥⌘↓` | task above / below in the sidebar † |
| `⌃Tab`      | the task viewed before this one †   |
| `⌘N`        | new top-level task                  |
| `⌘K`        | find a task by name                 |
| `⌘J`        | Quoll: chat ↔ terminal              |
| `⌘1` … `⌘9` | a task page's tabs, in order †      |
| ``⌃` ``     | your own terminal on Home †         |
| `⇧⌘R`       | report a problem                    |
| `⌘,`        | settings (theme: dark by default)   |
| `⌘+` / `⌘-` | larger / smaller text †             |
| `⌥⌘0`       | text at its normal size †           |
| `]`         | next card that needs you            |

† on `main`, not in v0.3.3 yet.

## Command line

`capi help` lists every command, and `--json` makes the output easy for scripts and agents. A few:

```sh
capi task new "Add dark mode" --repo shop
capi run start <id>                 # an agent starts on it
capi task tree
capi ask list                       # what needs you
capi task report <id> --lang en     # time, tokens and cost (in Chinese without --lang)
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

- `capi doctor` checks the install, Quoll.app included.
- `capi upgrade` moves you to the newest signed build (the app updates with it): stable releases
  and main's signed prereleases. Add `--stable` for stable releases only, `--dry-run` to check
  without installing. An install built from a main commit is only replaced by a build that holds
  that commit.
- `capi uninstall --yes` removes Quoll and its app; add `--purge` to delete its data too.
- Logs are in `~/.captain/logs/`. DB backups are in `~/.captain/backups/`.

## Older UI

`capi open` (a browser UI) still ships, but it is no longer maintained: it gets no new features and
no fixes. `capi tui`, the terminal UI, was removed. Use Quoll.app or `capi`.

## Development

Architecture: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) (in Chinese). Design history: [`docs/TECH_DESIGN.md`](docs/TECH_DESIGN.md) and the v2 plan
[`docs/proposals/V2-RUST.md`](docs/proposals/V2-RUST.md). Protocol: [`docs/PROTOCOL.md`](docs/PROTOCOL.md).
Build from source on a Mac with `sh scripts/app.sh`: it puts Quoll.app in `~/Applications` and
leaves `capi` in `rust/target/release/`. Run it again after a `git pull`, restart the daemon, then
quit and reopen the app. Don't start `rust/target/release/captain-desktop` itself: without its
bundle it has no icon and no name in the Dock. Don't point a source build at an older installed
daemon, the app needs the same protocol version. How to work in the repo: [`CONTRIBUTING.md`](CONTRIBUTING.md) and [`CLAUDE.md`](CLAUDE.md). The
`packages/` holds the protocol snapshot and the browser UI, in TypeScript.

## License

[Apache License 2.0](LICENSE). See [NOTICE](NOTICE).
