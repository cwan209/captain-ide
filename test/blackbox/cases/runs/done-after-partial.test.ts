// The person knows better than a check that found something missing: "Mark done" takes the work in
// and the tasks that waited for it start from it (Luke 12/24).
import { execFileSync } from 'node:child_process';
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { approve, child, node, setIntent, until, workers } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('done by the person after a partial check', () => {
  test(
    'its work is merged and the waiting sibling starts from it',
    { timeout: 120_000 },
    async () => {
      const w = await world({
        agents: { worker: 'commit-task', leader: 'idle', verifier: 'verify-partial' },
        env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_SCHEDULER: '1' },
      });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Root'} --phase draft`;
      const { task: first } = await w.capJson<{
        task: Task;
      }>`task new ${'First'} --parent ${root.id} --brief ${'b'} --acceptance ${'a\nb'}`;
      const next = await child(w, root.id, 'Next');
      await w.capJson`task block ${first.id} ${next.id}`;
      await approve(w, root);

      const verdicts = async () =>
        (await w.capJson<{ items: { result: string }[] }>`verdict list ${first.id}`).items;
      await until(
        'the partial verdict',
        async () => (await verdicts())[0]?.result === 'partial',
        60_000,
      );
      expect(await workers(w, next.id)).toEqual([]);

      await until(
        'it back with its worker',
        async () => (await node(w, first.id)).intent !== 'verify',
      );
      await setIntent(w, first.id, 'done');
      await until('the next one to start', async () => (await workers(w, next.id)).length > 0);
      expect((await node(w, first.id)).intent).toBe('done');
      const history = async () =>
        (await w.capJson<{ items: { text: string }[] }>`task history ${next.id}`).items
          .map((i) => i.text)
          .join('\n');
      await until('what it found', async () => (await history()).includes('found:'));
      expect(await history()).toContain(`found: ${first.id}.txt`);
      const branches = execFileSync('git', ['log', '--all', '--format=%s'], {
        cwd: w.repo,
        encoding: 'utf8',
      });
      expect(branches).toContain(`work on ${first.id}`);
      const { items } = await w.capJson<{ items: Ask[] }>`ask list --state open`;
      expect(items.filter((a) => a.taskId === first.id)).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    },
  );
});
