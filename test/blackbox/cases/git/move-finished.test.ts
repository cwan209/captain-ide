// Exploratory D20 (12/22): a finished subtask moved under another task showed done there while the
// new parent's branch had none of its commits. Rust only: the TS daemon is frozen.
import { execFileSync } from 'node:child_process';
import { existsSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { node, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const git = (cwd: string, ...args: string[]) =>
  execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.com', ...args], {
    cwd,
    encoding: 'utf8',
  });

/** Starts and stops an agent, which leaves the task with a worktree. */
async function visit(w: World, id: string): Promise<string> {
  const { run } = await w.capJson<{ run: Run }>`run start ${id}`;
  await w.capJson`wait --any ${run.id}:working,idle --timeout 60s`;
  await w.cap`run stop ${run.id} --yes`;
  await w.capJson`wait --any ${run.id}:killed,exited --timeout 30s`;
  return run.cwd;
}

async function started() {
  const w = await world({
    agents: { worker: 'idle', leader: 'idle', verifier: 'verify-pass' },
    env: { CAPTAIN_AUTO_PR: '1' },
  });
  const make = async (title: string) =>
    (
      await w.capJson<{
        task: Task;
      }>`task new ${title} --phase approved --brief ${'b'} --acceptance ${'a'}`
    ).task.id;
  const from = await make('Old home');
  const to = await make('New home');
  const { task: kid } = await w.capJson<{
    task: Task;
  }>`task new ${'Kid'} --parent ${from} --phase approved --brief ${'b'} --acceptance ${'a'}`;
  const cwd = await visit(w, kid.id);
  writeFileSync(join(cwd, 'kid.txt'), 'k\n');
  git(cwd, 'add', '.');
  git(cwd, 'commit', '-q', '-m', 'kid');
  const set = async (id: string, intent: string) =>
    w.capJson`task set ${id} --intent ${intent} --expect-version ${(await node(w, id)).version}`;
  await set(kid.id, 'done');
  const move = async () =>
    w.capJson`task move ${kid.id} ${to} --expect-version ${(await node(w, kid.id)).version}`;
  return { w, to, set, move };
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a finished subtask moved under another task',
  { timeout: 120_000 },
  () => {
    test('brings its work along', async () => {
      const { w, to, move } = await started();
      const cwd = await visit(w, to);
      await move();
      await until('its work', () => Promise.resolve(existsSync(join(cwd, 'kid.txt'))));
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('does so too when the new parent starts later', async () => {
      const { w, to, move } = await started();
      await move();
      await visit(w, to);
      await w.capJson`task verify ${to}`;
      await until('it to land', () =>
        Promise.resolve(git(w.repo, 'ls-tree', '--name-only', 'main').includes('kid.txt')),
      );
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('gives a card when the new parent is already finished', async () => {
      const { w, to, set, move } = await started();
      await visit(w, to);
      await set(to, 'done');
      await move();
      const cards = async () => (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
      await until('the card', async () => (await cards()).some((a) => a.taskId === to));
      expect((await cards()).find((a) => a.taskId === to)?.body).toContain(
        '"Kid" was moved under "New home", which was already finished',
      );
    });
  },
);
