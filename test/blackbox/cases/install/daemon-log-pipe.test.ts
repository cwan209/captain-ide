// #491: a foreground daemon (`capi daemon run`) whose stderr pipe lost its reader — the parent that
// started it exited, as `test/smoke/run.ts --keep` does — must still stop on SIGTERM. The Rust
// daemon's logger panicked on the failed write, killing the task that waits for the signal.
// TS v1 is frozen, so this runs against the Rust daemon only.
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, expect, test } from 'vitest';
import { daemonCommand, IMPL, realDaemonAvailable } from '../../harness.ts';

const cleanup: (() => void)[] = [];
afterEach(() => {
  for (const f of cleanup.splice(0)) f();
});

async function until(what: string, ok: () => boolean, ms: number): Promise<void> {
  const end = Date.now() + ms;
  while (!ok()) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 50));
  }
}

test.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'the daemon stops on SIGTERM after its log pipe closed',
  { timeout: 60_000 },
  async () => {
    const root = mkdtempSync(join(process.platform === 'darwin' ? '/tmp' : tmpdir(), 'capw-'));
    const home = join(root, 'h');
    mkdirSync(home, { mode: 0o700 });
    const [prog, args] = daemonCommand();
    const c = spawn(prog, args, {
      env: {
        PATH: process.env['PATH'] ?? '/usr/bin:/bin',
        HOME: root,
        CAPTAIN_HOME: home,
        CAPTAIN_TEST: '1',
        CAPTAIN_BUILD_HASH: 'dev',
        LANG: 'C.UTF-8',
      },
      cwd: root,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    cleanup.push(() => {
      if (c.exitCode === null && c.signalCode === null) c.kill('SIGKILL');
      rmSync(root, { recursive: true, force: true });
    });
    let log = '';
    c.stderr.on('data', (d: Buffer) => (log += d.toString()));
    await until('the daemon to serve', () => log.includes('"serving"'), 30_000);
    await until('the socket', () => existsSync(join(home, 'captaind.sock')), 5_000);

    // The reader goes away; every log line from now on fails with EPIPE.
    c.stdout.destroy();
    c.stderr.destroy();
    await new Promise((r) => setTimeout(r, 200));

    const exited = new Promise<number | null>((r) =>
      c.once('exit', (code) => {
        r(code);
      }),
    );
    c.kill('SIGTERM');
    const code = await Promise.race([
      exited,
      new Promise<'hung'>((r) =>
        setTimeout(() => {
          r('hung');
        }, 10_000),
      ),
    ]);
    expect(code).toBe(0);
  },
);
