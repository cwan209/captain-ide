// Exploratory I97 (12/23): a team ran its tests in a Stop hook. Captain's check was faster, so the
// work landed while they ran, and stayed landed when they were red. Rust only.
import { execFileSync } from 'node:child_process';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { sleep, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('hooks at the end of a turn', { timeout: 90_000 }, () => {
  test('a task lands only once they are through, with what they made its worker fix', async () => {
    const w = await world({
      agents: { worker: 'stop-gate', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new One --brief go --acceptance ok`;
    await w.capJson`run start ${task.id}`;
    const now = async () => (await w.capJson<{ task: Task }>`task get ${task.id}`).task;
    const checked = async () =>
      (await w.capJson<{ items: Run[] }>`run list`).items.some(
        (r) => r.role === 'verifier' && r.state === 'exited',
      );
    await until('the first verdict', checked, 30_000);
    await sleep(1500);
    expect((await now()).intent).toBe('verify');

    await until('the task', async () => (await now()).intent === 'done', 60_000);
    const files = execFileSync(
      'git',
      ['-C', w.repo, 'ls-tree', '--name-only', `captain/${task.id}`],
      {
        encoding: 'utf8',
      },
    );
    expect(files).toContain('fixed.txt');
    const { items } = await w.capJson<{ items: Ask[] }>`ask list`;
    expect(items.filter((a) => a.kind === 'stuck')).toEqual([]);
  });
});
