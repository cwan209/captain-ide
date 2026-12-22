// Exploratory X1 and X2 (12/22): what changes while a task is being verified counts. A subtask added
// during its parent's check ran, passed and stayed on the parent's branch, because the parent had
// passed and landed on main without it; a task set back to todo during its check became done and
// landed. Rust only: the TS daemon is frozen.
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { child, node, setIntent, sleep, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const start = (worker: string) =>
  world({
    agents: { worker, verifier: 'verify-gated', leader: 'idle' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1', CAPTAIN_SCHEDULER: '1' },
  });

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

async function running(w: World, title: string): Promise<string> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${title} --phase approved --brief ${'write a file'} --acceptance ${'file exists'}`;
  await w.capJson<{ run: Run }>`run start ${task.id}`;
  return task.id;
}

const checked = (w: World, id: string, n = 1) =>
  until(`${id} being checked`, async () => (await runs(w, id, 'verifier')).length === n, 60_000);

/** The whole tree is verified again after its new subtask, and both land. */
async function landsWhole(w: World, id: string, kid: string, checks: number): Promise<void> {
  await checked(w, kid);
  expect(await intent(w, id)).toBe('todo');
  expect(onMain(w)).not.toContain(`${id}.txt`);
  open(w, `verify-${kid}`);
  await until('the subtask to be done', async () => (await intent(w, kid)) === 'done');
  open(w, `verify-${id}`);
  await until('the tree to be done', async () => (await intent(w, id)) === 'done', 60_000);
  await until('the tree to land', () => Promise.resolve(onMain(w).includes(`${id}.txt`)));
  expect(onMain(w)).toContain(`${kid}.txt`);
  expect(await runs(w, id, 'verifier')).toHaveLength(checks);
  expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
  expect((await checkInvariants(w)).violations).toEqual([]);
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a task that changes while it is verified',
  { timeout: 180_000 },
  () => {
    test('a subtask added during the check lands with its parent', async () => {
      const w = await start('commit-task');
      const id = await running(w, 'Parent');
      await checked(w, id);
      const kid = (await child(w, id, 'Late')).id;
      expect(await intent(w, id)).toBe('todo');
      await landsWhole(w, id, kid, 2);
    });

    test('a subtask added while the worker finishes lands with its parent', async () => {
      const w = await start('gated-commit');
      const id = await running(w, 'Parent');
      await until(
        'the commit',
        async () =>
          (await w.capJson<{ items: unknown[] }>`task commits ${id}`).items.length > 0 ||
          (await runs(w, id, 'worker')).some((r) => r.state === 'working'),
      );
      await sleep(1500);
      const kid = (await child(w, id, 'Late')).id;
      open(w, id);
      open(w, kid);
      await landsWhole(w, id, kid, 1);
    });

    test('set back to todo during the check: it stays todo and nothing lands', async () => {
      const w = await start('commit-task');
      const id = await running(w, 'Not yet');
      await checked(w, id);
      await setIntent(w, id, 'todo');
      open(w, `verify-${id}`);
      await until('the verifier to stop', async () =>
        (await runs(w, id, 'verifier')).every((r) => ['exited', 'killed'].includes(r.state)),
      );
      await sleep(3000);
      expect(await intent(w, id)).toBe('todo');
      expect(onMain(w)).not.toContain(`${id}.txt`);
      expect(await runs(w, id, 'verifier')).toHaveLength(1);
      expect((await checkInvariants(w)).violations).toEqual([]);

      // Still theirs to finish: checked again, it lands.
      await w.capJson`task verify ${id}`;
      await until('it to land', () => Promise.resolve(onMain(w).includes(`${id}.txt`)));
      expect(await intent(w, id)).toBe('done');
    });
  },
);
