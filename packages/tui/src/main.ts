import { execFile } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { z } from 'zod';
import {
  buildHash,
  captainHome,
  connect,
  main as cliMain,
  credential,
  type Env,
  openTerminal,
  processTty,
  socketPath,
  type Tty,
} from '@captain/cli';
import { App } from './app.ts';
import { needsOsascript, osascriptArgs } from './notify.ts';
import { Store } from './store.ts';

export { App } from './app.ts';

const TuiConfigSchema = z.object({
  tui: z
    .object({ notify: z.enum(['all', 'bell', 'off']).optional() })
    .optional()
    .catch(undefined),
});

/** `tui` in ~/.captain/config.json. A missing or broken file means the defaults. */
export function tuiConfig(
  env: Env,
  read: (p: string) => string,
): { notify: 'all' | 'bell' | 'off' } {
  try {
    const raw: unknown = JSON.parse(read(join(captainHome(env), 'config.json')));
    return { notify: TuiConfigSchema.parse(raw).tui?.notify ?? 'all' };
  } catch {
    return { notify: 'all' };
  }
}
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
    notify: tuiConfig(env, (p) => readFileSync(p, 'utf8')).notify,
    ...(needsOsascript(process.platform, env)
      ? {
          desktopNotify: (text: string) => {
            execFile('osascript', osascriptArgs(text), () => undefined);
          },
        }
      : {}),
    runCli: async (argv) => {
      let out = '';
      const code = await cliMain({
        argv,
        env,
        stdout: (t) => (out += t),
        stderr: (t) => (out += t),
        readFile: (p) => readFileSync(p, 'utf8'),
        // No stdin inside the TUI: the keyboard belongs to it.
        readStdin: () => '',
      });
      return { code, out };
    },
    openUrl: (url) => {
      // execFile, not a shell: the URL is one argument.
      if (process.platform === 'darwin') execFile('open', [url], () => undefined);
      else execFile('xdg-open', [url], () => undefined);
    },
  });
  return app.run();
}
