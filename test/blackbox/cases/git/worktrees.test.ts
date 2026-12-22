// Issue #58: one git worktree per task, used as the run's cwd; archive keeps uncommitted work.
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

const git = (cwd: string, ...args: string[]) =>
  execFileSync('git', args, { cwd, stdio: 'pipe' }).toString().trim();

const ME = ['-c', 'user.name=t', '-c', 'user.email=t@example.com'];

describe.skipIf(!realDaemonAvailable())('git: a worktree per task', () => {
  test('two tasks at once edit the same file, each in its own worktree and branch', async () => {
    const w = await world({ agents: { worker: 'edit-readme' } });
    const a = (await w.capJson<{ task: Task }>`task new ${'A'}`).task;
    const b = (await w.capJson<{ task: Task }>`task new ${'B'}`).task;
    const [ra, rb] = await Promise.all([
      w.capJson<{ run: Run }>`run start ${a.id}`,
      w.capJson<{ run: Run }>`run start ${b.id}`,
    ]);
    expect(ra.run.cwd).toBe(join(w.home, 'worktrees', a.id));
    expect(rb.run.cwd).toBe(join(w.home, 'worktrees', b.id));
    for (const r of [ra.run, rb.run]) {
      const waited = await w.capJson<{ outcome: string }>`wait --any ${r.id}:idle --timeout 60s`;
      expect(waited.outcome).toBe('met');
    }
    for (const [t, r] of [
      [a, ra.run],
      [b, rb.run],
    ] as const) {
      expect(readFileSync(join(r.cwd, 'README.md'), 'utf8').trim()).toBe(t.id);
      expect(git(r.cwd, 'rev-parse', '--abbrev-ref', 'HEAD')).toBe(`captain/${t.id}`);
      expect(git(w.repo, 'show', `captain/${t.id}:README.md`)).toBe(t.id);
    }
    // The person's own checkout is untouched.
    expect(readFileSync(join(w.repo, 'README.md'), 'utf8')).toBe('# test repo\n');
    for (const r of [ra.run, rb.run]) await w.cap`run stop ${r.id} --yes`;
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('archive --force drops uncommitted changes with the worktree; the branch stays', async () => {
    const w = await world({ agents: { worker: 'edit-readme' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'A'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
    await w.cap`run stop ${run.id} --yes`;
    await w.capJson`wait --any ${run.id}:killed,exited --timeout 30s`;

    const forced = await w.capJson<{
      archived: number;
      worktreesRemoved: number;
    }>`task archive ${task.id} --force`;
    expect(forced).toEqual({ archived: 1, worktreesRemoved: 1 });
    expect(existsSync(run.cwd)).toBe(false);
    expect(git(w.repo, 'show', `captain/${task.id}:README.md`)).toBe(task.id);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  // Exploratory G38 (12/22): git's own "cannot lock ref" was all the person got.
  test.skipIf(IMPL !== 'rust')(
    'a branch named captain: the start says to rename it, and then works',
    async () => {
      const w = await world({ agents: { worker: 'edit-readme' } });
      git(w.repo, 'branch', 'captain');
      const { task } = await w.capJson<{ task: Task }>`task new ${'A'}`;
      const refused = await w.cap`run start ${task.id}`;
      expect(refused.code).not.toBe(0);
      expect(refused.stdout + refused.stderr).toContain('branch -m captain <new name>');
      git(w.repo, 'branch', '-m', 'captain', 'mine');
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
      expect(git(run.cwd, 'rev-parse', '--abbrev-ref', 'HEAD')).toBe(`captain/${task.id}`);
      await w.cap`run stop ${run.id} --yes`;
    },
  );

  // Luke 12/22: the refusal ("1 worktree(s) have uncommitted changes … pass --force") left him
  // stuck in the app. Rust daemon only: the TS packages are frozen.
  test.skipIf(IMPL !== 'rust')(
    'archive keeps uncommitted changes, unarchive brings them back, delete refuses to lose them',
    async () => {
      const w = await world({ agents: { worker: 'edit-readme' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'A'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
      await w.cap`run stop ${run.id} --yes`;
      await w.capJson`wait --any ${run.id}:killed,exited --timeout 30s`;
      const scratch = join(run.cwd, 'scratch.txt');
      const text = readFileSync(scratch, 'utf8');

      const archived = await w.capJson<{ archived: number }>`task archive ${task.id}`;
      expect(archived.archived).toBe(1);
      expect(existsSync(run.cwd)).toBe(false);
      // Not on the branch: it would go out with the next push.
      expect(git(w.repo, 'ls-tree', '--name-only', `captain/${task.id}`)).not.toContain('scratch');

      const refused = await w.cap`task delete ${task.id} --yes`;
      expect(refused.code).toBe(5);
      expect(refused.stdout + refused.stderr).toContain('uncommitted');

      await w.capJson`task unarchive ${task.id}`;
      await expect.poll(() => existsSync(scratch), { timeout: 20_000 }).toBe(true);
      expect(readFileSync(scratch, 'utf8')).toBe(text);
      expect(git(run.cwd, 'status', '--porcelain')).toContain('?? scratch.txt');
      expect((await checkInvariants(w)).violations).toEqual([]);
    },
  );
  // Exploratory G4 (12/22): a submodule's repository lives inside the task's worktree, so archiving
  // deleted the only copy of a commit main already pointed at. Rust daemon only.
  test.skipIf(IMPL !== 'rust')(
    'archive and delete refuse to lose unpushed commits of a submodule',
    async () => {
      const w = await world({ agents: { worker: 'idle' } });
      const local = ['-c', 'protocol.file.allow=always'];
      const lib = join(dirname(w.home), 'lib-origin');
      git(w.repo, 'clone', '-q', '--bare', w.repo, lib);
      git(w.repo, ...local, 'submodule', 'add', '-q', lib, 'lib');
      git(w.repo, ...ME, 'commit', '-q', '-m', 'add lib');
      const { task } = await w.capJson<{ task: Task }>`task new ${'Bump lib'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:working,idle --timeout 60s`;
      await w.cap`run stop ${run.id} --yes`;
      await w.capJson`wait --any ${run.id}:killed,exited --timeout 30s`;
      git(run.cwd, ...local, 'submodule', 'update', '-q', '--init');
      const sub = join(run.cwd, 'lib');
      git(sub, ...ME, 'commit', '-q', '--allow-empty', '-m', 'work in lib');
      git(run.cwd, 'add', 'lib');
      git(run.cwd, ...ME, 'commit', '-q', '-m', 'bump lib');
      expect(git(run.cwd, 'status', '--porcelain')).toBe('');

      for (const refused of [
        await w.cap`task archive ${task.id}`,
        await w.cap`task delete ${task.id} --yes`,
      ]) {
        expect(refused.code).toBe(5);
        expect(refused.stdout + refused.stderr).toContain('not pushed');
      }
      expect(existsSync(sub)).toBe(true);

      git(sub, 'push', '-q', 'origin', 'HEAD:refs/heads/work');
      expect(await w.capJson`task archive ${task.id}`).toEqual({
        archived: 1,
        worktreesRemoved: 1,
      });
      expect((await checkInvariants(w)).violations).toEqual([]);
    },
  );
  // Rust daemon only: the TS packages are frozen.
  test.skipIf(IMPL !== 'rust')(
    'archive ignores untracked build caches like __pycache__ (#253)',
    async () => {
      const w = await world({ agents: { worker: 'pycache-task' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Python'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
      await w.cap`run stop ${run.id} --yes`;
      await w.capJson`wait --any ${run.id}:killed,exited --timeout 30s`;
      expect(existsSync(join(run.cwd, 'src/__pycache__/wc.cpython-312.pyc'))).toBe(true);

      const archived = await w.capJson<{
        archived: number;
        worktreesRemoved: number;
      }>`task archive ${task.id}`;
      expect(archived).toEqual({ archived: 1, worktreesRemoved: 1 });
      expect(existsSync(run.cwd)).toBe(false);
      expect(git(w.repo, 'show', `captain/${task.id}:src/wc.py`)).toBe("print('hi')");
      expect((await checkInvariants(w)).violations).toEqual([]);
    },
  );
  // 12/19, Luke's live install: a plain `task delete` ran `git branch -D` on a merged branch in
  // his repo, it failed, and the delete left a cleanup job needing attention. Branches are the
  // person's: only --delete-branches touches them, merged or not.
  test.skipIf(IMPL !== 'rust')(
    'delete leaves every branch alone without --delete-branches',
    async () => {
      const w = await world({ agents: { worker: 'idle' } });
      const branchOf = (id: string) => git(w.repo, 'branch', '--list', `captain/${id}`);
      const ids: string[] = [];
      for (const title of ['Kept', 'Dropped']) {
        const { task } = await w.capJson<{ task: Task }>`task new ${title}`;
        const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
        await w.capJson`wait --any ${run.id}:working,idle --timeout 30s`;
        await w.cap`run stop ${run.id} --yes`;
        await w.capJson`wait --any ${run.id}:killed,exited --timeout 30s`;
        ids.push(task.id);
      }
      const [kept = '', dropped = ''] = ids;
      // No commits beyond main: merged.
      expect(branchOf(kept)).toContain(`captain/${kept}`);
      await w.capJson`task delete ${kept} --yes`;
      expect(branchOf(kept)).toContain(`captain/${kept}`);
      await w.capJson`task delete ${dropped} --yes --delete-branches`;
      expect(branchOf(dropped)).toBe('');
      expect((await checkInvariants(w)).violations).toEqual([]);
    },
  );
});
