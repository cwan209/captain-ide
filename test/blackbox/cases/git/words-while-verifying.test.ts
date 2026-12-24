// Luke 12/24: he typed "done?" to a worker whose task was being checked. The task went back to todo,
// the check was thrown away and the worker had to hand the same work over again. Words undo nothing;
// a change of the work does.
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { node, sleep, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

function open(w: World, gate: string): void {
  const gates = join(dirname(w.home), 'gates');
  mkdirSync(gates, { recursive: true });
  writeFileSync(join(gates, gate), '');
}

const runs = async (w: World, id: string, role: Run['role']) =>
  (await w.capJson<{ items: Run[] }>`run list --limit 200`).items.filter(
    (r) => r.taskId === id && r.role === role,
  );
const intent = async (w: World, id: string) => (await node(w, id)).intent;
const onMain = (w: World) =>
  execFileSync('git', ['ls-tree', '--name-only', 'main'], { cwd: w.repo, encoding: 'utf8' });

/** A task being checked, and its idle worker. */
async function checking(): Promise<{ w: World; id: string; worker: string }> {
  const w = await world({
    agents: { worker: 'answers-in-check', verifier: 'verify-gated' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1', CAPTAIN_SCHEDULER: '1' },
  });
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'Asked'} --phase approved --brief ${'write a file'} --acceptance ${'file exists'}`;
  const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
  await until(
    'the check',
    async () => (await runs(w, task.id, 'verifier')).some((r) => r.state === 'working'),
    60_000,
  );
  await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
  return { w, id: task.id, worker: run.id };
}

const working = (w: World, id: string) => async () =>
  (await runs(w, id, 'worker')).some((r) => r.state === 'working');

/** What the prompt hook had the worker read beside `said`. */
const beside = (w: World, said: string): string =>
  w
    .agentLog()
    .filter((e) => e.t === 'hook' && e['event'] === 'UserPromptSubmit')
    .filter((e) => JSON.stringify(e['payload']).includes(said))
    .map((e) => (typeof e['stdout'] === 'string' ? e['stdout'] : ''))
    .join('\n');

describe.skipIf(!realDaemonAvailable())(
  'words to a worker whose task is being checked',
  { timeout: 180_000 },
  () => {
    test('a question: the same check goes on, and its pass waits for the answer', async () => {
      const { w, id, worker } = await checking();
      await w.capJson`run send ${worker} --text ${'done?'}`;
      await until('the worker to answer', working(w, id));
      expect(await intent(w, id)).toBe('verify');
      expect(beside(w, 'done?')).toContain(`capi task set ${id} --intent todo`);

      open(w, `verify-${id}`);
      await sleep(4000);
      expect(await intent(w, id)).toBe('verify');
      expect(await working(w, id)()).toBe(true);

      open(w, `answer-${id}`);
      await until('it to land', () => Promise.resolve(onMain(w).includes(`${id}.txt`)), 60_000);
      expect(await intent(w, id)).toBe('done');
      expect(await runs(w, id, 'verifier')).toHaveLength(1);
      expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('a request it commits: that check does not count, and both commits are checked', async () => {
      const { w, id, worker } = await checking();
      await w.capJson`run send ${worker} --text ${'also write the other file'}`;
      await until('the commit', async () => {
        const { items } = await w.capJson<{ items: unknown[] }>`task commits ${id}`;
        return items.length === 2;
      });
      expect(await runs(w, id, 'verifier')).toHaveLength(1);
      open(w, `verify-${id}`);
      await until(
        'both to land',
        () => Promise.resolve(onMain(w).includes(`${id}-also.txt`)),
        60_000,
      );
      expect(await runs(w, id, 'verifier')).toHaveLength(2);
      expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
