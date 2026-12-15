# Working in this repo

Design: `docs/TECH_DESIGN.md` (architecture, data model, protocol). UI mockups: `design/`.

## Layout

pnpm workspace, seven packages under `packages/`. Dependencies point one way only (TECH_DESIGN §4.1):

| package    | may depend on                  |
| ---------- | ------------------------------ |
| `protocol` | zod only, no `node:` modules   |
| `core`     | protocol, better-sqlite3       |
| `adapters` | protocol                       |
| `daemon`   | core, adapters, protocol       |
| `cli`      | protocol                       |
| `ui`       | protocol (never electron/node) |
| `desktop`  | ui, protocol                   |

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

`packages/protocol` is **v0 and not frozen** until the M0 spike reports. Once frozen: add fields and methods,
never change or remove them without a separate PR.
