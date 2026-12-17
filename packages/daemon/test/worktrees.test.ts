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

  test('verifier guard (#175, #177): an append to an already-dirty file changes the state; restore undoes only clean files', async () => {
    const { wts, task } = setup();
    const t = task('a');
    const { path } = await wts.ensure(t);
    const place = await wts.place(t);
    writeFileSync(join(path, 'work.txt'), 'worker draft\n');
    const before = await wts.stateOf(place);
    expect(await wts.stateOf(place)).toBe(before);
    // Same porcelain line (`??`) before and after: only the content hash tells.
    writeFileSync(join(path, 'work.txt'), 'worker draft\nverifier was here\n');
    const after = await wts.stateOf(place);
    expect(after).not.toBe(before);
    // Already dirty before the check: not the daemon's to undo, so the verdict is void.
    expect(await wts.restore(place, before)).toBe(false);
    expect(readFileSync(join(path, 'work.txt'), 'utf8')).toContain('verifier was here');

    writeFileSync(join(path, 'work.txt'), 'worker draft\n');
    writeFileSync(join(path, 'stray.txt'), 'x');
    expect(await wts.restore(place, before)).toBe(true);
    expect(existsSync(join(path, 'stray.txt'))).toBe(false);
    expect(readFileSync(join(path, 'work.txt'), 'utf8')).toBe('worker draft\n');
  });

  test('commonDir: a worktree points at the main repository .git; outside a repo, undefined', async () => {
    const { repo, home, wts, task } = setup();
    const wt = await wts.ensure(task('a'));
    expect(await wts.commonDir(wt.path)).toBe(join(realpathSync(repo), '.git'));
    expect(await wts.commonDir(home)).toBeUndefined();
  });

  test('localOriginDir: a path or file:// origin gives its git dir; a network origin or none, undefined', async () => {
    const { repo, home, wts, task, git } = setup();
    const wt = await wts.ensure(task('a'));
    expect(await wts.localOriginDir(wt.path)).toBeUndefined();
    const bare = join(home, 'origin.git');
    git(home, 'init', '--bare', '-q', bare);
    git(repo, 'remote', 'add', 'origin', bare);
    expect(await wts.localOriginDir(wt.path)).toBe(realpathSync(bare));
    git(repo, 'remote', 'set-url', 'origin', `file://${bare}`);
    expect(await wts.localOriginDir(wt.path)).toBe(realpathSync(bare));
    git(repo, 'remote', 'set-url', 'origin', 'git@github.com:me/demo.git');
    expect(await wts.localOriginDir(wt.path)).toBeUndefined();
    git(repo, 'remote', 'set-url', 'origin', join(home, 'missing.git'));
    expect(await wts.localOriginDir(wt.path)).toBeUndefined();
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

describe('integration branches (§19.3, #104)', () => {
  const commit = (
    git: (cwd: string, ...a: string[]) => string,
    cwd: string,
    file: string,
    text: string,
  ) => {
    writeFileSync(join(cwd, file), text);
    git(cwd, 'add', '-A');
    git(cwd, '-c', 'user.name=t', '-c', 'user.email=t@e', 'commit', '-q', '-m', `edit ${file}`);
    return git(cwd, 'rev-parse', 'HEAD');
  };

  function tree() {
    const s = setup();
    const child = (title: string, parentId: string): TaskId =>
      s.core.cmd.tasks.create(s.ctx(), { title, parentId }).result.task.id;
    const done = (id: TaskId) => {
      for (const intent of ['verify', 'done'] as const) {
        const v = s.core.query.tasks.get({ id }).task.version;
        s.core.cmd.tasks.update(s.ctx(), { id, expectVersion: v, patch: { intent } });
      }
    };
    return { ...s, child, done };
  }

  test('a subtask is cut from its parent branch; a later one starts with finished siblings merged', async () => {
    const { wts, task, child, done, git, core, repo } = tree();
    const root = task('Cache layer');
    const a = child('store', root);
    const b = child('readme', root);

    const wa = await wts.ensure(a);
    const wroot = core.query.worktrees.forTask(root);
    expect(wroot?.branch).toBe(`captain/${root}`);
    expect(wroot?.baseSha).toBe(git(repo, 'rev-parse', 'main'));
    expect(wa.baseSha).toBe(git(repo, 'rev-parse', `captain/${root}`));

    const sha = commit(git, wa.path, 'store.txt', 'sqlite\n');
    expect(await wts.scanCommits(a, null)).toBe(1);
    expect(core.query.worktrees.commits(a).map((c) => c.sha)).toEqual([sha]);
    done(a);

    // b waits on a: when it starts, a is already on the parent's branch.
    const wb = await wts.ensure(b);
    expect(readFileSync(join(wb.path, 'store.txt'), 'utf8')).toBe('sqlite\n');
    const merged = core.query.worktrees.forTask(a)?.mergedSha;
    expect(merged).toBe(git(repo, 'rev-parse', `captain/${root}`));
    expect(git(repo, 'log', '-1', '--format=%s', `captain/${root}`)).toBe(
      `Merge captain/${a}: store`,
    );
    // The parent's worktree (where its leader runs) shows the merged work too.
    expect(readFileSync(join(wroot?.path ?? '', 'store.txt'), 'utf8')).toBe('sqlite\n');
    // Merged commits are not the parent's own.
    expect(await wts.scanCommits(root, null)).toBe(0);
    // Integrating again is a no-op.
    expect(await wts.integrate(root)).toEqual([]);
    expect(git(repo, 'rev-parse', `captain/${root}`)).toBe(merged);
  });

  test('a conflict is aborted and reported once, the parent branch untouched', async () => {
    const { wts, task, child, done, git, repo } = tree();
    const root = task('root');
    const a = child('a', root);
    const b = child('b', root);
    const [wa, wb] = [await wts.ensure(a), await wts.ensure(b)];
    commit(git, wa.path, 'README.md', 'from a\n');
    commit(git, wb.path, 'README.md', 'from b\n');
    const reported: string[] = [];
    wts.onMergeProblem = (p) => reported.push(`${p.taskId}:${p.conflicts.join(',')}`);
    done(a);
    done(b);
    const before = git(repo, 'rev-parse', `captain/${root}`);
    const problems = await wts.integrate(root);
    const tip = git(repo, 'rev-parse', `captain/${root}`);
    expect(tip).not.toBe(before);
    expect(problems).toHaveLength(1);
    expect(problems[0]?.conflicts).toEqual(['README.md']);
    await wts.integrate(root);
    expect(reported).toHaveLength(1);
    expect(git(repo, 'rev-parse', `captain/${root}`)).toBe(tip);
    const rootPath = wts.pathFor(root);
    expect(git(rootPath, 'status', '--porcelain')).toBe('');
  });

  test('direct mode: every branch is cut from main, nothing is merged', async () => {
    const repo = tmpRepo();
    const home = tmpHome();
    dirs.push(repo, home);
    const core = createCore(openDb(':memory:'));
    const ctx = () => ({ actor: 'user' as const, now: new Date().toISOString() });
    const wts = new Worktrees({
      core,
      workspace: repo,
      worktreesDir: join(home, 'worktrees'),
      log: quietLog,
      integration: () => 'direct',
    });
    const root = core.cmd.tasks.create(ctx(), { title: 'r' }).result.task.id;
    const a = core.cmd.tasks.create(ctx(), { title: 'a', parentId: root }).result.task.id;
    await wts.ensure(a);
    expect(core.query.worktrees.forTask(root)).toBeNull();
    expect(await wts.integrate(root)).toEqual([]);
  });
});

describe('trees without a repository (§15.2)', () => {
  function plainSetup() {
    const ws = tmpHome();
    const home = tmpHome();
    dirs.push(ws, home);
    const alpha = join(ws, 'alpha');
    mkdirSync(alpha);
    execFileSync('git', ['init', '-q', '-b', 'main', alpha]);
    mkdirSync(join(ws, 'notes'));
    const core = createCore(openDb(':memory:'));
    const ctx = () => ({ actor: 'user' as const, now: new Date().toISOString() });
    const wts = new Worktrees({
      core,
      workspace: ws,
      worktreesDir: join(home, 'wt'),
      log: quietLog,
    });
    return { ws, home, core, ctx, wts };
  }

  test('place: one plain directory for the whole tree, under the worktrees dir; no git calls', async () => {
    const { core, ctx, wts, home } = plainSetup();
    const root = core.cmd.tasks.create(ctx(), { title: 'Research', noRepo: true }).result.task;
    const kid = core.cmd.tasks.create(ctx(), { title: 'Read', parentId: root.id }).result.task;
    const a = await wts.place(root.id);
    const b = await wts.place(kid.id);
    expect(a).toEqual({ kind: 'plain', path: join(home, 'wt', root.id), rootId: root.id });
    expect(b).toEqual(a);
    expect(existsSync(a.path)).toBe(true);
    expect(wts.isPlain(kid.id)).toBe(true);
    expect(wts.isPlainPath(a.path)).toBe(true);
    await expect(wts.ensure(kid.id)).rejects.toMatchObject({ code: 'validation' });
    await expect(wts.repoFor(kid.id)).rejects.toMatchObject({ code: 'validation' });
    // Not an orphan while its task lives.
    expect(await wts.orphans()).toEqual([]);
    expect(core.query.worktrees.all()).toEqual([]);
  });

  test('stateOf a plain directory changes when a file does', async () => {
    const { core, ctx, wts } = plainSetup();
    const root = core.cmd.tasks.create(ctx(), { title: 'R', noRepo: true }).result.task;
    const place = await wts.place(root.id);
    const empty = await wts.stateOf(place);
    writeFileSync(join(place.path, 'report.md'), '# hi');
    const one = await wts.stateOf(place);
    expect(one).not.toBe(empty);
    expect(await wts.stateOf(place)).toBe(one);
    mkdirSync(join(place.path, 'sub'));
    writeFileSync(join(place.path, 'sub', 'x.txt'), 'x');
    expect(await wts.stateOf(place)).toContain('sub/x.txt');
  });

  test('requireRepo: a workspace of repositories needs repo or noRepo, with the fix in the hint', async () => {
    const { core, ctx, wts } = plainSetup();
    await expect(wts.requireRepo({ title: 'X', repo: null, noRepo: false })).rejects.toMatchObject({
      code: 'validation',
      hint: expect.stringContaining('--no-repo') as unknown,
    });
    await wts.requireRepo({ title: 'X', repo: null, noRepo: true });
    await wts.requireRepo({ title: 'X', repo: 'alpha', noRepo: false });
    const t = core.cmd.tasks.create(ctx(), { title: 'Old' }).result.task;
    await expect(wts.requireRepo({ taskId: t.id })).rejects.toMatchObject({
      hint: expect.stringContaining(`capi task set ${t.id} --repo`) as unknown,
    });
  });

  test('repos lists the repositories under the workspace, not plain folders', async () => {
    const { wts, ws } = plainSetup();
    expect(await wts.repos()).toEqual({ workspace: ws, workspaceIsRepo: false, repos: ['alpha'] });
  });

  test('inspect reports the plain directory and its files; removePlain deletes it', async () => {
    const { core, ctx, wts } = plainSetup();
    const root = core.cmd.tasks.create(ctx(), { title: 'R', noRepo: true }).result.task;
    expect((await wts.inspect(root.id)).plain).toBeNull();
    const place = await wts.place(root.id);
    writeFileSync(join(place.path, 'a.md'), 'a');
    expect((await wts.inspect(root.id)).plain).toEqual({ path: place.path, files: ['a.md'] });
    await wts.removePlain(place.path);
    expect(existsSync(place.path)).toBe(false);
  });
});

describe('integrate failures (12/17 crash)', () => {
  test('a merge that fails rejects to its caller only, never as an unhandled rejection', async () => {
    const { wts, task } = setup();
    const unhandled: unknown[] = [];
    const on = (e: unknown) => unhandled.push(e);
    process.on('unhandledRejection', on);
    try {
      // The worktree went away under the merge (archive --stop-runs right after a commit).
      (wts as unknown as { doIntegrate: () => Promise<never> }).doIntegrate = () =>
        Promise.reject(new Error('git rev-parse HEAD failed'));
      const failing = wts.integrate(task('p'));
      await expect(failing).rejects.toBeDefined();
      await new Promise((r) => setTimeout(r, 50));
      expect(unhandled).toEqual([]);
    } finally {
      process.off('unhandledRejection', on);
    }
  });
});
