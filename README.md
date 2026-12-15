# captain-ide

Captain: a task-centric, model-agnostic agent IDE. A background daemon (`captaind`) runs the
agents; you talk to it through the browser version, the desktop app, or the `capi` CLI.

Status: early, macOS only for the daemon. Design in [`docs/TECH_DESIGN.md`](docs/TECH_DESIGN.md);
development setup in [`CONTRIBUTING.md`](CONTRIBUTING.md).

You need [Claude Code](https://docs.claude.com/en/docs/claude-code) installed and signed in:
Captain's agents are `claude` processes and use its login.

## Install

There are two ways. Use the first where `github.com` and `nodejs.org` are reachable; use the second
on a locked-down machine (a company Mac where npm goes through an internal mirror).

### From a release

```sh
curl -fsSLO https://github.com/cwan209/captain-ide/releases/latest/download/install.sh
less install.sh
sh install.sh --version v0.1.0-pre.2 --workspace ~/repos
```

- Every release so far is a prerelease, and `releases/latest` skips those, so pass `--version`
  (see [Releases](https://github.com/cwan209/captain-ide/releases)).
- `--workspace` is the folder Captain works in. Without it, the daemon starts in `/`.
- The script downloads a pinned Node from `nodejs.org` and the signed tarball from GitHub. It
  installs everything under `~/.captain` and `~/.local/bin/capi`, with no sudo.
- If `github.com` is blocked but you can copy files over: put the tarball and its `.sig` next to
  `install.sh` and run `sh install.sh --from captain-darwin-arm64.tar.gz`. It still needs `nodejs.org`.
- Run it again to upgrade or repair. `capi self-update` does the same later.

### From a checkout (locked-down machine)

Follow [Behind a corporate npm mirror](CONTRIBUTING.md#behind-a-corporate-npm-mirror) first: it
covers pnpm through the mirror, versions the mirror lacks, and node-pty's `spawn-helper`. You don't
need Electron for the browser version.

```sh
git clone <wherever you can reach the repo> ~/repos/captain-ide && cd ~/repos/captain-ide
pnpm install
pnpm --filter @captain/ui build:web      # the browser version the daemon serves

# `capi` on your PATH. Use a small script, not a symlink: the checkout's bin finds its sources
# relative to its own path.
mkdir -p ~/.local/bin
printf '#!/bin/sh\nexec %s/packages/cli/bin/capi "$@"\n' "$PWD" > ~/.local/bin/capi
chmod +x ~/.local/bin/capi

CAPTAIN_WORKSPACE=~/repos capi daemon install   # LaunchAgent; restarts on crash and at login
capi status
```

To upgrade, pull the new `main` and run `pnpm install` if the lockfile changed. Then run
`pnpm --filter @captain/ui build:web` and `capi daemon restart`.

## Use it

- **Browser version:** run `capi open`. It opens `http://127.0.0.1:4797` signed in with a one-time
  link (`capi open --print` only prints the link). Nothing leaves your machine: the daemon serves
  the page on the loopback address only. This is the way to go on a company Mac that can't run an
  unsigned Electron app.
- **Desktop app:** build it from a checkout (`pnpm --filter @captain/desktop build`). It needs
  the Electron binary, see CONTRIBUTING.
- **CLI:** run `capi help` for everything, `capi help <noun>` for one area, and add `--json` for
  scripts. The CLI was renamed from `cap` to `capi`: an old `cap` shim from an earlier install is
  removed by `install.sh`.

You talk to Captain in the dock (the chat panel). It plans and hands work to agents; anything that
needs you shows up in **Needs you**. Captain runs Opus by default. Set `CAPTAIN_CAPTAIN_MODEL` (or
`CAPTAIN_DEFAULT_MODEL` for every agent) in the daemon's environment to change that.

## Connectors (Jira, Confluence, Slack, other MCP servers)

A connector is an MCP server the daemon signs in to for your agents. Agents reach it through the
daemon and never see a token. Add one on the **Connectors** page, or with the CLI:

```sh
capi connector add atlassian https://mcp.atlassian.com/v2/mcp
capi connector login atlassian      # prints the sign-in page; the app opens it for you
```

- **Signing in on another device:** the browser ends on a `127.0.0.1:…/oauth/callback?…` page that
  won't load. Paste that address into the box on the Connectors page, or run
  `capi connector complete '<address>'`. The link is valid for 30 minutes.
- **Tools ask by default:** only the tools you list run without asking, for example
  `capi connector set atlassian --auto-approve searchJiraIssuesUsingJql --auto-approve getJiraIssue`.
  Captain itself never waits for approval, so for Captain any other tool is refused. Restart
  Captain (or the daemon) after changing the list.
- **Servers without dynamic registration (Slack):**
  1. Create a Slack app with user scopes and the redirect URL `http://127.0.0.1:4797/oauth/callback`.
  2. Turn on its MCP access under _Agents & AI Apps_.
  3. Put its client secret in `~/.captain/secrets/connectors/slack.client-secret` (mode 600). Never
     paste it into a chat or a command line.
  4. Add the connector:
     `capi connector add slack https://mcp.slack.com/mcp --client-id <id> --scopes <scope> …`
- **If a connector shows `error`:** the message says why, for example "App is not enabled for Slack
  MCP server access".

## When something is off

- `capi doctor` checks the install: native modules, the daemon, the LaunchAgent, PATH clashes,
  `claude`, and global hooks.
- If the app says **Daemon unreachable**, run `capi daemon status`. If that fails, run
  `capi daemon install` once.
- Logs are in `~/.captain/logs/`.

## License

Licensed under the [Apache License 2.0](LICENSE). See [NOTICE](NOTICE).
