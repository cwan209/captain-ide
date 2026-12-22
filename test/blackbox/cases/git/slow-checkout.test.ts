// Exploratory G16 and D2 (12/22): git was killed after 30 s, also while it was writing files. A
// checkout that slow (Git LFS downloads, a very large repository) left half a worktree, and the
// task could never start again. Rust only: the TS daemon is frozen.
import { execFileSync } from 'node:child_process';
import { existsSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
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

    const landing = {
      agents: { worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
    };
    const lands = (w: World, task: Task) =>
      until('its work on main', () =>
        Promise.resolve(
          git(w.repo, 'rev-parse', 'main') === git(w.repo, 'rev-parse', `captain/${task.id}`),
        ),
      );
    const asks = async (w: World) =>
      (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;

    test.each(['kill9', 'stop'] as const)(
      'the daemon goes away while main is brought forward (%s): the next one lands the work',
      async (how) => {
        const w = await world(landing);
        writeFileSync(join(w.repo, '.gitattributes'), '*.txt filter=slow\n');
        git(w.repo, 'add', '-A');
        git(w.repo, '-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-q', '-m', 'files');
        git(w.repo, 'push', '-q', 'origin', 'HEAD');
        const before = git(w.repo, 'rev-parse', 'main');
        // Only landing writes a .txt into the person's checkout.
        git(w.repo, 'config', 'filter.slow.smudge', 'sleep 5; cat');
        const task = await newTask(w);
        await w.capJson`run start ${task.id}`;
        const lock = join(w.repo, '.git/index.lock');
        const note = join(w.home, 'git-in-progress');
        await until('the landing to begin', () =>
          Promise.resolve(
            existsSync(note) &&
              readdirSync(note).some((f) => f.startsWith('landing-') && f.endsWith('.pid')),
          ),
        );
        await w.daemon[how]();
        expect(git(w.repo, 'rev-parse', 'main')).toBe(before);
        git(w.repo, 'config', '--unset', 'filter.slow.smudge');
        await w.daemon.start();
        await lands(w, task);
        await until('git to be done', () => Promise.resolve(!existsSync(lock)));
        expect(git(w.repo, 'status', '--porcelain')).toBe('');
        expect(await asks(w)).toEqual([]);
        expect(readdirSync(note)).toEqual([]);
      },
    );

    // G36 (12/22): git looked for changes once, at the start, and wrote over later ones.
    test('a file the person makes while main is brought forward is theirs', async () => {
      const w = await world(landing);
      writeFileSync(join(w.repo, '.gitattributes'), '*.txt filter=slow\n');
      git(w.repo, 'add', '-A');
      git(w.repo, '-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-q', '-m', 'files');
      git(w.repo, 'push', '-q', 'origin', 'HEAD');
      const before = git(w.repo, 'rev-parse', 'main');
      git(w.repo, 'config', 'filter.slow.smudge', 'sleep 3; cat');
      const task = await newTask(w);
      await w.capJson`run start ${task.id}`;
      const note = join(w.home, 'git-in-progress');
      await until('the landing to begin', () =>
        Promise.resolve(
          existsSync(note) &&
            readdirSync(note).some((f) => f.startsWith('landing-') && f.endsWith('.pid')),
        ),
      );
      git(w.repo, 'config', '--unset', 'filter.slow.smudge');
      const mine = join(w.repo, `${task.id}.txt`);
      writeFileSync(mine, 'mine\n');
      await until('the card', async () => (await asks(w)).length > 0);
      expect((await asks(w))[0]?.body).toContain(`${task.id}.txt`);
      expect(readFileSync(mine, 'utf8')).toBe('mine\n');
      expect(git(w.repo, 'rev-parse', 'main')).toBe(before);
    });

    // D9 (12/22): git had written and staged everything by the time it found the lock.
    test('main cannot move: the checkout is as before, and the card says what git said', async () => {
      const w = await world(landing);
      writeFileSync(join(w.repo, '.git/refs/heads/main.lock'), '');
      const task = await newTask(w);
      await w.capJson`run start ${task.id}`;
      await until('the card', async () => (await asks(w)).length > 0);
      expect((await asks(w))[0]?.body).toContain('main.lock');
      expect(git(w.repo, 'status', '--porcelain')).toBe('');
    });
  },
);
