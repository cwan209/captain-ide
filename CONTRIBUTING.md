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

## Behind a corporate npm mirror

On a locked-down machine where npm goes through an internal mirror and `github.com` /
`registry.npmjs.org` are blocked, four things break. Put the variables in your shell profile, not
just the current shell: `pnpm` scripts start nested `pnpm` processes that read them again.

**1. pnpm itself (Corepack).** Corepack downloads the pnpm pinned in `package.json` from
`registry.npmjs.org`; a mirror that answers with an HTML login page gives `TAR_BAD_ARCHIVE`. Point
Corepack at the mirror. Mirrors usually strip npm's signatures, so Corepack's check fails with "No
compatible signature found"; turn it off for this mirror only:

```sh
export COREPACK_NPM_REGISTRY=https://<your-mirror>/api/npm/npm   # whatever your npm registry is
export COREPACK_INTEGRITY_KEYS=0
```

Without Corepack: `npm install -g pnpm@<the version in package.json>`. It must be that exact
version, or pnpm itself downloads the pinned one for every nested `pnpm` call and fails the same way.

**2. The Electron binary.** It does not come from npm: Electron ≥ 45 has no install script and
downloads the binary from GitHub releases the first time it runs (`ENOTFOUND github.com`). Point it
at your mirror of `https://github.com/electron/electron/releases/download/`, then fetch it once:

```sh
export ELECTRON_MIRROR=https://<your-mirror>/electron/   # the part before v45.x.y/
pnpm electron:install
```

Ask whoever runs the mirror for the Electron path; Artifactory and Nexus usually have a "generic
remote" for it. If there is none, the desktop app can't be built there: use the browser version
(`capi open`) or the terminal (`capi`), which need no Electron.

**3. A version the mirror doesn't have yet.** `pnpm install --frozen-lockfile` fails with a 404 when
the lockfile pins a release the mirror hasn't synced (e.g. `prettier 3.10.3`). `minimumReleaseAge`
in `pnpm-workspace.yaml` keeps new pins at least three days old, which covers most mirror lag. If
you still hit one, find what the mirror has (`npm view <pkg> versions --registry <mirror>`), pin that
locally with `pnpm add -D -w <pkg>@<version>`, and don't commit the lockfile change. Wait for the
mirror rather than downgrading in the repo: a different Prettier formats differently and CI would
disagree with your checkout.

**4. node-pty's `spawn-helper`.** Installs that run with `ignore-scripts` (common on managed
machines) skip the root `postinstall` that marks it executable, and every agent terminal then fails
with `posix_spawnp failed`. The daemon now repairs the bit itself before the first terminal starts
and logs `made node-pty spawn-helper executable`; nothing to do unless the log says it couldn't.
