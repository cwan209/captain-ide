# Working in this repo

Architecture: `docs/ARCHITECTURE.md` (read first). `docs/TECH_DESIGN.md` is the design history that `§x.y` in
code comments points to; where they differ, the code and ARCHITECTURE.md win. UI mockups: `design/`.

## Name

The product is called **Quoll** since 12/24 (Luke), the coordinating agent too. Every text a person or an
agent reads says Quoll (`rust/scripts/product-name.sh` checks the Rust strings). What tools depend on keeps
the old name: crates, types, `captaind`, `~/.captain`, `CAPTAIN_*`, bundle ids, release files, and code
comments. Compare stored daemon text through `captain_protocol::renamed`: old cards still say Captain.

## Layout

The product is the Rust workspace under `rust/`. TypeScript, a pnpm workspace, holds what is left around it:

| path                | what                                                | may depend on                |
| ------------------- | --------------------------------------------------- | ---------------------------- |
| `packages/protocol` | the wire protocol as zod schemas, and its snapshots | zod only, no `node:` modules |
| `test/`             | black-box suite, fake agent, smoke test             | protocol                     |
| `scripts/`          | release, Mac mini checks, protocol snapshot         | protocol                     |

`dependency-cruiser` and ESLint enforce this; do not add exceptions to make a check pass.

## Rules that are checked

- Before you say you are done: `pnpm verify` (format, lint, typecheck, dependency rules, unit tests).
- Never `git commit --no-verify` or `git push --no-verify`.
- Commit messages: Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `chore:`).
- No `any`, no `!`; external data is `unknown` and parsed with zod.
- Named exports only. Relative imports end in `.ts`.
- Code, identifiers, comments and commits in English. Comments say why, not what.

## Protocol

`packages/protocol` is **frozen at v1** (`docs/PROTOCOL.md`). Additions only: bump the minor
`PROTOCOL_VERSION` and run `pnpm protocol:api`. A breaking change is a new major version in its own PR,
for Luke to approve. Never edit a snapshot in `packages/protocol/api/`.

## Quoll v2 (Rust, `rust/`)

Plan: `docs/proposals/V2-RUST.md` (approved 12/18). The TS daemon, core, adapters,
CLI and TUI it replaced were deleted 12/23 (Luke). New work goes in the Cargo workspace under `rust/`.

| crate              | may depend on                                                                                                                   |
| ------------------ | ------------------------------------------------------------------------------------------------------------------------------- |
| `captain-protocol` | serde, jsonschema, uuid (no IO)                                                                                                 |
| `captain-mux`      | external crates only; knows nothing about tasks                                                                                 |
| `captain-core`     | protocol, rusqlite                                                                                                              |
| `captain-adapters` | protocol                                                                                                                        |
| `captain-daemon`   | core, adapters, mux, protocol                                                                                                   |
| `captain-client`   | protocol                                                                                                                        |
| `captain-cli`      | client, protocol; links the daemon, never calls it from CLI code                                                                |
| `captain-web`      | gpui-kit, Apple's WebKit (macOS only); the only place besides mux with `unsafe`; knows nothing about tasks                      |
| `captain-desktop`  | client, protocol, web, mux (`Screen` only), gpui-kit; GPUI code macOS-only (`--cfg captain_desktop_linux` to build it on Linux) |

Rules that are checked (`pnpm verify:rust`, CI job `rust` on Linux, `mac-mini` on Luke's Mac):

Only the CLI and the desktop app are maintained (Luke 12/20): the Rust TUI was removed
(Luke 12/22) and so was the web UI (Luke 12/24). On a PR, GitHub runs `checks` (TS), `rust` and, for captain-desktop, its UI tests, all on Linux.
macOS runs on Luke's Mac mini, never on GitHub (Luke 12/22): a PR that touches captain-desktop, a
`target_os = "macos"` file, a Cargo manifest or the lockfile shows the status `mac-mini` as pending, and
is merged only after `node scripts/mac/check.ts <PR>` there made it green: branch protection requires it.
A LaunchAgent there (`scripts/mac/watch.ts`) checks our own open PRs by itself once their Linux checks are green.
Merge with `node scripts/merge.ts <PR>...` (several at once share one re-test): it refuses unless GitHub's `mergeable_state` is `clean`, and when Rust
code landed on main since a PR's check, however short ago, it first repeats that check on today's main, together with
the PRs other re-tests are about to land, about 4 min. If your permission checks refuse the script, that stands: do not merge another way. `clean`
counts check runs and commit statuses, and `mac-mini` is a status, so a list of check runs misses it. Screenshot baselines are the
Mac mini's render (`--bless`). Pushes to main test nothing again: the Rust black-box suite
and `rust` run on main at most once an hour when it moved, and before every release; a red run
opens an issue labelled `ci-hourly` with the newly failing tests and the PRs landed since the run before. So a PR that changes the daemon, mux or `capi` runs the
black-box files it affects locally (`CAPTAIN_BLACKBOX_REAL=1 pnpm
test:blackbox <files>`) before merging, and whoever broke main fixes it first.

- `cargo fmt`, `cargo clippy --all-targets -- -D warnings` (workspace lints: no `unwrap`/`expect`/`panic`
  outside tests, no `unsafe`, no printing from library code), `cargo test`.
- No `.rs` file over 800 lines (`rust/scripts/file-size.sh`). Files already over it are listed in
  `rust/file-size-allowlist.txt` and may not grow past their entry: split first (pure move, own PR), then
  add. Keep PRs under ~400 changed lines and one concern each.
- External data is parsed with serde and checked against the protocol snapshot (`captain_protocol::Api`),
  never trusted. Errors are `CaptainError` with the snapshot's codes.
- The protocol is the frozen TS snapshot `packages/protocol/api/<PROTOCOL_VERSION>.json` (1.19.0 adds `trial.*`, 1.20.0 `task.report`, 1.22.0 `wiki.*`/`artifact.*`, 1.23.0 trial `capUsd`/`overCap`, 1.24.0 `repo.create`, 1.25.0 `token.*`, 1.26.0 terminal `credit`, 1.27.0 run `agentStatus`, 1.28.0 status `defaultModel`, 1.29.0 ask `options`, 1.30.0 `code.dir`, 1.31.0 leader `plan.submit`, 1.32.0 trial `baseline`/`original`, 1.33.0 leader `verdict.record --task-id`, 1.34.0 report `startup`/`rewarm`/`planning`/`byRole`, 1.35.0 report run `context`, 1.37.0 `captain.recall`, 1.38.0 report `lang`, 1.39.0 `ask.decide` `scope`, 1.40.0 `task.openPr`, 1.41.0 task `prPerSubtask`, 1.42.0 `comment.review`, 1.43.0 `task.tree` `maxText`, 1.44.0 `plan.setParts`, 1.46.0 `task.update`/`task.delete` `stillShips`, 1.47.0 comment `prefix`/`suffix`, 1.48.0 `task.result`, 1.49.0 `task.prs`, 1.50.0 ask `reason`, 1.51.0 `plan.approve` `seen`, 1.52.0 `browser.press`/`browser.resize`, 1.53.0 `browser.upload` and click `dialog`, 1.54.0 plan `background`, decision `question`/`background`/`details`/`alternatives`, 1.56.0 `lesson.*`, 1.57.0 `task.mergePr`/`task.readyPr`, 1.58.0 `task.addDep` `untilMerged`, 1.59.0 run `activity`, 1.61.0 plan `opening`, 1.63.0 `captain.pr`, 1.66.0 `verdict.checks`, 1.67.0 `run.steps`, 1.68.0 `captain.readPr`, 1.69.0 `lesson.list` `givenTo`, 1.70.0 lesson `removed`, 1.71.0 ask `goesOnWith`, 1.72.0 captain.say `prList`, 1.73.0 `plan.setMockup`/`plan.mockupFile`, 1.75.0 comment `spot`, 1.76.0 `task.improve`, 1.78.0 task `verify`, 1.81.0 lesson kind `script`, 1.82.0 `agents.*`, 1.84.0 `browser.check`, 1.85.0 `browser.do`, 1.86.0 `browser.check` `sidewaysInside`, 1.88.0 `captain.mergeWhenDone`, 1.89.0 agent program `gemini`, 1.90.0 plan `browserHosts`, 1.91.0 `task.split`/`task.merge`, 1.92.0 `task.pushToPr`, 1.93.0 `task.handOn`); `captain-protocol` embeds it.
  Additions only, and through the L0 thread.
- `core` commands are synchronous.
- captain-desktop links its headless tests into one program: a new `tests/<name>.rs` is added to `tests/ui.rs`
  (`every_test_file_runs` fails until it is).
- Tests that run `git` must remove every `GIT_*` variable from the child's env (git hooks export
  `GIT_DIR`, so a pre-push test can otherwise write to the real repo). `pnpm verify:rust` and the pre-push
  hook also run cargo through `rust/scripts/clean-git-env.sh` as a second guard.
- The black-box suite is the spec: `CAPTAIN_BLACKBOX_REAL=1 pnpm test:blackbox`
  runs it against `rust/target/debug/capi` (`capi daemon run` is the daemon).
- Same commit rules as above (Conventional Commits, never `--no-verify`, English).
