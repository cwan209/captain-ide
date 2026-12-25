// Exploratory C24 (12/23): a draft subtask of a finished task, started by hand. Its work was merged
// into the task's own branch and stayed there: the open PR never got it, and nothing said so.
import { execFileSync } from 'node:child_process';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { branchOf, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { node, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())(
  'a draft subtask started by hand under a finished task',
  { timeout: 120_000 },
  () => {
    // A tree was handed to its check by the scheduler, a single task by its worker.
    test.each([0, 1])('its work reaches the open PR of a task with %i subtasks', async (kids) => {
      const w = await world({
        github: { viewer: 'luke' },
        agents: { worker: 'commit-task', leader: 'idle', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1', CAPTAIN_SCHEDULER: '1' },
      });
      const { task: top } = await w.capJson<{
        task: Task;
      }>`task new Greeting --phase approved --brief hi --acceptance ok`;
      if (kids === 0) await w.capJson`run start ${top.id}`;
      else
        await w.capJson`task new Part --parent ${top.id} --phase approved --brief hi --acceptance ok`;
      const creates = () =>
        (w.github?.calls() ?? []).filter((a) => a[0] === 'pr' && a[1] === 'create');
      // Two checks come before it, which take over 30 s on a busy machine.
      await until('the PR', () => Promise.resolve(creates().length === 1), 60_000);

      const { task: idea } = await w.capJson<{
        task: Task;
      }>`task new Idea --parent ${top.id} --phase draft --brief hi --acceptance ok`;
      expect((await node(w, top.id)).intent).toBe('done');
      await w.capJson`run start ${idea.id}`;

      const pushed = () =>
        execFileSync('git', ['log', '--format=%s', branchOf(top)], {
          cwd: w.remote,
          encoding: 'utf8',
        });
      await until('its work on the pushed branch', () =>
        Promise.resolve(pushed().includes(`work on ${idea.id}`)),
      );
      await until(
        'the task to be done again',
        async () => (await node(w, top.id)).intent === 'done',
      );
      expect(creates()).toHaveLength(1);
    });
  },
);
