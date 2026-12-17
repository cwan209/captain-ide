import { execFileSync } from 'node:child_process';
import { mkdtempSync, realpathSync, renameSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { createCore, openDb } from '@captain/core';
import { CaptainError, type TaskId } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { branchTarget, Worktrees } from '../src/domains/git/index.ts';
import { quietLog, tmpHome, tmpRepo } from './helpers.ts';

const dirs: string[] = [];
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});

const git = (cwd: string, ...args: string[]) =>
  execFileSync('git', args, { cwd, stdio: 'pipe' }).toString().trim();

/** A workspace that is not a repository, holding two repositories and a bare one (Luke's ~/repos). */
function setup() {
  const ws = mkdtempSync('/tmp/cpt-repos-');
  const home = tmpHome();
  dirs.push(ws, home);
  for (const name of ['alpha', 'beta']) renameSync(tmpRepo(), join(ws, name));
  git(ws, 'clone', '-q', '--bare', join(ws, 'alpha'), join(ws, 'gamma.git'));
  const core = createCore(openDb(':memory:'));
  const ctx = () => ({ actor: 'user' as const, now: new Date().toISOString() });
  const wts = new Worktrees({
    core,
    workspace: ws,
    worktreesDir: join(home, 'worktrees'),
    log: quietLog,
  });
  const task = (title: string, p: { repo?: string; parentId?: string } = {}): TaskId =>
    core.cmd.tasks.create(ctx(), { title, ...p }).result.task.id;
  return { ws: realpathSync(ws), core, ctx, wts, task };
}

describe('a workspace of several repositories (§15.1)', () => {
  test('each tree works in its own repository; subtasks follow their tree', async () => {
    const { ws, wts, task, core } = setup();
    const a = task('in alpha', { repo: 'alpha' });
    const b = task('in beta', { repo: join(ws, 'beta') });
    const a1 = task('under alpha', { parentId: a });
    const wa1 = await wts.ensure(a1);
    const wb = await wts.ensure(b);
    expect(await wts.commonDir(wa1.path)).toBe(join(ws, 'alpha', '.git'));
    expect(await wts.commonDir(wb.path)).toBe(join(ws, 'beta', '.git'));
    expect(core.query.worktrees.forTask(a1)?.repo).toBe(join(ws, 'alpha'));
    // The subtask's branch is cut from its parent's, in the same repository.
    expect(git(join(ws, 'alpha'), 'branch', '--list', 'captain/*')).toContain(`captain/${a}`);
    expect(git(join(ws, 'beta'), 'branch', '--list', 'captain/*')).not.toContain(`captain/${a}`);
  });

  test('a bare repository hosts worktrees too', async () => {
    const { ws, wts, task } = setup();
    const g = task('in gamma', { repo: 'gamma.git' });
    const wt = await wts.ensure(g);
    expect(git(wt.path, 'rev-parse', '--abbrev-ref', 'HEAD')).toBe(`captain/${g}`);
    expect(await wts.commonDir(wt.path)).toBe(join(ws, 'gamma.git'));
  });

  test('no repo on a tree in a workspace that is not one: a clear error naming the fix', async () => {
    const { wts, task } = setup();
    const t = task('nowhere');
    const err = await wts.ensure(t).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(CaptainError);
    expect((err as CaptainError).hint).toContain('--repo');
    await expect(wts.resolveRepo('missing')).rejects.toThrow(/is not a git repository/);
  });

  test('branch cleanup items name their repository', async () => {
    const { ws, wts, task } = setup();
    const t = task('in beta', { repo: 'beta' });
    const wt = await wts.ensure(t);
    const state = await wts.inspect(t);
    expect(state.repo).toBe(join(ws, 'beta'));
    await wts.remove(wt.path, { force: true });
    await wts.deleteBranch(branchTarget(state.repo, wt.branch));
    expect(git(join(ws, 'beta'), 'branch', '--list', wt.branch)).toBe('');
  });

  test('core: repo is the top-level task’s, fixed once its tree has a worktree', async () => {
    const { wts, task, core, ctx } = setup();
    const a = task('in alpha', { repo: 'alpha' });
    expect(() => core.cmd.tasks.create(ctx(), { title: 'x', parentId: a, repo: 'beta' })).toThrow(
      /top-level/,
    );
    const a1 = task('under alpha', { parentId: a });
    expect(core.query.tasks.get({ id: a1 }).task.repo).toBeNull();
    const v = core.query.tasks.get({ id: a }).task.version;
    core.cmd.tasks.update(ctx(), { id: a, expectVersion: v, patch: { repo: 'beta' } });
    await wts.ensure(a1);
    const v2 = core.query.tasks.get({ id: a }).task.version;
    expect(() =>
      core.cmd.tasks.update(ctx(), { id: a, expectVersion: v2, patch: { repo: 'alpha' } }),
    ).toThrow(/already has worktrees/);
    // Moving the started subtask out keeps its repository.
    const v3 = core.query.tasks.get({ id: a1 }).task.version;
    const moved = core.cmd.tasks.move(ctx(), { id: a1, expectVersion: v3, newParentId: null });
    expect(moved.result.task.repo).toBe('beta');
  });
});
