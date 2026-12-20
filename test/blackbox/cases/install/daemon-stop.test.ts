// #491: `capi daemon stop` stops a daemon that launchd does not manage (`capi daemon run` in the
// foreground) by the pid file in its home, and says so when none is running. Rust only: TS v1 is
// frozen and only knows launchd.
import { afterEach, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

test.skipIf(!realDaemonAvailable() || IMPL !== 'rust' || CLI_IMPL !== 'rust')(
  'capi daemon stop stops a foreground daemon of this home only',
  { timeout: 60_000 },
  async () => {
    const other = await world();
    const w = await world();
    const pid = w.daemon.pid();
    expect(pid).not.toBeNull();

    const r = await w.cap`daemon stop`;
    expect(r.code, r.stdout + r.stderr).toBe(0);
    expect(r.stdout).toContain(`pid ${String(pid)}`);
    const end = Date.now() + 10_000;
    while (alive(pid ?? 0) && Date.now() < end) await new Promise((res) => setTimeout(res, 50));
    expect(alive(pid ?? 0)).toBe(false);

    const again = await w.cap`daemon stop`;
    expect(again.code).toBe(6);
    expect(again.stdout).toContain('not running');

    // The other home's daemon is untouched.
    expect((await other.cap`whoami --json`).code).toBe(0);
  },
);
