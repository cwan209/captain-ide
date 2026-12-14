# @captain/protocol

Shared types, zod schemas, the method table and the wire format. Runs in every process
(daemon, CLI, Electron, browser), so it depends on zod only and never on `node:` modules.

**Status: v0, not frozen.** The M0 spike (Claude Code `--bg`, session message socket, headless
resume) may still change `AgentEvent` and the adapter `LaunchPlan`. After the freeze, changes are
additive only; anything else needs its own PR.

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
