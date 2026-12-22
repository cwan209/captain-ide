// Exploratory G16 and D2 (12/22): git was killed after 30 s, also while it was writing files. A
// checkout that slow (Git LFS downloads, a very large repository) left half a worktree, and the
// task could never start again. Rust only: the TS daemon is frozen.
import { execFileSync } from 'node:child_process';
import { existsSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 50));
  }
}

const git = (cwd: string, ...args: string[]) =>
  execFileSync('git', args, { cwd, encoding: 'utf8' }).trim();

const FILES = 8;

/** Every checkout of the repository takes `FILES` * 0.3 s, as an LFS download would. */
function slowDown(w: World): void {
  writeFileSync(join(w.repo, '.gitattributes'), '*.bin filter=slow\n');
  for (let i = 0; i < FILES; i++) writeFileSync(join(w.repo, `f${String(i)}.bin`), 'x\n');
  git(w.repo, 'add', '-A');
  git(w.repo, '-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-q', '-m', 'files');
  git(w.repo, 'push', '-q', 'origin', 'HEAD');
  git(w.repo, 'config', 'filter.slow.smudge', 'sleep 0.3; cat');
}

const newTask = async (w: World) =>
  (
    await w.capJson<{
      task: Task;
    }>`task new Files --phase approved --brief ${'write a file'} --acceptance ok`
  ).task;

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a slow checkout',
  { timeout: 120_000 },
  () => {
    test.each(['kill9', 'stop'] as const)(
      'the daemon goes away while a worktree is made (%s): the task starts afterwards',
      async (how) => {
        const w = await world({ agents: { worker: 'commit-task' } });
        slowDown(w);
        const task = await newTask(w);
        const dir = join(w.home, 'worktrees', task.id);
        const first = w.cap`run start ${task.id}`;
        await until('the checkout to begin', () =>
          Promise.resolve(existsSync(join(dir, 'f1.bin'))),
        );
        await w.daemon[how]();
        await first;
        await w.daemon.start();
        const live = (await w.capJson<{ items: Run[] }>`run list`).items.some(
          (r) => r.taskId === task.id && r.endedAt === null,
        );
        if (!live) await w.capJson`run start ${task.id}`;
        await until(
          'its work',
          async () =>
            (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent === 'verify',
        );
        for (let i = 0; i < FILES; i++)
          expect(existsSync(join(dir, `f${String(i)}.bin`))).toBe(true);
        expect(git(dir, 'show', '--format=', '--name-only')).toBe(`${task.id}.txt`);
        expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
      },
    );

    test('one that never ends is given up, leaves nothing, and can be started again', async () => {
      const w = await world({
        agents: { worker: 'commit-task' },
        env: { CAPTAIN_GIT_WRITE_TIMEOUT_S: '2' },
      });
      slowDown(w);
      git(w.repo, 'config', 'filter.slow.smudge', 'sleep 600');
      const task = await newTask(w);
      const r = await w.cap`run start ${task.id}`;
      expect(r.code).not.toBe(0);
      expect(r.stderr + r.stdout).toContain('took too long');
      expect(existsSync(join(w.home, 'worktrees', task.id))).toBe(false);
      git(w.repo, 'config', 'filter.slow.smudge', 'cat');
      await w.capJson`run start ${task.id}`;
    });
  },
);
