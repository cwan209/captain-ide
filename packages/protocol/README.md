# @captain/protocol

Shared types, zod schemas, the method table and the wire format. Runs in every process
(daemon, CLI, Electron, browser), so it depends on zod only and never on `node:` modules.

**Status: frozen at 1.0.0** (issue #10, tag `protocol-v1`). Changes are additive only: bump the
minor version and run `pnpm protocol:api`. Anything that breaks a caller is a new major version in
its own PR. What is covered, and what is not (event payloads, `AgentEvent`, `LaunchPlan`,
`Transport`), is in `docs/PROTOCOL.md`.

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
| `compat.ts`       | The frozen surface as data, and the breaking-change checker        |
| `../api/`         | One snapshot per frozen version (generated, append-only)           |
