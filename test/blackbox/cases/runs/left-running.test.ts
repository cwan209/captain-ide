// Real Claude 12/23: a web server an agent started with `( … & )` outlived its task, its run and the
// daemon. It had left the agent's process tree and group before the daemon looked at them.
import type { Run, Task } from '@captain/protocol';
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => boolean, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!fn()) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

/** A run whose agent has started a server that detached, and the server's pid. */
async function serving(w: World): Promise<{ run: Run; pid: number }> {
  const { task } = await w.capJson<{ task: Task }>`task new ${'Show the page'}`;
  const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
  const file = join(run.cwd, 'server.pid');
  await until('the server', () => existsSync(file) && readFileSync(file, 'utf8') !== '');
  const pid = Number(readFileSync(file, 'utf8'));
  expect(alive(pid)).toBe(true);
  return { run, pid };
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a server an agent left in the background ends',
  { timeout: 120_000 },
  () => {
    test('with its run, and only that one', async () => {
      const w = await world({ agents: { worker: 'leaves-server' } });
      const [a, b] = [await serving(w), await serving(w)];
      await w.capJson`run stop ${a.run.id} --yes`;
      await until('the server to end', () => !alive(a.pid));
      expect(alive(b.pid)).toBe(true);
      await w.daemon.stop();
      await until('the other to end with the daemon', () => !alive(b.pid));
    });

    test('when the daemon was killed and starts again', async () => {
      const w = await world({ agents: { worker: 'leaves-server' } });
      const { pid } = await serving(w);
      await w.daemon.kill9();
      expect(alive(pid)).toBe(true);
      await w.daemon.start();
      await until('the server to end', () => !alive(pid));
    });
  },
);
