# Contributing

```sh
corepack enable          # uses the pnpm version pinned in package.json
pnpm install             # also installs the lefthook git hooks
pnpm verify              # what CI runs (unit tests include the coverage gate)
pnpm coverage:ratchet    # raise coverage floors after a package improves
```

| when       | what runs                                                                       |
| ---------- | ------------------------------------------------------------------------------- |
| pre-commit | Prettier (auto-fix) and ESLint on staged files                                  |
| commit-msg | commitlint (Conventional Commits)                                               |
| pre-push   | typecheck, dependency-cruiser, unit tests                                       |
| CI         | format check, ESLint, typecheck, dependency-cruiser, unit tests + coverage gate |

Conventions are in `CLAUDE.md` and `docs/TECH_DESIGN.md` §4.10.
