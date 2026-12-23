// Real eval on the Mac mini (12/22): after a stop, a variant that had written nothing could be
// picked, and picking in a second eval left the first one's directories behind. Rust only.
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { until } from '../m3/live-tree.ts';
import { doneTrial, git } from './done-trial.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a pick of nothing, and what a pick leaves',
  { timeout: 120_000 },
  () => {
    test('a variant stopped before it changed a file cannot be picked', async () => {
      const w = await world({ agents: { worker: 'trial-slow' } });
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Add a greeting'} --brief ${'b'} --acceptance ${'a'}`;
      const { trial } = await w.capJson<{
        trial: { id: string };
      }>`trial start ${task.id} --variants sonnet --budget 1`;
      await until('the worker to work', async () =>
        (await w.capJson<{ items: { state: string }[] }>`run list --limit 50`).items.some(
          (r) => r.state === 'working',
        ),
      );
      await w.capJson`trial stop ${trial.id}`;
      const refused = await w.cap`trial pick ${trial.id} --variant 1 --reason ${'x'} --json`;
      expect(refused.code).not.toBe(0);
      expect(refused.stdout + refused.stderr).toContain('changed no files');
      const after = await w.capJson<{ task: Task }>`task get ${task.id}`;
      expect(after.task).toMatchObject({ intent: 'todo', pickedRunId: null });
    });

    test("picking in a later eval clears the earlier one's directories, not its branches", async () => {
      const w = await world({ agents: { worker: 'trial-work', verifier: 'verify-pass' } });
      const { task } = await doneTrial(w);
      const own = join(w.home, 'worktrees', task.id);
      const first = [`${own}-try-1`, `${own}-try-2`];
      expect(first.every((d) => existsSync(d))).toBe(true);
      const { trial } = await w.capJson<{
        trial: { id: string };
      }>`trial start ${task.id} --variants sonnet --budget 1`;
      await until(
        'the second trial',
        async () => (await w.capJson<{ state: string }>`trial show ${trial.id}`).state === 'done',
        60_000,
      );
      await w.capJson`trial pick ${trial.id} --variant 1 --reason ${'better'}`;
      expect(first.some((d) => existsSync(d))).toBe(false);
      const left = git(w.repo, 'branch', '--list', `captain/${task.id}-try-*`);
      expect(left).toContain('-try-1');
      expect(left).toContain('-try-2');
    });
  },
);
