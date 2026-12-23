# Working in this repo

Design: `docs/TECH_DESIGN.md` (architecture, data model, protocol). UI mockups: `design/`.

## Layout

pnpm workspace, seven packages under `packages/`. Dependencies point one way only (TECH_DESIGN §4.1):

| package    | may depend on                |
| ---------- | ---------------------------- |
| `protocol` | zod only, no `node:` modules |
| `core`     | protocol, better-sqlite3     |
| `adapters` | protocol                     |
| `daemon`   | core, adapters, protocol     |
| `cli`      | protocol                     |
| `tui`      | protocol, cli (pure JS)      |
| `ui`       | protocol (never node)        |

`dependency-cruiser` and ESLint enforce this; do not add exceptions to make a check pass.

## Rules that are checked

- Before you say you are done: `pnpm verify` (format, lint, typecheck, dependency rules, unit tests).
- Never `git commit --no-verify` or `git push --no-verify`.
- Commit messages: Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `chore:`).
- No `any`, no `!`; external data is `unknown` and parsed with zod.
- Named exports only. Relative imports end in `.ts`.
- `core/**/commands.ts` is synchronous: no `await`.
- Code, identifiers, comments and commits in English. Comments say why, not what.

## Protocol

`packages/protocol` is **frozen at v1** (`docs/PROTOCOL.md`). Additions only: bump the minor
`PROTOCOL_VERSION` and run `pnpm protocol:api`. A breaking change is a new major version in its own PR,
for Luke to approve. Never edit a snapshot in `packages/protocol/api/`.

## Captain v2 (Rust, `rust/`)

Plan: `docs/proposals/V2-RUST.md` (approved 12/18). The TS packages above are frozen: do not change them
(bug fixes only if Luke asks). New work goes in the Cargo workspace under `rust/`.

| crate              | may depend on                                                                                                              |
| ------------------ | -------------------------------------------------------------------------------------------------------------------------- |
| `captain-protocol` | serde, jsonschema, uuid (no IO)                                                                                            |
| `captain-mux`      | external crates only; knows nothing about tasks                                                                            |
| `captain-core`     | protocol, rusqlite                                                                                                         |
| `captain-adapters` | protocol                                                                                                                   |
| `captain-daemon`   | core, adapters, mux, protocol                                                                                              |
| `captain-client`   | protocol                                                                                                                   |
| `captain-cli`      | client, protocol; links the daemon, never calls it from CLI code                                                           |
| `captain-desktop`  | client, protocol, mux (`Screen` only), gpui-kit; GPUI code macOS-only (`--cfg captain_desktop_linux` to build it on Linux) |

Rules that are checked (`pnpm verify:rust`, CI job `rust` on Linux, `mac-mini` on Luke's Mac):

Only the CLI and the desktop app are maintained (Luke 12/20): the web UI and the TS daemon get no end-to-end CI,
and the Rust TUI was removed (Luke 12/22). On a PR, GitHub runs `checks` (TS), `rust` and, for captain-desktop, its UI tests, all on Linux.
macOS runs on Luke's Mac mini, never on GitHub (Luke 12/22): a PR that touches captain-desktop, a
`target_os = "macos"` file, a Cargo manifest or the lockfile shows the status `mac-mini` as pending, and
is merged only after `node scripts/mac/check.ts <PR>` there made it green: branch protection requires it.
A LaunchAgent there (`scripts/mac/watch.ts`) checks our own open PRs by itself once their Linux checks are green.
Before a merge, `gh api repos/cwan209/captain-ide/pulls/<PR> --jq .mergeable_state` must say `clean`: it
counts check runs and commit statuses, and `mac-mini` is a status, so a list of check runs misses it. Screenshot baselines are the
Mac mini's render (`--bless`). Pushes to main test nothing again: the Rust black-box suite
and `rust` run on main at most once an hour when it moved, and before every release; a red run
opens an issue labelled `ci-hourly` with the commit range. So a PR that changes the daemon, mux or `capi` runs the
black-box files it affects locally (`CAPTAIN_BLACKBOX_IMPL=rust CAPTAIN_BLACKBOX_REAL=1 pnpm
test:blackbox <files>`) before merging, and whoever broke main fixes it first.

- `cargo fmt`, `cargo clippy --all-targets -- -D warnings` (workspace lints: no `unwrap`/`expect`/`panic`
  outside tests, no `unsafe`, no printing from library code), `cargo test`.
- No `.rs` file over 800 lines (`rust/scripts/file-size.sh`). Files already over it are listed in
  `rust/file-size-allowlist.txt` and may not grow past their entry: split first (pure move, own PR), then
  add. Keep PRs under ~400 changed lines and one concern each.
- External data is parsed with serde and checked against the protocol snapshot (`captain_protocol::Api`),
  never trusted. Errors are `CaptainError` with the snapshot's codes.
- The protocol is the frozen TS snapshot `packages/protocol/api/<PROTOCOL_VERSION>.json` (1.19.0 adds `trial.*`, 1.20.0 `task.report`, 1.22.0 `wiki.*`/`artifact.*`, 1.23.0 trial `capUsd`/`overCap`, 1.24.0 `repo.create`, 1.25.0 `token.*`, 1.26.0 terminal `credit`, 1.27.0 run `agentStatus`, 1.28.0 status `defaultModel`, 1.29.0 ask `options`, 1.30.0 `code.dir`, 1.31.0 leader `plan.submit`, 1.32.0 trial `baseline`/`original`, 1.33.0 leader `verdict.record --task-id`, 1.34.0 report `startup`/`rewarm`/`planning`/`byRole`, 1.35.0 report run `context`, 1.37.0 `captain.recall`, 1.38.0 report `lang`, 1.39.0 `ask.decide` `scope`, 1.40.0 `task.openPr`, 1.41.0 task `prPerSubtask`, 1.42.0 `comment.review`, 1.43.0 `task.tree` `maxText`, 1.44.0 `plan.setParts`, 1.46.0 `task.update`/`task.delete` `stillShips`, 1.47.0 comment `prefix`/`suffix`, 1.48.0 `task.result`, 1.49.0 `task.prs`); `captain-protocol` embeds it.
  Additions only, and through the L0 thread.
- `core` commands stay synchronous, as in TS.
- captain-desktop links its headless tests into one program: a new `tests/<name>.rs` is added to `tests/ui.rs`
  (`every_test_file_runs` fails until it is).
- Tests that run `git` must remove every `GIT_*` variable from the child's env (git hooks export
  `GIT_DIR`, so a pre-push test can otherwise write to the real repo). `pnpm verify:rust` and the pre-push
  hook also run cargo through `rust/scripts/clean-git-env.sh` as a second guard.
- The black-box suite is the spec: `CAPTAIN_BLACKBOX_IMPL=rust CAPTAIN_BLACKBOX_REAL=1 pnpm test:blackbox`
  runs it against `rust/target/debug/capi` (`capi daemon run` is the daemon).
- Before porting a TS domain, read its fix history (git log, project notes) and add black-box cases for
  what it fixed.
- Same commit rules as above (Conventional Commits, never `--no-verify`, English).
