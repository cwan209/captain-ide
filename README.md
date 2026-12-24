# Quoll

Run a dozen coding agents and you become their dispatcher. Quoll does that job for you: you look at
tasks, not at agents, and it calls you only when something needs **you**.

You say what you want. Quoll splits it into a task tree and you approve the plan. Agents do each task in
its own git worktree, a separate agent checks the result, and you get a draft PR.

![Home: tasks on the left, the talk with Quoll in the middle, what needs you on the right](docs/images/desktop-01-home.png)

A personal tool, early, and in daily use by its author. Agents are
[Claude Code](https://docs.claude.com/en/docs/claude-code).

- **Quoll.app**: the native macOS app, with real terminals inside. English by default; 中文 is in the
  Language menu.
- **`capi`**: the command line, for macOS and Linux. It does everything the app does. After v0.3.3 it is
  also called `quoll`.

A background daemon owns the agents, so closing the app never stops the work.

## Install

You need macOS or Linux x64, `git`, Claude Code (signed in) and, for pull requests, the
[GitHub CLI](https://cli.github.com) (signed in).

```sh
curl -fsSLO https://github.com/cwan209/captain-ide/releases/latest/download/install.sh
less install.sh && sh install.sh --workspace ~/repos   # the folder your repositories are in
```

It checks the release signature and needs no sudo. Then open the app. On Linux there is no app: keep
`CAPTAIN_WORKSPACE=~/repos capi daemon run` running.

This page describes `main`. The latest release, v0.3.3, is older: it installs as `Captain.app`, opens in
Chinese, and runs workers in a strict sandbox. Quoll was called Captain until December 2026, and folders
and settings keep that name (`~/.captain`, `CAPTAIN_*`).

> **Agents have your access.** They load your Claude Code settings, and Claude's auto mode is all that
> checks their commands: it is a model's judgement, not a wall. To close your keys and personal settings
> to workers, put `"agents": { "workerLimits": "personal" }` in `~/.captain/config.json`; `"sandbox"` is
> the strict sandbox.

## How a task goes

**1. Ask.** Type on Home, or press `⌘N`.

**2. Review the plan.** Select any words to comment, switch a decision to its alternative, edit the
tasks, then approve.

![A plan waiting for approval: the goal, the order of the tasks, and comments on the right](docs/images/desktop-02-plan.png)

**3. Agents work.** Follow the tree, or open a task and take over its terminal.

![The task tree: one task done, one being worked on, one that needs an answer](docs/images/desktop-03-tree.png)

**4. Answer what needs you.** Questions, permissions and plans land in **Needs you**. Conflicts, red CI
and failed checks go back to the agent instead.

**5. Check the result.** Read what was built and comment on lines of the diff; the agent gets your
comments. Without a GitHub remote, the work lands on your default branch.

![The result: what was built and what the check found](docs/images/desktop-04-result.png)

![The code tab: the diff of a task](docs/images/desktop-05-code.png)

Each task also has a **Report** (time, tokens, cost) and an **Eval** (run it again with other models and
compare).

## Keys

| keys        | what                     |
| ----------- | ------------------------ |
| `⌘N`        | new task                 |
| `⌘K`        | find a task              |
| `⌘0`        | home                     |
| `⌘1` … `⌘9` | a task's tabs            |
| `⌘J`        | Quoll: chat ↔ terminal   |
| `]`         | next card that needs you |
| `⌘,`        | settings                 |

Right-click almost anything for its menu.

## Command line

```sh
capi task new "Add dark mode" --repo shop
capi run start <id>          # an agent starts on it
capi ask list                # what needs you
capi task report <id>        # time, tokens and cost (--lang zh for Chinese)
capi doctor                  # check the install
capi upgrade                 # newest signed build (--stable for releases only)
capi uninstall --yes         # --purge deletes its data too
```

`capi help` lists the rest; `--json` is for scripts.

## Connectors

Jira, Confluence, Slack and other MCP servers. The daemon signs in, so agents never see a token.

```sh
capi connector add atlassian https://mcp.atlassian.com/v2/mcp
capi connector login atlassian
capi connector set atlassian --auto-approve getJiraIssue   # runs without asking
```

Slack needs an app of your own, with MCP access on, the redirect URL
`http://127.0.0.1:4797/oauth/callback`, and its client secret in
`~/.captain/secrets/connectors/slack.client-secret` (mode 600):

```sh
capi connector add slack https://mcp.slack.com/mcp --client-id <id> --scopes <scope> …
```

Quoll is also an [MCP server](docs/MCP.md) for other AI clients.

## Development

`sh scripts/app.sh` builds the app from source on a Mac. Read [`CONTRIBUTING.md`](CONTRIBUTING.md) and
[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) (in Chinese) first.

## License

[Apache License 2.0](LICENSE). See [NOTICE](NOTICE).
