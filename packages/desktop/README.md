# @captain/desktop

Thin Electron shell (TECH_DESIGN §4.7, §9.2, §20.6). Main holds one control connection to captaind
and one socket per open terminal; the sandboxed preload exposes a data-only bridge; the renderer
turns that bridge into the ui's `Transport` and calls `mountApp`.

```sh
pnpm --filter @captain/desktop build        # main + preload (esbuild), renderer (vite)
pnpm --filter @captain/desktop start        # against ~/.captain/captaind.sock

# Without a real daemon: the ui's mock data over the real socket protocol
pnpm --filter @captain/desktop mock-daemon  # listens on /tmp/captain-mock/captaind.sock
pnpm --filter @captain/desktop start:mock   # second shell
```

`CAPTAIN_HOME` picks the daemon (dev: `~/.captain-dev`) and gives the app its own Electron profile.

Hardening, and where it is checked:

| What                                                                                                      | Where                                                                |
| --------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| contextIsolation, sandbox, no nodeIntegration, no webview                                                 | `security.ts`, `test/security.test.ts`, `e2e/electron.spec.ts`       |
| Strict CSP with per-response nonce, `app://` protocol, no path escape                                     | `ui/src/csp.ts`, `main/index.ts` `serveApp`, `test/security.test.ts` |
| Navigation and `window.open` blocked; https links open only after a native confirm                        | `main/index.ts`, `e2e/electron.spec.ts`                              |
| IPC only from our own frame; renderer's `confirmed` ignored, destructive calls need a native-dialog grant | `main/index.ts`, `main/confirmGate.ts`                               |
| Permission requests denied                                                                                | `main/index.ts`                                                      |
| xterm: no clipboard addon (no OSC 52), OSC 8 links not activated                                          | `ui/src/shared/terminal/XtermView.tsx`                               |

Not done yet: Electron fuses (RunAsNode off, asar integrity) are set when the app is packaged, which
comes with the installer work (§7.8).
