# captain-ide

Captain is a task-first agent IDE for one person, in the terminal. You tell Captain what you want.
It splits the work into a task tree, and you review the plan. Agents then do each task in its own
git worktree. A daemon owns every agent, so closing the window never stops the work.

![Home: your tasks on the left, Captain on the right](docs/images/01-home.png)

**Status:** early, personal tool. One Rust binary (`capi`) for macOS and Linux. Agents are
[Claude Code](https://docs.claude.com/en/docs/claude-code). The UI text is Chinese for now.

## Install

You need Claude Code installed and signed in.

```sh
curl -fsSLO https://github.com/cwan209/captain-ide/releases/latest/download/install.sh
less install.sh && sh install.sh --workspace ~/repos
capi tui
```

The installer checks the release signature, then puts everything under `~/.captain` and
`~/.local/bin/capi` (no sudo, no Node). Upgrade later with `capi self-update`.

## How a task goes

**1. Ask Captain.** It sizes the work, and for anything non-trivial it drafts a tree for you to review.

**2. Review the plan.** You get the generated `PLAN.md` and the tree side by side. Comment on any
line (`c`), edit the tree, then approve it (`y y`). A checker agent also reviews the plan first,
and its findings show up inline.

![Plan review with a comment and the checker's findings](docs/images/02-plan-review.png)

**3. Agents work.** Each task gets a real Claude Code terminal in its own worktree. Press Enter
to take it over.

![A worker's live terminal under the task tree](docs/images/04-agent-terminal.png)

**4. Answer what needs you.** Permission requests, questions and plans all land in **Needs you**.
Answer them in place.

![A permission request, answered with y y](docs/images/03-needs-you.png)

**5. Check the result.** A verifier checks each task against its acceptance criteria. Done
subtasks merge into their parent. When a tree with a GitHub remote passes, you get a draft PR.

| Code: the tree's diff                                 | Report: time, tokens, cost                         |
| ----------------------------------------------------- | -------------------------------------------------- |
| ![Diff of the finished tree](docs/images/05-diff.png) | ![Time and cost report](docs/images/06-report.png) |

## More

| Trials: rerun a task with other models and compare      | Wiki: specs and decisions that feed later briefs      |
| ------------------------------------------------------- | ----------------------------------------------------- |
| ![Trial comparing two models](docs/images/07-trial.png) | ![A wiki page Captain wrote](docs/images/08-wiki.png) |

**Browser version** (`capi open`): the same tasks, Captain chat, Needs you, plan approval, wiki
and connector settings.

| Home                                         | Task page                                         |
| -------------------------------------------- | ------------------------------------------------- |
| ![Browser home](docs/images/09-web-home.png) | ![Browser task page](docs/images/10-web-task.png) |

Also built: tasks without a repository (`--no-repo`), several repos in one workspace, crash and
restart recovery, Captain checkpoints, daily DB backups, GitHub PR watching, a shared browser
for agents (`capi browser`), and desktop notices.
There are also **connectors**: Jira, Confluence, Slack and other MCP servers. The daemon signs in
to them and proxies them for the agents, so the agents never see a token.

## Keys

`Ctrl+b` is the prefix, as in tmux. Mouse works too.

| keys              | what                                 |
| ----------------- | ------------------------------------ |
| `^b ←` / `^b →`   | task list ⇄ Captain                  |
| `^b 0`–`^b 9`     | home, then one tab per open task     |
| `1`–`5` on a task | tree · plan · code · report · trials |
| `^b a` or `]`     | next thing that needs you            |
| `^b c`            | new top-level task                   |
| `^b w`            | wiki                                 |
| `^b k`            | connectors                           |
| `^b B`            | this page in the browser             |
| `^b z`            | zoom the pane                        |
| `^b d`            | leave (the agents keep running)      |

Every action is also a command: `capi help` lists them all, and `--json` makes the output
easy for scripts and agents.

## Connectors

```sh
capi connector add atlassian https://mcp.atlassian.com/v2/mcp
capi connector login atlassian
capi connector set atlassian --auto-approve searchJiraIssuesUsingJql --auto-approve getJiraIssue
```

Only the tools you list run without asking. You can also add connectors from the browser
version's Connectors page. Signed in on another device? Paste the `127.0.0.1/oauth/callback?…`
address into that page, or run `capi connector complete '<address>'`.

Slack has no dynamic client registration, so it needs a Slack app of your own:

1. Give the app user scopes and the redirect URL `http://127.0.0.1:4797/oauth/callback`.
2. Turn on MCP access under _Agents & AI Apps_.
3. Save the client secret to `~/.captain/secrets/connectors/slack.client-secret` (mode 600).
4. Add the connector with `capi connector add slack https://mcp.slack.com/mcp --client-id <id> --scopes <scope> …`.

## Upkeep

- `capi doctor` checks the install.
- `capi self-update` moves you to the newest signed release.
- `capi uninstall --yes` removes Captain; add `--purge` to delete its data too.
- Logs are in `~/.captain/logs/`. DB backups are in `~/.captain/backups/`.

Design: [`docs/TECH_DESIGN.md`](docs/TECH_DESIGN.md). Development: [`CONTRIBUTING.md`](CONTRIBUTING.md).

## License

[Apache License 2.0](LICENSE). See [NOTICE](NOTICE).
