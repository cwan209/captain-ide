# Real-machine smoke test

The black-box suite (`test/blackbox`) runs against the fake agent. This one does the opposite: it
installs Captain from scratch on a real Mac with real Claude Code and walks the critical user
journeys in `capi tui`, the main interface, the way a person would, then checks the browser version
lightly. TECH_DESIGN §9.5, §17.9.

Three tiers, all-haiku by default:

- **Quick (`--cli`)**: the same journeys through `capi` only. No TUI, no browser, no screenshots;
  the verifier judges each step from the command output. Run it after every fix.
- **Full (default)**: `capi tui` in a real pseudo-terminal (keys and SGR mouse bytes as a terminal
  sends them), a screenshot of the terminal after every step, then a light check of the browser
  version. Run it before a merge and nightly.
- **Desktop (`--desktop`, macOS)**: the tarball with Captain.app, installed by install.sh into the
  run's HOME; checks the app's signature and build hash, then opens a driver build of the app
  (`--features driver`, debug: gpui-kit's driver refuses release builds) and drives its real window
  over the driver socket, a screenshot of the window after every step (`test/smoke/journey-desktop.ts`).
  Steps whose desktop page has not landed yet are reported as skipped.

The TUI screenshots are the headless xterm's screen (colours included) drawn into a page: the pty and
the screen are real, the pixels are redrawn, because an unattended nightly run can't record a
Terminal.app window without a person granting Screen Recording.

```sh
node test/smoke/run.ts --cli           # quick tier, v2 (Rust) build, daemon in the foreground
node test/smoke/run.ts                 # full tier: this checkout's build, installed with a throwaway key
node test/smoke/run.ts --desktop       # desktop tier: Captain.app + its window through the driver
node test/smoke/run.ts --launchd       # …with the daemon registered under launchd (one such run at a time)
node test/smoke/run.ts --impl ts       # the frozen v1 (TS) build instead
node test/smoke/run.ts --release v0.2.0   # the real install.sh and signed tarball of a release
node test/smoke/run.ts --video --headed   # watch it; video lands in the report directory
```

Options: `--impl` (`rust`, or `ts` for v1), `--launchd`, `--captain-model` (default `haiku`),
`--worker-model` (`haiku`), `--verifier-model` (`haiku`), `--root` (`~/.captain-runs`), `--keep`
(leave the install running to poke at it), `--no-verify`, `--report-issue` (open/comment/close the
`smoke-test` GitHub issue).

## What it covers

| Journey                               | Steps                                                                                                                                        |
| ------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- |
| Install from scratch                  | build + sign tarball, `install.sh` into an empty HOME, launchd starts the daemon, `capi status`, `capi doctor`                               |
| Open Captain                          | `capi tui` home screen (empty); at the end `^b d` leaves it and the daemon keeps running                                                     |
| Create a main task                    | `^b c`, type the title, Enter: a draft plan (📝)                                                                                             |
| Captain plans the task into a tree    | `^b C`, message in the chat box → Captain runs `capi task new --parent …` three times and replies; `capi task tree` shows the three children |
| Interact with the task tree           | `^b 1` task page: tree with three subtasks, 0/3; mark one done → 1/3; `y` (twice without a review card) approves the plan                    |
| Run a task node and talk to its agent | click "Say hello", its run starts → real Claude Code answers in the terminal pane; type into the pane → it answers again; stop the run       |
| Web version (light check)             | one-time link → the task is listed; answer a Needs-you question in the browser                                                               |
| Captain reports PR state (`--cli`)    | ask Captain about a merged PR nobody follows → `capi source pr`, no data; add a github-pr source, poll → it says merged                      |
| Uninstall                             | `capi uninstall --purge --yes`, launchd agent gone, Claude trust entries for the smoke worktrees removed                                     |

Starting/stopping a run and marking done go through the TUI's own `^b :` command line until the TUI
has keys for them (#124); then those steps switch to the keys.

After every step it takes a screenshot. When the script is done, a separate `claude -p` (Read tool
only, no user settings, hooks or MCP servers) gets each step's action, expected outcome, screenshot
and text evidence, but not the script or its own verdict, and judges every step. The run passes only
if every step passed **and** the verifier agrees on every one. `report.md` shows both columns.

## Not covered yet (gaps, not hidden)

- **Plan review and Approve** (M4, #125): "Plan" here means Captain creating subtasks with the CLI;
  there is no approval step to test yet.
- **Leaders and the scheduler running a tree** (M3): runs are started by hand, one node.
- **Connectors (Jira)**: OAuth needs a person in the loop for a fresh home; not automated.
- **Needs you** (permission asks) with real Claude: not in the journey.
- **Node download in install.sh**: checkout mode reuses this machine's Node (test mode); only
  `--release` runs the real download and the real signing key.

## Isolation and parallel runs

Each run takes one of six slots (docs/proposals/V2-RUST.md §13, `test/runs/`): it waits when six
runs (smoke or any other acceptance script using `test/runs/cli.ts`) already hold one. Its id names
everything it touches: `CAPTAIN_HOME=~/.captain-runs/<id>`, its own HOME, workspace and build in
`~/.captain-runs/<id>.x/`, a web port from 4900 up (two per run: shell and confirm page), worktrees
and run sockets inside its Captain home, reports in `~/.captain-runs/reports/<id>/` (kept, with the
daemon's log). `install.sh` runs with the run's HOME, so the real `~/.local/bin/capi` and
`~/Library/LaunchAgents` are untouched.

The daemon runs in the foreground (`capi daemon run`; v1: its `captaind.mjs`) in its own process
group, and the run kills it at the end. It keeps the real HOME, because Claude Code's subscription
login does not work with a temporary one; agents still skip the person's user settings
(`--setting-sources project,local`). With `--launchd`, install.sh registers it instead, under the
label `dev.captain.daemon.<id>`, and the run takes the `launchd` lock so only one such run is
registered at a time. The daemon writes Claude trust for its worktrees into the real
`~/.claude.json`; the run removes exactly the entries under its own directories again,
and its agents' transcripts from `~/.claude/projects` (the Claude desktop app lists those).

A run killed hard leaves its slot to the next one (a lock whose process is gone is stale) and its
directories to `node test/runs/cli.ts gc`, which every smoke run calls first.

## Nightly

```sh
git clone https://github.com/cwan209/captain-ide ~/repos/captain-smoke
sh ~/repos/captain-smoke/test/smoke/schedule/install.sh ~/repos/captain-smoke 03:00
sh ~/repos/captain-smoke/test/smoke/schedule/install.sh --remove
```

`nightly.sh` resets that checkout to `origin/main`, installs dependencies and runs the full tier
of the v2 (Rust) build with the daemon under launchd (`--impl rust --launchd --report-issue`). It
needs `cargo` (rustup's `~/.cargo/bin` is on its PATH). The frozen v1 (TS) build is not run nightly;
run `--impl ts` by hand after a v1 fix. A failure opens (or comments on) the `smoke-test` issue and shows a macOS
notification; the next pass closes the issue.
