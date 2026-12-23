// Exploratory C15 (12/23): a comment waits a few seconds for others before its agent is told. A
// daemon that stopped in that time forgot it, and the agent never heard of it. After a restart it
// is the same agent's, told once, and not Captain's. Rust only.
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())(
  'what the person wrote just before the daemon stopped',
  { timeout: 120_000 },
  () => {
    test.each([
      ['worker', 'approved', 'kill9'],
      ['worker', 'approved', 'stop'],
      ['leader', 'draft', 'kill9'],
      ['leader', 'draft', 'stop'],
    ] as const)('reaches the %s of the %s task, %s', async (role, phase, how) => {
      const w = await world({
        agents: { captain: 'idle', leader: 'idle', worker: 'idle' },
        env: { CAPTAIN_TEST_COMMENT_BATCH_MS: '2000', CAPTAIN_SCHEDULER: '0' },
      });
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'One'} --phase ${phase} --brief ${'say hi'} --acceptance ${'file exists'}`;
      await w.capJson`run start ${task.id} --role ${role}`;
      // It has read its task: a new comment is not in its brief.
      await expect
        .poll(() => w.agentLog().filter((e) => e.t === 'input').length, { timeout: 30_000 })
        .toBeGreaterThan(0);

      await w.capJson`comment add ${task.id} --field node --body ${'use ZEBRA'}`;
      await w.daemon[how]();
      await w.daemon.start();
      const told = (): unknown[] =>
        w
          .agentLog()
          .filter((e) => e.t === 'input' && String(e['text']).includes('use ZEBRA'))
          .map((e) => e['text']);
      await expect.poll(told, { timeout: 30_000 }).toHaveLength(1);
      // Longer than the wait: a second copy would have come.
      await new Promise((r) => setTimeout(r, 3000));
      expect(told()).toHaveLength(1);
      const runs = (await w.capJson<{ items: Run[] }>`run list --limit 200`).items;
      expect(runs.filter((r) => r.role === 'captain')).toEqual([]);
    });

    // C17: the same wait before a worker is told that its task's text changed.
    test.each(['kill9', 'stop'] as const)('a changed brief reaches its worker, %s', async (how) => {
      const w = await world({
        agents: { captain: 'idle', worker: 'idle' },
        env: { CAPTAIN_TEST_COMMENT_BATCH_MS: '2000', CAPTAIN_SCHEDULER: '0' },
      });
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'One'} --phase approved --brief ${'say hi'} --acceptance ${'file exists'}`;
      await w.capJson`run start ${task.id}`;
      await expect
        .poll(() => w.agentLog().filter((e) => e.t === 'input').length, { timeout: 30_000 })
        .toBeGreaterThan(0);

      const { version } = (await w.capJson<{ task: Task }>`task get ${task.id}`).task;
      await w.capJson`task set ${task.id} --brief ${'say bye'} --expect-version ${String(version)}`;
      await w.daemon[how]();
      await w.daemon.start();
      const told = (): unknown[] =>
        w
          .agentLog()
          .filter((e) => e.t === 'input' && String(e['text']).includes('changed while you were'))
          .map((e) => e['text']);
      await expect.poll(told, { timeout: 30_000 }).toHaveLength(1);
      await new Promise((r) => setTimeout(r, 3000));
      expect(told()).toHaveLength(1);
    });
  },
);
