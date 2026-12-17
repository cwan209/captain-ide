import { execFile } from 'node:child_process';
import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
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
import { macNotifier } from './macnotify.ts';
import { needsOsascript } from './notify.ts';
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

/** Terminal.app's desktop notices: Captain's own applet (macnotify.ts). */
function terminalAppNotifier(env: Env): (text: string) => void {
  const notify = macNotifier({
    home: captainHome(env),
    run: (cmd, args) =>
      new Promise((resolve, reject) => {
        execFile(cmd, [...args], { timeout: 30_000 }, (err) => {
          if (err) reject(new Error(err.message));
          else resolve();
        });
      }),
    exists: existsSync,
    readText: (p) => {
      try {
        return readFileSync(p, 'utf8');
      } catch {
        return null;
      }
    },
    writeText: (p, text) => {
      writeFileSync(p, text, { mode: 0o600 });
    },
    mkdir: (p) => {
      mkdirSync(p, { recursive: true, mode: 0o700 });
    },
  });
  return (text) => {
    void notify(text);
  };
}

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
    ...(needsOsascript(process.platform, env) ? { desktopNotify: terminalAppNotifier(env) } : {}),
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
