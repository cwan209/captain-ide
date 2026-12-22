// Exploratory P29 (12/22): a daemon killed in the middle of a pick left the variant's directory
// moved and the trial not knowing. Picking again was refused, and a card offered to delete the code
// that had passed. The kill is staged: the daemon is down, git is put where the pick had got to.
// Rust only: the TS daemon is frozen.
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

/** Git with no GIT_* from the caller: a hook's GIT_DIR must never point this at the real repo. */
function git(cwd: string, ...args: string[]): string {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([k]) => !k.startsWith('GIT_')),
  ) as Record<string, string>;
  return execFileSync('git', args, { cwd, stdio: 'pipe', env }).toString().trim();
}

async function doneTrial(w: World): Promise<{ task: Task; id: string }> {
  writeFileSync(
    join(w.home, 'config.json'),
    JSON.stringify({ verify: { commands: ['test -f work.txt'] } }),
  );
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'Add a greeting'} --brief ${'write work.txt'} --acceptance ${'work.txt exists'} --phase approved`;
  const started = await w.capJson<{
    trial: { id: string } | null;
  }>`trial start ${task.id} --variants ${'sonnet:medium,haiku:high'} --budget ${'2'} --verifier ${'opus'}`;
  const id = started.trial?.id ?? '';
  const end = Date.now() + 120_000;
  while ((await w.capJson<{ state: string }>`trial show ${id}`).state !== 'done') {
    if (Date.now() > end) throw new Error(`trial ${id} never finished`);
    await new Promise((r) => setTimeout(r, 250));
  }
  return { task, id };
}

/** What the daemon notes before a pick's first change. */
function inFlight(w: World, taskId: string, trialId: string, variant: number, reason: string) {
  writeFileSync(
    join(w.home, 'pick-in-flight.json'),
    JSON.stringify({ [taskId]: { trialId, variant, reason, actor: 'user' } }),
  );
}

async function expectPicked(w: World, task: Task, id: string, variant: number): Promise<void> {
  const own = join(w.home, 'worktrees', task.id);
  const shown = await w.capJson<{ state: string; pickedVariant: number }>`trial show ${id}`;
  expect(shown).toMatchObject({ state: 'picked', pickedVariant: variant });
  const t = (await w.capJson<{ task: Task }>`task get ${task.id}`).task;
  expect(t.intent).toBe('done');
  expect(git(own, 'branch', '--show-current')).toBe(`captain/${task.id}`);
  expect(readFileSync(join(own, 'work.txt'), 'utf8')).toContain(task.id);
  // The commits are the picked variant's, and `task commits` can still read the directory.
  const commits = await w.capJson<{
    items: { sha: string; runId: string | null }[];
  }>`task commits ${task.id}`;
  expect(commits.items.map((c) => c.sha)).toContain(git(own, 'rev-parse', 'HEAD'));
  expect(commits.items.every((c) => c.runId === t.pickedRunId)).toBe(true);
  // The other variant's branch stays for a change of mind; its directory goes.
  const other = `captain/${task.id}-try-${String(3 - variant)}`;
  expect(git(w.repo, 'branch', '--list', other)).not.toBe('');
  expect(existsSync(`${own}-try-1`)).toBe(false);
  expect(existsSync(`${own}-try-2`)).toBe(false);
  expect((await w.capJson<{ worktrees: string[] }>`orphans list`).worktrees).toEqual([]);
  expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
}

const opts = { agents: { worker: 'trial-work', verifier: 'verify-pass' } };

/** The git steps of a first pick of variant 1, in order. */
function firstPick(w: World, taskId: string): (() => void)[] {
  const own = join(w.home, 'worktrees', taskId);
  return [
    () => void git(w.repo, 'worktree', 'move', `${own}-try-1`, own),
    () => void git(w.repo, 'branch', '-m', `captain/${taskId}-try-1`, `captain/${taskId}`),
  ];
}

/** The git steps of a change from variant 2 to variant 1, in order. */
function secondPick(w: World, taskId: string): (() => void)[] {
  const own = join(w.home, 'worktrees', taskId);
  return [
    () => void git(w.repo, 'branch', '-m', `captain/${taskId}`, `captain/${taskId}-try-2`),
    () => void git(w.repo, 'worktree', 'remove', own),
    () => void git(w.repo, 'worktree', 'add', own, `captain/${taskId}-try-1`),
    () => void git(w.repo, 'branch', '-m', `captain/${taskId}-try-1`, `captain/${taskId}`),
  ];
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a daemon killed in the middle of a pick',
  { timeout: 240_000 },
  () => {
    test.each([0, 1, 2])('finishes a first pick after %i git steps', async (n) => {
      const w = await world(opts);
      const { task, id } = await doneTrial(w);
      await w.daemon.kill9();
      inFlight(w, task.id, id, 1, 'passed');
      for (const step of firstPick(w, task.id).slice(0, n)) step();
      await w.daemon.start();
      await expectPicked(w, task, id, 1);
      // Done once: the next restart finds nothing to do.
      const verdicts = async () =>
        (await w.capJson<{ items: unknown[] }>`verdict list ${task.id}`).items.length;
      const before = await verdicts();
      await w.daemon.kill9();
      await w.daemon.start();
      expect(await verdicts()).toBe(before);
    });

    test.each([1, 2])('without the note, picks again after %i git steps', async (n) => {
      // What the version before left behind.
      const w = await world(opts);
      const { task, id } = await doneTrial(w);
      await w.daemon.kill9();
      for (const step of firstPick(w, task.id).slice(0, n)) step();
      await w.daemon.start();
      expect((await w.capJson<{ worktrees: string[] }>`orphans list`).worktrees).toEqual([]);
      await w.capJson`trial pick ${id} --variant ${'1'} --reason ${'passed'}`;
      await expectPicked(w, task, id, 1);
    });

    test.each([0, 1, 2, 3, 4])('finishes a changed pick after %i git steps', async (n) => {
      const w = await world(opts);
      const { task, id } = await doneTrial(w);
      await w.capJson`trial pick ${id} --variant ${'2'} --reason ${'cheapest'}`;
      await w.daemon.kill9();
      inFlight(w, task.id, id, 1, 'second thoughts');
      for (const step of secondPick(w, task.id).slice(0, n)) step();
      await w.daemon.start();
      await expectPicked(w, task, id, 1);
    });

    test('delivers the work of a pick it finished', async () => {
      const w = await world({ ...opts, env: { CAPTAIN_AUTO_PR: '1' } });
      git(w.repo, 'remote', 'remove', 'origin');
      const { task, id } = await doneTrial(w);
      await w.daemon.kill9();
      inFlight(w, task.id, id, 1, 'passed');
      for (const step of firstPick(w, task.id)) step();
      await w.daemon.start();
      const end = Date.now() + 30_000;
      while (!git(w.repo, 'ls-tree', '--name-only', 'main').includes('work.txt')) {
        if (Date.now() > end) throw new Error('the picked work never landed on main');
        await new Promise((r) => setTimeout(r, 250));
      }
      await expectPicked(w, task, id, 1);
    });

    test('a pick that can no longer be finished says so on a card', async () => {
      const w = await world(opts);
      const { task, id } = await doneTrial(w);
      await w.daemon.kill9();
      inFlight(w, task.id, id, 1, 'passed');
      const own = join(w.home, 'worktrees', task.id);
      git(w.repo, 'worktree', 'remove', '--force', `${own}-try-1`);
      git(w.repo, 'branch', '-D', `captain/${task.id}-try-1`);
      await w.daemon.start();
      const asks = (await w.capJson<{ items: Ask[] }>`ask list`).items;
      expect(asks.map((a) => a.body).join('\n')).toContain('Captain stopped while variant 1');
      expect((await w.capJson<{ state: string }>`trial show ${id}`).state).toBe('done');
      await w.capJson`trial pick ${id} --variant ${'2'} --reason ${'the other one'}`;
    });
  },
);
