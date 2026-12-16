# Real-machine smoke test

The black-box suite (`test/blackbox`) runs against the fake agent. This one does the opposite: it
installs Captain from scratch on a real Mac with real Claude Code and walks the critical user
journeys in the browser version, the way a person would. TECH_DESIGN §17.9.

Two tiers, both all-haiku by default:

- **Quick (`--cli`)**: the same journeys through `capi` only. No browser, no screenshots; the
  verifier judges each step from the command output. Run it after every fix.
- **Full (default)**: the browser version with a screenshot after every step. Run it before a merge
  and nightly.

```sh
node test/smoke/run.ts --cli           # quick tier
node test/smoke/run.ts                 # full tier: this checkout's build, installed with a throwaway key
node test/smoke/run.ts --release v0.1.0-pre.2   # the real install.sh and signed tarball of a release
node test/smoke/run.ts --video --headed         # watch it; video lands in the report directory
```

Options: `--captain-model` (default `haiku`), `--worker-model` (`haiku`), `--verifier-model`
(`haiku`), `--port` (`4891`), `--keep` (leave the install running to poke at it), `--no-verify`,
`--report-issue` (open/comment/close the `smoke-test` GitHub issue).

## What it covers

| Journey                               | Steps                                                                                                                                                         |
| ------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Install from scratch                  | build + sign tarball, `install.sh` into an empty HOME, launchd starts the daemon, `capi status`, `capi doctor`                                                |
| Open Captain                          | `capi open --print` login link → home page in Chromium                                                                                                        |
| Create a main task                    | new top-level task from the home page                                                                                                                         |
| Captain plans the task into a tree    | message in the Captain dock → Captain runs `capi task new --parent …` three times and replies; `capi task tree` shows the three children                      |
| Interact with the task tree           | parent's Subtasks section, open a child, Mark done, progress 1/3                                                                                              |
| Run a task node and talk to its agent | Run → real Claude Code in the terminal answers a sum; "Message agent" → it answers a product; Stop run → daemon confirm page → replay                         |
| Captain reports PR state (`--cli`)    | ask Captain about a real merged PR nobody follows → it runs `capi source pr` (no `gh`) and says it has no data; add a github-pr source, poll → it says merged |
| Uninstall                             | `capi uninstall --purge --yes`, launchd agent gone, Claude trust entries for the smoke worktrees removed                                                      |

After every step it takes a screenshot. When the script is done, a separate `claude -p` (Read tool
only, no user settings, hooks or MCP servers) gets each step's action, expected outcome, screenshot
and text evidence, but not the script or its own verdict, and judges every step. The run passes only
if every step passed **and** the verifier agrees on every one. `report.md` shows both columns.

## Not covered yet (gaps, not hidden)

- **Task tree view, plan review, Approve** (M3/M4): not built. "Plan" here means Captain creating
  subtasks with the CLI; there is no plan document, no tree canvas, no approval step to test.
- **Leaders and the scheduler running a tree** (M3): runs are started by hand, one node.
- **Connectors (Jira)**: OAuth needs a person in the loop for a fresh home; not automated.
- **Needs you** (permission asks) with real Claude: not in the journey.
- **Electron shell**: the browser version only; Electron is covered by the e2e job against a mock.
- **Node download in install.sh**: checkout mode reuses this machine's Node (test mode); only
  `--release` runs the real download and the real signing key.

## Isolation

Everything lives in `~/.captain-smoke` (wiped at the start of each run, reports kept in
`~/.captain-smoke/reports/<time>/`). `install.sh` runs with `HOME=~/.captain-smoke/home`, so the
real `~/.local/bin/capi` and `~/Library/LaunchAgents` are untouched; the daemon gets its own launchd
label `dev.captain.daemon.captain-smoke`, port 4891 and `CAPTAIN_GITHUB_WATCH=0`. Under launchd it
runs with the real HOME, because Claude Code's subscription login does not work with a temporary
one; agents still skip the person's user settings (`--setting-sources project,local`). The daemon
writes Claude trust for its worktrees into the real `~/.claude.json`; uninstall removes exactly those
entries again.

## Nightly

```sh
git clone https://github.com/cwan209/captain-ide ~/repos/captain-smoke
sh ~/repos/captain-smoke/test/smoke/schedule/install.sh ~/repos/captain-smoke 03:00
sh ~/repos/captain-smoke/test/smoke/schedule/install.sh --remove
```

`nightly.sh` resets that checkout to `origin/main`, installs dependencies and runs with
`--report-issue`. A failure opens (or comments on) the `smoke-test` issue and shows a macOS
notification; the next pass closes the issue.
