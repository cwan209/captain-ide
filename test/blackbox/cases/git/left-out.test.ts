// Exploratory D14 (12/22): a subtask with subtasks of its own conflicted with its parent's branch.
// The worker sent to resolve it was stopped as if the task had been split, and the tree landed on
// main without that group while everything showed done. Rust only: the TS daemon is frozen.
import { execFileSync } from 'node:child_process';
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { branchIn, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { node, sleep, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const start = (worker: string) =>
  world({
    agents: { worker, verifier: 'verify-pass', leader: 'idle' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1', CAPTAIN_SCHEDULER: '1' },
  });
const intent = async (w: World, id: string) => (await node(w, id)).intent;
const git = (w: World, ...args: string[]) =>
  execFileSync('git', args, { cwd: w.repo, encoding: 'utf8' });
const onMain = (w: World) => git(w, 'ls-tree', '--name-only', 'main').split('\n');

async function draft(w: World, title: string, parent?: string): Promise<string> {
  const { task } = await (parent === undefined
    ? w.capJson<{
        task: Task;
      }>`task new ${title} --phase draft --brief ${'all of it'} --acceptance ${'it exists'}`
    : w.capJson<{
        task: Task;
      }>`task new ${title} --parent ${parent} --phase draft --brief ${'write shared.txt'} --acceptance ${'it exists'}`);
  return task.id;
}

describe.skipIf(!realDaemonAvailable())(
  'finished work a tree does not have',
  { timeout: 180_000 },
  () => {
    test('a group that conflicts gets a worker, and lands with its tree', async () => {
      const w = await start('conflict-task');
      const root = await draft(w, 'Tree');
      const leaf = await draft(w, 'Leaf', root);
      const group = await draft(w, 'Group', root);
      const part = await draft(w, 'Part', group);
      await w.capJson`plan approve ${root} --expect-version 0`;
      await until(
        'the tree to land',
        () => Promise.resolve(onMain(w).includes('shared.txt')),
        120_000,
      );
      expect(git(w, 'show', 'main:shared.txt')).toContain(leaf);
      for (const id of [part, group, leaf]) {
        expect(git(w, 'branch', '--contains', branchIn(w.repo, id), '--list', 'main')).toContain(
          'main',
        );
      }
      expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('a conflict nobody resolves stops the tree, with a card for the person', async () => {
      const w = await start('conflict-ignored');
      const root = await draft(w, 'Tree');
      await draft(w, 'First', root);
      await draft(w, 'Second', root);
      await w.capJson`plan approve ${root} --expect-version 0`;
      const cards = async () =>
        (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.filter(
          (a) => a.taskId === root && a.kind === 'stuck',
        );
      await until('the card', async () => (await cards()).length > 0, 120_000);
      const [card] = await cards();
      expect(card).toMatchObject({ routeTo: 'user' });
      expect(card?.body).toMatch(/^Not verified: "Tree" would go out without finished work: /);
      await sleep(2000);
      expect(await intent(w, root)).toBe('verify');
      expect(onMain(w)).not.toContain('shared.txt');
      expect(await cards()).toHaveLength(1);

      // Merged by hand, as the card says: it is verified and lands.
      const missing = /branch (captain\/\S+)\)/.exec(card?.body ?? '')?.[1] ?? '';
      const cwd = `${w.home}/worktrees/${root}`;
      const me = ['-c', 'user.name=t', '-c', 'user.email=t@example.com'];
      execFileSync('git', [...me, 'merge', '-q', '-X', 'ours', '--no-edit', missing], { cwd });
      await w.capJson`task verify ${root}`;
      await until('it to land', () => Promise.resolve(onMain(w).includes('shared.txt')));
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
