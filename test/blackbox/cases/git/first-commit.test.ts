// A new project has no commit yet, and its first task failed with "make a first commit" (12/25).
import { execFileSync } from 'node:child_process';
import { readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())(
  'a repository without a commit',
  { timeout: 120_000 },
  () => {
    test("its first task runs and lands, and the person's file stays as it is", async () => {
      const w = await world({
        agents: { worker: 'commit-task', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
      });
      const git = (...args: string[]) =>
        execFileSync('git', args, { cwd: w.repo, encoding: 'utf8' }).trim();
      rmSync(join(w.repo, '.git'), { recursive: true });
      git('init', '-q', '-b', 'main');
      writeFileSync(join(w.repo, 'notes.md'), 'mine\n');

      const { task } = await w.capJson<{
        task: Task;
      }>`task new First --phase approved --brief ${'write a file'} --acceptance ${'file exists'}`;
      await w.capJson`run start ${task.id}`;
      const end = Date.now() + 60_000;
      while (!git('ls-tree', '--name-only', 'main').includes(`${task.id}.txt`)) {
        if (Date.now() > end) throw new Error('timed out waiting for the work on main');
        await new Promise((r) => setTimeout(r, 250));
      }
      expect(git('log', '--format=%s', '--reverse', 'main').split('\n')[0]).toBe('Initial commit');
      expect(readFileSync(join(w.repo, 'notes.md'), 'utf8')).toBe('mine\n');
      expect(git('ls-files', '--others')).toContain('notes.md');
      expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
    });
  },
);
