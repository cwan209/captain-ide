# Black-box tests

`pnpm test:blackbox`. Tests drive Captain only through `capi` (and, when needed, the socket) and
assert only on what is visible from outside (docs/TECH_DESIGN.md §17.2). dependency-cruiser keeps
`test/**` off every package but `protocol`.

```ts
const w = await world({ agents: { worker: 'complete-task' } });
const { task } = await w.capJson`task new ${'Add login'}`; // values never split; literal text does
const { run } = await w.capJson`run start ${task.id}`;
await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
expect((await checkInvariants(w)).violations).toEqual([]);
```

A world is a temp dir with `h/` (CAPTAIN_HOME, with a `user.key`, so capi calls run as the user),
`bin/capi` (shim to the built bundle), `repo/` (git clone) and `remote.git` (its bare origin), and
`agent-logs/` (one JSONL per fake-agent session).

## What the harness expects from the daemon

|                     |                                                                                                                                                                                                                                                                   |
| ------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| entry               | `node packages/daemon/src/main.ts`; real-daemon cases run only with `CAPTAIN_BLACKBOX_REAL=1` (CI sets it)                                                                                                                                                        |
| data dir            | `CAPTAIN_HOME`; socket `$CAPTAIN_HOME/captaind.sock`; build hash `CAPTAIN_BUILD_HASH=dev`                                                                                                                                                                         |
| workspace           | `CAPTAIN_WORKSPACE` = the world's `repo/` (runs work there); the daemon also starts with that cwd                                                                                                                                                                 |
| ready               | `capi whoami` succeeds                                                                                                                                                                                                                                            |
| shutdown            | SIGTERM; `kill9()` sends SIGKILL and `start()` plays launchd                                                                                                                                                                                                      |
| test mode           | `CAPTAIN_TEST=1`; test clock is the test-only method `system.clockAdvance {by: "5m"}`                                                                                                                                                                             |
| capi CLI for agents | `CAPTAIN_CAP_PATH` (also first on `PATH`)                                                                                                                                                                                                                         |
| fake adapter        | run `node $CAPTAIN_TEST_FAKE_AGENT --script <script> <the claude args>` instead of `claude`; script per role from `FAKE_AGENT_SCRIPT_<ROLE>` (e.g. `FAKE_AGENT_SCRIPT_WORKER`); pass `FAKE_AGENT_SCRIPTS_DIR` and `FAKE_AGENT_LOG_DIR` through to the agent's env |

## Daemons

- `real`: captaind as a child process. The default.
- `stub` (`stub-daemon.ts`): the real wire protocol over a real socket, in-memory tasks only. It
  exists so the CLI contract cases run before the daemon lands; they run against both after.

## Invariants (§17.5)

`checkInvariants(w)` returns `violations` and `unchecked`. Checked now: run states and transitions,
no orphan processes (from fake-agent logs), hooks → events (once #15 records them). Unchecked, and
reported as such: delivery settlement and branch leases (M2), DB integrity and replay (needs a
test-only daemon method).

Not built yet: fake GitHub (M2, with subscriptions). The chaos case (`cases/runs/recovery.test.ts`) takes `CHAOS_SEED` to replay a failing order.
