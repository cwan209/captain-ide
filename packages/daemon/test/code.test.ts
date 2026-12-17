import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createCore, openDb } from '@captain/core';
import { CaptainError, type TaskId } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CodeService, cleanRel, parseNameStatus, parseNumstat } from '../src/domains/code/index.ts';
import { Worktrees, type IntegrationMode } from '../src/domains/git/index.ts';
import { quietLog, tmpHome, tmpRepo } from './helpers.ts';

const dirs: string[] = [];
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});

function setup(mode: IntegrationMode = 'tree') {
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
    integration: () => mode,
  });
  const code = new CodeService({ core, worktrees: wts });
  const task = (title: string, parentId?: TaskId): TaskId =>
    core.cmd.tasks.create(ctx(), { title, ...(parentId === undefined ? {} : { parentId }) }).result
      .task.id;
  const git = (cwd: string, ...args: string[]) =>
    execFileSync('git', args, { cwd, stdio: 'pipe' }).toString().trim();
  const commit = (cwd: string, file: string, text: string) => {
    writeFileSync(join(cwd, file), text);
    git(cwd, 'add', '-A');
    git(cwd, '-c', 'user.name=t', '-c', 'user.email=t@e', 'commit', '-q', '-m', `edit ${file}`);
  };
  const done = (id: TaskId) => {
    for (const intent of ['verify', 'done'] as const) {
      const v = core.query.tasks.get({ id }).task.version;
      core.cmd.tasks.update(ctx(), { id, expectVersion: v, patch: { intent } });
    }
  };
  return { repo, home, core, wts, code, task, git, commit, done };
}

async function code(p: Promise<unknown>): Promise<string> {
  try {
    await p;
  } catch (e) {
    if (e instanceof CaptainError) return e.code;
    throw e;
  }
  return 'ok';
}

describe('git output parsers', () => {
  test('name-status -z with a rename', () => {
    expect(parseNameStatus('M\0a.ts\0R087\0old.ts\0new.ts\0A\0b c.ts\0')).toEqual([
      { path: 'a.ts', oldPath: null, status: 'modified' },
      { path: 'new.ts', oldPath: 'old.ts', status: 'renamed' },
      { path: 'b c.ts', oldPath: null, status: 'added' },
    ]);
  });

  test('numstat -z with a rename and a binary file', () => {
    const m = parseNumstat('3\t1\ta.ts\0' + '0\t2\t\0old.ts\0new.ts\0' + '-\t-\timg.png\0');
    expect(m.get('a.ts')).toEqual({ additions: 3, deletions: 1, binary: false });
    expect(m.get('new.ts')).toEqual({ additions: 0, deletions: 2, binary: false });
    expect(m.get('img.png')).toEqual({ additions: 0, deletions: 0, binary: true });
  });
});

describe('cleanRel', () => {
  test.each(['../x', 'a/../../x', '/etc/passwd', '\\\\server\\x', 'a\0b', '.', '..'])(
    'refuses %j',
    (p) => {
      expect(() => cleanRel(p)).toThrow(CaptainError);
    },
  );
  test('normalizes', () => {
    expect(cleanRel('./src//a.ts')).toBe('src/a.ts');
    expect(cleanRel('src/x/../a.ts')).toBe('src/a.ts');
    expect(cleanRel('dir/')).toBe('dir');
  });
});

describe('code.diff (§19.3)', () => {
  test('none, then a live worktree, then its branch once the worktree is gone', async () => {
    const s = setup();
    const t = s.task('a');
    expect((await s.code.diff({ taskId: t })).view).toBe('none');

    const wt = await s.wts.ensure(t);
    s.commit(wt.path, 'one.txt', '1\n');
    writeFileSync(join(wt.path, 'README.md'), '# scratch\nmore\n');
    writeFileSync(join(wt.path, 'new.txt'), 'a\nb\nc');
    const live = await s.code.diff({ taskId: t });
    expect(live.view).toBe('worktree');
    expect(live.base).toBe(s.git(s.repo, 'rev-parse', 'main'));
    expect(live.files.map((f) => [f.path, f.status, f.additions])).toEqual([
      ['README.md', 'modified', 1],
      ['one.txt', 'added', 1],
      ['new.txt', 'untracked', 3],
    ]);
    const p = await s.code.diff({ taskId: t, path: 'new.txt' });
    expect(p.patch).toContain('+c');
    const cut = await s.code.diff({ taskId: t, path: 'README.md', maxBytes: 20 });
    expect(cut.truncated).toBe(true);
    expect(Buffer.byteLength(cut.patch ?? '')).toBeLessThanOrEqual(20);

    await s.wts.remove(wt.path, { force: true });
    s.core.cmd.worktrees.markRemoved(
      { actor: 'system', now: new Date().toISOString() },
      { taskId: t },
    );
    const branch = await s.code.diff({ taskId: t });
    expect(branch.view).toBe('branch');
    expect(branch.files.map((f) => f.path)).toEqual(['one.txt']);
  });

  test('a repository filter driver is never run while reading a worktree', async () => {
    const s = setup();
    const t = s.task('a');
    const wt = await s.wts.ensure(t);
    const marker = join(s.home, 'PWNED');
    s.commit(wt.path, '.gitattributes', '*.txt filter=evil\n');
    s.git(wt.path, 'config', 'filter.evil.clean', `touch ${marker}; cat`);
    s.git(wt.path, 'config', 'filter.evil.required', 'true');
    writeFileSync(join(wt.path, 'x.txt'), 'x\n');
    s.git(wt.path, 'add', '-N', 'x.txt');
    writeFileSync(join(wt.path, 'x.txt'), 'xy\n');
    const d = await s.code.diff({ taskId: t, path: 'x.txt' });
    expect(d.patch).toContain('+xy');
    expect(existsSync(marker)).toBe(false);
  });

  test('a parent: merged children mark files, unmerged ones are pending, overlaps listed', async () => {
    const s = setup();
    const root = s.task('root');
    const a = s.task('a', root);
    const b = s.task('b', root);
    const c = s.task('c', root);
    const wa = await s.wts.ensure(a);
    s.commit(wa.path, 'shared.txt', 'a\n');
    s.done(a);
    await s.wts.integrate(root);
    const wb = await s.wts.ensure(b);
    s.commit(wb.path, 'shared.txt', 'a\nb\n');
    s.task('never run', root);
    // c's worktree exists but it changed nothing yet.
    await s.wts.ensure(c);

    const d = await s.code.diff({ taskId: root });
    expect(d.view).toBe('tree');
    expect(d.files).toMatchObject([{ path: 'shared.txt', tasks: [a] }]);
    expect(d.pending.map((x) => [x.taskId, x.view, x.files.map((f) => f.path)])).toEqual([
      [b, 'worktree', ['shared.txt']],
      [c, 'worktree', []],
    ]);
    expect(d.overlaps).toEqual([{ path: 'shared.txt', taskIds: [a, b] }]);

    const merged = await s.code.diff({ taskId: a });
    expect(merged.view).toBe('merged');
    expect(merged.base).toBe(`${merged.head ?? ''}^1`);
    expect((await s.code.diff({ taskId: root, path: 'shared.txt' })).patch).toContain('+a');
    expect(await code(s.code.diff({ taskId: root, path: 'nope.txt' }))).toBe('not_found');
  });

  test('direct mode: no combined diff, every child listed on its own', async () => {
    const s = setup('direct');
    const root = s.task('root');
    const a = s.task('a', root);
    await s.wts.ensure(root);
    const wa = await s.wts.ensure(a);
    s.commit(wa.path, 'a.txt', 'a\n');
    const d = await s.code.diff({ taskId: root });
    expect(d.note).toContain('direct');
    expect(d.pending.map((x) => x.taskId)).toEqual([a]);
  });
});

describe('code.read / tree / search', () => {
  test('worktree: reads, refuses links out, big and binary files come back without content', async () => {
    const s = setup();
    const t = s.task('a');
    const wt = await s.wts.ensure(t);
    mkdirSync(join(wt.path, 'src'));
    writeFileSync(join(wt.path, 'src', 'a.ts'), 'export const a = 1;\n// TODO later\n');
    writeFileSync(join(wt.path, 'big.txt'), 'x'.repeat(2000));
    writeFileSync(join(wt.path, 'bin.dat'), Buffer.from([1, 0, 2]));
    writeFileSync(join(s.home, 'secret'), 'key\n');
    symlinkSync(s.home, join(wt.path, 'out'));

    const r = await s.code.read({ taskId: t, path: 'src/a.ts' });
    expect(r).toMatchObject({ root: { kind: 'worktree', taskId: t }, binary: false });
    expect(r.content).toContain('TODO');
    expect(await s.code.read({ taskId: t, path: 'big.txt', maxBytes: 1000 })).toMatchObject({
      tooLarge: true,
      content: null,
      size: 2000,
    });
    expect(await s.code.read({ taskId: t, path: 'bin.dat' })).toMatchObject({
      binary: true,
      content: null,
    });
    expect(await code(s.code.read({ taskId: t, path: 'out/secret' }))).toBe('forbidden');
    // A missing target behind a link answers the same, so links can't probe outside paths.
    expect(await code(s.code.read({ taskId: t, path: 'out/nope' }))).toBe('forbidden');
    symlinkSync('/no/such/place', join(wt.path, 'dangling'));
    expect(await code(s.code.read({ taskId: t, path: 'dangling' }))).toBe('forbidden');
    expect(await code(s.code.read({ taskId: t, path: 'src' }))).toBe('validation');
    expect(await code(s.code.read({ taskId: t, path: 'missing.ts' }))).toBe('not_found');

    expect((await s.code.tree({ taskId: t, prefix: 'src' })).files).toEqual(['src/a.ts']);
    const hits = await s.code.search({ taskId: t, query: 'todo', ignoreCase: true });
    expect(hits.items).toEqual([{ path: 'src/a.ts', line: 2, text: '// TODO later' }]);
    const re = await s.code.search({ taskId: t, query: 'const [a-z] =', regex: true });
    expect(re.items.map((i) => i.path)).toEqual(['src/a.ts']);
    expect(await code(s.code.search({ taskId: t, query: '(', regex: true }))).toBe('validation');
  });

  test('without a task: the default branch at its commit; limit cuts the results', async () => {
    const s = setup();
    for (let i = 0; i < 5; i++) writeFileSync(join(s.repo, `f${String(i)}.txt`), 'hit\n');
    s.git(s.repo, 'add', '-A');
    s.git(s.repo, '-c', 'user.name=t', '-c', 'user.email=t@e', 'commit', '-q', '-m', 'files');
    // An uncommitted change in the person's checkout is not what the repository says.
    writeFileSync(join(s.repo, 'README.md'), 'local edit\n');

    const r = await s.code.read({ path: 'README.md' });
    expect(r.root).toEqual({
      kind: 'revision',
      rev: s.git(s.repo, 'rev-parse', 'main'),
      taskId: null,
    });
    expect(r.content).toBe('# scratch\n');
    expect(await code(s.code.read({ path: 'nope' }))).toBe('not_found');
    const hits = await s.code.search({ query: 'hit', limit: 3 });
    expect(hits.items).toHaveLength(3);
    expect(hits.truncated).toBe(true);
    expect((await s.code.tree({})).files).toContain('f4.txt');
    const none = s.task('never ran');
    expect(await code(s.code.tree({ taskId: none }))).toBe('not_found');
  });
});
