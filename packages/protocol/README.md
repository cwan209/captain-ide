# @captain/protocol

Shared types, zod schemas, the method table and the wire format. Runs in every process
(daemon, CLI, Electron, browser), so it depends on zod only and never on `node:` modules.

**Status: v0, not frozen.** `AgentEvent` and the adapter `LaunchPlan`/`SendAction` already reflect
the M0 spike (`docs/spikes/M0.md` §11). It freezes with issue #10; after that, changes are additive
only and anything else needs its own PR.

| file              | what                                                               |
| ----------------- | ------------------------------------------------------------------ |
| `ids.ts`          | Prefixed UUIDv7 ids, monotonic generator, short form and matching  |
| `enums.ts`        | Roles, run states, task intent/phase, ask kinds, origins           |
| `transitions.ts`  | Run state machine                                                  |
| `entities/`       | Task, TaskNode (with derived fields), Run, Verdict, Ask, Plan      |
| `events.ts`       | Internal event envelope and type list, subscription topics         |
| `agent-events.ts` | Agent-neutral `AgentEvent` and its envelope                        |
| `permissions.ts`  | Declarative caller × scope rules                                   |
| `methods/`        | The method table (`METHODS`), with CLI annotations and permissions |
| `wire/`           | Control frames, length-prefixed JSON codec, binary terminal frames |
| `transport.ts`    | The `Transport` interface the UI talks through                     |
| `errors.ts`       | Error codes and CLI exit codes                                     |
