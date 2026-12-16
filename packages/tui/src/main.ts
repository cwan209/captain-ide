import { execFile } from 'node:child_process';
import { readFileSync } from 'node:fs';
import {
  buildHash,
  connect,
  credential,
  type Env,
  openTerminal,
  processTty,
  socketPath,
  type Tty,
} from '@captain/cli';
import { App } from './app.ts';
import { Store } from './store.ts';

export { App } from './app.ts';
export { Store } from './store.ts';

/**
 * `capi tui`, loaded by the capi CLI only when asked for (it carries @xterm/headless, which the
 * plain CLI must not pay for at start-up). Returns the exit code.
 */
export async function runTui(env: Env, tty: Tty = processTty()): Promise<number> {
  if (!tty.isTTY) {
    process.stderr.write('capi tui needs an interactive terminal\n');
    return 2;
  }
  const base = {
    socketPath: socketPath(env),
    buildHash: buildHash(env),
    clientVersion: buildHash(env),
    credential: credential(env, (p) => readFileSync(p, 'utf8')),
  };
  const store = new Store(base, connect);
  void store.start();
  const app = new App({
    screen: {
      cols: () => tty.cols(),
      rows: () => tty.rows(),
      write: (d) => {
        tty.write(d);
      },
      onData: (fn) => tty.onData(fn),
      onResize: (fn) => tty.onResize(fn),
      setRaw: (on) => {
        tty.setRaw(on);
      },
    },
    store,
    openTerminal,
    terminalBase: base,
    openUrl: (url) => {
      // execFile, not a shell: the URL is one argument.
      if (process.platform === 'darwin') execFile('open', [url], () => undefined);
      else execFile('xdg-open', [url], () => undefined);
    },
  });
  return app.run();
}
