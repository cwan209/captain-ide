// Real-Claude test 12/24: the person commented on a plan and stopped its leader before it had read
// that. The comment went to Quoll, which started another leader half a minute later. A leader the
// person stopped stays stopped until they write to it; then it gets what it had not read.
import type { CaptainMessage, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const runs = async (w: World) => (await w.capJson<{ items: Run[] }>`run list --limit 200`).items;

const history = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items.map((m) => m.body);

const inputs = (w: World) =>
  w
    .agentLog()
    .filter((e) => e.t === 'input')
    .map((e) => String(e['text']));

async function busyLeader(batchMs: string) {
  const w = await world({
    agents: { captain: 'captain', leader: 'busy-queues-input' },
    env: { CAPTAIN_TEST_COMMENT_BATCH_MS: batchMs },
  });
  const { task } = await w.capJson<{ task: Task }>`task new ${'Tidy notes'} --phase draft`;
  const { run } = await w.capJson<{ run: Run }>`run start ${task.id} --role leader`;
  await expect
    .poll(async () => (await w.capJson<{ run: Run }>`run get ${run.id}`).run.state, {
      timeout: 30_000,
    })
    .toBe('working');
  await expect.poll(() => inputs(w).length, { timeout: 30_000 }).toBeGreaterThan(0);
  return { w, task, run };
}

const delivered = (w: World, run: Run) =>
  expect
    .poll(() => w.daemon.output(), { timeout: 20_000 })
    .toMatch(new RegExp(`delivered.*${run.id}`));

describe.skipIf(!realDaemonAvailable())(
  'a leader the person stopped as it wrote the plan',
  { timeout: 90_000 },
  () => {
    test.each([
      ['had been given', '0'],
      ['was about to be given', '2000'],
    ])('stays stopped after a comment it %s, and has it when it goes on', async (_, batchMs) => {
      const { w, task, run } = await busyLeader(batchMs);
      await w.capJson`comment add ${task.id} --field node --body ${'use ZEBRA'}`;
      if (batchMs === '0') await delivered(w, run);
      await w.capJson`run stop ${run.id} --yes --force`;

      // Longer than the wait for more comments, and than Quoll took to be told.
      await new Promise((r) => setTimeout(r, 5000));
      expect((await runs(w)).map((r) => [r.id, r.state])).toEqual([[run.id, 'killed']]);
      expect((await history(w)).filter((b) => b.includes('ZEBRA'))).toEqual([]);

      const before = inputs(w).length;
      await w.capJson`run send ${run.id} --text ${'go on now'}`;
      await expect
        .poll(() => inputs(w).slice(before).join('\n'), { timeout: 30_000 })
        .toContain('go on now');
      const told = inputs(w).slice(before).join('\n');
      expect(told.split('use ZEBRA')).toHaveLength(2);
      const now = await runs(w);
      expect(now.filter((r) => r.role === 'captain')).toEqual([]);
      expect(now.find((r) => r.id !== run.id)?.resumedFrom).toBe(run.id);
    });

    test('leaves what it had not read to the leader started in its place', async () => {
      const { w, task, run } = await busyLeader('0');
      await w.capJson`run send ${run.id} --text ${'use ZEBRA'}`;
      await w.capJson`run stop ${run.id} --yes --force`;

      const before = inputs(w).length;
      const next = await w.capJson<{ run: Run }>`run start ${task.id} --role leader`;
      expect(next.run.resumedFrom ?? null).toBeNull();
      const told = () => inputs(w).slice(before).join('\n');
      await expect.poll(told, { timeout: 30_000 }).toContain('use ZEBRA');
      expect(told().split('use ZEBRA')).toHaveLength(2);
      expect((await history(w)).filter((b) => b.includes('ZEBRA'))).toEqual([]);
    });

    test('one that crashed still leaves its unread comment to Quoll', async () => {
      const { w, task, run } = await busyLeader('0');
      await w.capJson`comment add ${task.id} --field node --body ${'use ZEBRA'}`;
      await delivered(w, run);
      const pid = w.agentLog().find((e) => e.t === 'start')?.pid;
      process.kill(Number(pid), 'SIGKILL');
      await expect
        .poll(async () => (await history(w)).some((b) => b.includes('use ZEBRA')), {
          timeout: 30_000,
        })
        .toBe(true);
    });
  },
);
