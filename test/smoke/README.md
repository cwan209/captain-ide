# Real-machine smoke test

The black-box suite (`test/blackbox`) runs against the fake agent. This one does the opposite: it
installs Captain from scratch on a real Mac with real Claude Code and walks the critical user
journeys the way a person would. TECH_DESIGN §17.9.

Two sets of journeys, all-haiku by default, alone or one after the other on the same install:

- **Desktop app (`--desktop`, the default, macOS)**: the tarball with Captain.app, installed by
  install.sh into the run's HOME; checks the app's signature and build hash, then opens a driver
  build of the app (`--features driver`, debug: gpui-kit's driver refuses release builds) and drives
  its real window over the driver socket, a screenshot of the window after every step.
- **`capi` (`--cli`)**: through `capi` only, no window and no screenshots; the verifier judges each
  step from the command output. Run it after every fix.
- **Nightly**: `--desktop --cli`, both.

```sh
node test/smoke/run.ts --cli              # quick: capi only, daemon in the foreground
node test/smoke/run.ts                    # the desktop app: this checkout's build, throwaway key
node test/smoke/run.ts --desktop --cli    # both, what the nightly runs
node test/smoke/run.ts --launchd          # …with the daemon registered under launchd (one such run at a time)
node test/smoke/run.ts --impl ts --cli    # the frozen v1 (TS) build instead
node test/smoke/run.ts --release v0.2.0   # the real install.sh and signed tarball of a release
```

Options: `--impl` (`rust`, or `ts` for v1), `--launchd`, `--captain-model` (default `haiku`),
`--worker-model` (`haiku`), `--verifier-model` (`haiku`), `--root` (`~/.captain-runs`), `--keep`
(leave the install running to poke at it), `--no-verify`, `--report-issue` (send the result
to the `smoke-test` GitHub issue).

## What it covers

| Journey                               | Through | Steps                                                                                                                                       |
| ------------------------------------- | ------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| Install from scratch                  | both    | build + sign tarball, `install.sh` into an empty HOME, the daemon starts, `capi status`, `capi doctor`                                      |
| Desktop app                           | app     | Captain.app is there, signed, same build; the window opens and connects; it reconnects after a daemon restart; it starts a stopped daemon   |
| New task                              | app     | ⌘N, describe it, no plan → Captain makes the task; its page shows the worker's terminal with real Claude Code                               |
| Needs you, mark done                  | app     | a question's card is answered on Home; a task is marked done from the sidebar's right-click menu                                            |
| Captain plans the task into a tree    | capi    | `capi captain send` → Captain runs `capi task new --parent …` three times and replies; `capi task tree` shows the three; one is marked done |
| Run a task node and talk to its agent | capi    | `capi run start` → real Claude Code answers; `capi run send` → it answers again; `capi run stop`                                            |
| Captain reports PR state              | capi    | ask Captain about a merged PR nobody follows → `capi source pr`, no data; add a github-pr source, poll → it says merged                     |
| Uninstall                             | both    | `capi uninstall --purge --yes`, launchd agent gone, Claude trust entries for the smoke worktrees removed                                    |

After every step it takes a screenshot. When the script is done, a separate `claude -p` (Read tool
only, no user settings, hooks or MCP servers) gets each step's action, expected outcome, screenshot
and text evidence, but not the script or its own verdict, and judges every step. The run passes only
if every step passed **and** the verifier agrees on every one. `report.md` shows both columns.

## Not covered yet (gaps, not hidden)

- **Plan review and Approve**: "Plan" here means Captain creating subtasks with the CLI.
- **Leaders and the scheduler running a tree**: runs are started by hand, one node.
- **The browser version**: not maintained (Luke 12/20), so not checked.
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

`nightly.sh` resets that checkout to `origin/main`, installs dependencies and runs both sets of
journeys with the daemon under launchd (`--desktop --cli --launchd --report-issue`). It needs
`cargo` (rustup's `~/.cargo/bin` is on its PATH) and 23 GB free, opens the app's window for a few
minutes, and deletes its own builds at the end. It sends
its result to the workflow `nightly-smoke.yml`, which keeps one `smoke-test` issue per red streak
(the title says since when and which steps), mentions Luke in it every red night and closes it on the
next pass. If no result arrives by 07:00 Melbourne time, the workflow reports that night as red too.
