// Load round 41 (12/23): with a slow disk the daemon answered after more than 2 s, and an agent's
// command said "captaind did not answer, report this and stop". Rust only.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { sleep } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('a daemon that is slow to answer', () => {
  test('a command waits for it instead of calling it gone', { timeout: 60_000 }, async () => {
    const w = await world();
    const pid = Number(readFileSync(join(w.home, 'captaind.pid'), 'utf8').trim());
    process.kill(pid, 'SIGSTOP');
    const asked = [w.cap`task list --json`, w.cap`daemon status`];
    try {
      await sleep(4000);
    } finally {
      process.kill(pid, 'SIGCONT');
    }
    const [list, status] = await Promise.all(asked);
    expect(list?.code).toBe(0);
    expect(status?.stdout).toContain('captaind is running');
  });
});
