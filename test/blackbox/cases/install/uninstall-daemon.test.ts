// `capi uninstall` stops the daemon of its home also when launchd does not manage it (one from a
// terminal, or from Captain.app without a LaunchAgent). Left running, its agents go on spending and
// there is no `capi` to stop them. Rust only: TS v1 is frozen.
import { existsSync } from 'node:fs';
import { join } from 'node:path';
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

test.skipIf(
  !realDaemonAvailable() || IMPL !== 'rust' || CLI_IMPL !== 'rust' || process.platform === 'darwin', // It would call launchctl on the developer's own session.
)('uninstall stops a foreground daemon and keeps the data', { timeout: 90_000 }, async () => {
  const w = await world();
  const pid = w.daemon.pid();
  if (pid === null) throw new Error('no daemon');

  const plan = await w.cap`uninstall --dry-run`;
  expect(plan.stdout).toContain(`would stop the daemon (pid ${String(pid)})`);
  expect(alive(pid)).toBe(true);

  const r = await w.cap`uninstall --yes`;
  expect(r.code, r.stdout + r.stderr).toBe(0);
  expect(r.stdout).toContain(`stopped captaind (pid ${String(pid)})`);
  expect(alive(pid)).toBe(false);
  expect(existsSync(join(w.home, 'captain.db'))).toBe(true);
});
