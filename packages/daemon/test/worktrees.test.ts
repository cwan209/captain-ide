import { execFileSync } from 'node:child_process';
import {
  chmodSync,
  existsSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { join } from 'node:path';
import { createCore, openDb } from '@captain/core';
import { CaptainError, type TaskId } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { safeArgs } from '../src/domains/git/git.ts';
import { Worktrees } from '../src/domains/git/index.ts';
import { quietLog, tmpHome, tmpRepo } from './helpers.ts';

const dirs: string[] = [];
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});

function setup(opts: { removed?: string[] } = {}) {
  const repo = tmpRepo();
  const home = tmpHome();
  dirs.push(repo, home);
  const core = createCore(openDb(':memory:'));
  const ctx = () => ({ actor: 'user' as const, now: new Date().toISOString() });
  const removed = opts.removed ?? [];
  const wts = new Worktrees({
    core,
    workspace: repo,
    worktreesDir: join(home, 'worktrees'),
    log: quietLog,
    onRemoved: (p) => {
      removed.push(p);
      return Promise.resolve();
    },
  });
  const task = (title: string): TaskId => core.cmd.tasks.create(ctx(), { title }).result.task.id;
  const git = (cwd: string, ...args: string[]) =>
    execFileSync('git', args, { cwd, stdio: 'pipe' }).toString().trim();
  return { repo, home, core, ctx, wts, task, git, removed };
}

describe('task worktrees (issue #58)', () => {
  test('one worktree per task, on captain/<task>, cut from main; ensure again reuses it', async () => {
    const { repo, wts, task, git, core } = setup();
    const t = task('a');
    const first = await wts.ensure(t);
    expect(first).toMatchObject({ branch: `captain/${t}`, created: true });
    expect(first.path.endsWith(`/worktrees/${t}`)).toBe(true);
    expect(git(first.path, 'rev-parse', '--abbrev-ref', 'HEAD')).toBe(`captain/${t}`);
    expect(first.baseSha).toBe(git(repo, 'rev-parse', 'main'));
    expect(core.query.worktrees.forTask(t)).toMatchObject({ path: first.path, removedAt: null });
    expect(await wts.ensure(t)).toMatchObject({ path: first.path, created: false });
  });

  test('commonDir: a worktree points at the main repository .git; outside a repo, undefined', async () => {
    const { repo, home, wts, task } = setup();
    const wt = await wts.ensure(task('a'));
    expect(await wts.commonDir(wt.path)).toBe(join(realpathSync(repo), '.git'));
    expect(await wts.commonDir(home)).toBeUndefined();
  });

  test('two tasks started together: separate trees, same file changed in each independently', async () => {
    const { wts, task } = setup();
    const [a, b] = [task('a'), task('b')];
    const [wa, wb, wa2] = await Promise.all([wts.ensure(a), wts.ensure(b), wts.ensure(a)]);
    expect(wa2.path).toBe(wa.path);
    writeFileSync(join(wa.path, 'README.md'), 'from a\n');
    writeFileSync(join(wb.path, 'README.md'), 'from b\n');
    expect(readFileSync(join(wa.path, 'README.md'), 'utf8')).toBe('from a\n');
    expect(readFileSync(join(wb.path, 'README.md'), 'utf8')).toBe('from b\n');
  });

  test('archive refuses a dirty worktree unless forced; the branch keeps committed work', async () => {
    const { repo, wts, task, git, core, ctx, removed } = setup();
    const t = task('a');
    const w = await wts.ensure(t);
    writeFileSync(join(w.path, 'work.txt'), 'done\n');
    git(w.path, 'add', 'work.txt');
    git(w.path, '-c', 'user.name=t', '-c', 'user.email=t@e', 'commit', '-q', '-m', 'work');
    writeFileSync(join(w.path, 'scratch.txt'), 'uncommitted\n');

    const state = await wts.inspect(t);
    expect(state.dirty).toEqual([{ path: w.path, files: ['scratch.txt'] }]);
    expect(state.unmerged).toEqual([`captain/${t}`]);
    expect(() => {
      Worktrees.refuseDirty(state, false);
    }).toThrow(CaptainError);

    expect(await wts.removeSubtree(state, true)).toBe(1);
    expect(existsSync(w.path)).toBe(false);
    expect(removed).toEqual([w.path]);
    expect(core.query.worktrees.forTask(t)?.removedAt).not.toBeNull();
    expect(git(repo, 'branch', '--list', `captain/${t}`)).toContain(`captain/${t}`);

    // Unarchived and run again: the same branch is checked out with its commit.
    core.cmd.tasks.archive(ctx(), { id: t });
    core.cmd.tasks.unarchive(ctx(), { id: t });
    const again = await wts.ensure(t);
    expect(again).toMatchObject({ created: true, baseSha: w.baseSha });
    expect(readFileSync(join(again.path, 'work.txt'), 'utf8')).toBe('done\n');
  });

  test('a worktree deleted by hand is recreated, not a dead end', async () => {
    const { wts, task } = setup();
    const t = task('a');
    const w = await wts.ensure(t);
    rmSync(w.path, { recursive: true, force: true });
    expect(await wts.ensure(t)).toMatchObject({ path: w.path, created: true });
    expect(existsSync(join(w.path, 'README.md'))).toBe(true);
  });

  test('a non-empty directory in the way is not deleted', async () => {
    const { wts, task } = setup();
    const t = task('a');
    mkdirSync(wts.pathFor(t), { recursive: true });
    writeFileSync(join(wts.pathFor(t), 'mine.txt'), 'x');
    await expect(wts.ensure(t)).rejects.toMatchObject({ code: 'conflict' });
    expect(existsSync(join(wts.pathFor(t), 'mine.txt'))).toBe(true);
  });

  test('a workspace that is not a repository is a clear validation error', async () => {
    const home = tmpHome();
    dirs.push(home);
    const core = createCore(openDb(':memory:'));
    const t = core.cmd.tasks.create(
      { actor: 'user', now: new Date().toISOString() },
      { title: 'a' },
    ).result.task.id;
    const wts = new Worktrees({
      core,
      workspace: home,
      worktreesDir: join(home, 'wt'),
      log: quietLog,
    });
    await expect(wts.ensure(t)).rejects.toMatchObject({ code: 'validation' });
  });

  test('repository hooks never run for the daemon (§22.5)', async () => {
    const { repo, wts, task } = setup();
    const marker = join(repo, '..', `hook-ran-${Date.now()}`);
    dirs.push(marker);
    const hook = join(repo, '.git', 'hooks', 'post-checkout');
    writeFileSync(hook, `#!/bin/sh\ntouch ${marker}\n`);
    chmodSync(hook, 0o755);
    await wts.ensure(task('a'));
    expect(existsSync(marker)).toBe(false);
    expect(safeArgs(['status'])).toEqual([
      '-c',
      'core.hooksPath=/dev/null',
      '-c',
      'core.fsmonitor=false',
      'status',
    ]);
  });

  test('orphan scan lists directories no task accounts for, and deletes nothing', async () => {
    const { wts, task, home } = setup();
    const w = await wts.ensure(task('a'));
    const stray = join(home, 'worktrees', 't_stray');
    mkdirSync(stray);
    expect(await wts.orphans()).toEqual([stray]);
    expect(existsSync(stray)).toBe(true);
    expect(existsSync(w.path)).toBe(true);
  });
});
