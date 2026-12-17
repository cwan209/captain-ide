import { CaptainError } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { makeCore, newToken, type TestCore } from './helpers.ts';

const newTask = (c: TestCore, title: string, parentId?: string, extra = {}) =>
  c.cmd.tasks.create(c.ctx(), { title, ...(parentId === undefined ? {} : { parentId }), ...extra })
    .result.task;

const startRun = (c: TestCore, taskId: string) =>
  c.cmd.runs.create(c.ctx(), {
    taskId,
    role: 'worker',
    adapter: 'claude-code',
    model: 'sonnet',
    cwd: '/tmp',
    runToken: newToken(),
    logPath: '/tmp/x.log',
  }).result.run;

describe('tasks: create and order', () => {
  test('children append in order; before inserts between; phase inherits', () => {
    const c = makeCore();
    const root = newTask(c, 'root', undefined, { phase: 'draft' });
    const a = newTask(c, 'a', root.id);
    const b = newTask(c, 'b', root.id);
    const mid = newTask(c, 'mid', root.id, { before: b.id });
    newTask(c, 'first', root.id, { before: a.id });
    expect(mid.phase).toBe('draft');
    const titles = c.query.tasks.tree({ rootId: root.id }).nodes.map((n) => n.title);
    expect(titles).toEqual(['root', 'first', 'a', 'mid', 'b']);
  });

  test('top-level tasks start approved; ids resolve by unique prefix or tail', () => {
    const c = makeCore();
    const t = newTask(c, 'x');
    expect(t.phase).toBe('approved');
    expect(c.query.tasks.get({ id: `t_${t.id.slice(-8)}` }).task.id).toBe(t.id);
    expect(() => c.query.tasks.get({ id: 't_ffffffff' })).toThrow(
      expect.objectContaining({ code: 'not_found' }),
    );
  });

  test('an ambiguous short id is refused with candidates', () => {
    const c = makeCore();
    const a = newTask(c, 'a');
    newTask(c, 'b');
    // Ids made close in time share their leading timestamp digits.
    expect(() => c.query.tasks.get({ id: a.id.slice(0, 8) })).toThrow(
      expect.objectContaining({ code: 'ambiguous_id' }),
    );
  });
});

describe('tasks: CAS', () => {
  test('update bumps version; a stale version is a conflict carrying the current task', () => {
    const c = makeCore();
    const t = newTask(c, 'x');
    const v1 = c.cmd.tasks.update(c.ctx(), {
      id: t.id,
      expectVersion: 0,
      patch: { intent: 'done' },
    }).result.task;
    expect(v1.version).toBe(1);
    try {
      c.cmd.tasks.update(c.ctx(), { id: t.id, expectVersion: 0, patch: { title: 'y' } });
      expect.unreachable();
    } catch (e) {
      expect(e).toBeInstanceOf(CaptainError);
      expect((e as CaptainError).exitCode).toBe(4);
      expect((e as CaptainError).data).toMatchObject({ current: { version: 1, intent: 'done' } });
    }
  });

  test('a no-op patch writes nothing', () => {
    const c = makeCore();
    const t = newTask(c, 'x');
    const out = c.cmd.tasks.update(c.ctx(), { id: t.id, expectVersion: 0, patch: { title: 'x' } });
    expect(out.result.changed).toBe(false);
    expect(out.events).toEqual([]);
  });
});

describe('tasks: structure', () => {
  test('move refuses cycles and re-parents otherwise', () => {
    const c = makeCore();
    const a = newTask(c, 'a');
    const b = newTask(c, 'b', a.id);
    expect(() =>
      c.cmd.tasks.move(c.ctx(), { id: a.id, expectVersion: 0, newParentId: b.id }),
    ).toThrow(expect.objectContaining({ code: 'validation' }));
    const moved = c.cmd.tasks.move(c.ctx(), { id: b.id, expectVersion: 0, newParentId: null });
    expect(moved.result.task.parentId).toBeNull();
    expect(moved.events[0]?.payload).toMatchObject({
      before: { parentId: a.id },
      after: { parentId: null },
    });
  });

  test('deps: no self, no cycles, idempotent add', () => {
    const c = makeCore();
    const a = newTask(c, 'a');
    const b = newTask(c, 'b');
    const d = newTask(c, 'd');
    c.cmd.tasks.addDep(c.ctx(), { blockerId: a.id, blockedId: b.id });
    c.cmd.tasks.addDep(c.ctx(), { blockerId: b.id, blockedId: d.id });
    expect(c.cmd.tasks.addDep(c.ctx(), { blockerId: a.id, blockedId: b.id }).result.added).toBe(
      false,
    );
    expect(() => c.cmd.tasks.addDep(c.ctx(), { blockerId: d.id, blockedId: a.id })).toThrow(
      expect.objectContaining({ code: 'validation' }),
    );
    expect(() => c.cmd.tasks.addDep(c.ctx(), { blockerId: a.id, blockedId: a.id })).toThrow();
    expect(c.query.tasks.get({ id: b.id })).toMatchObject({ blockers: [a.id], blocks: [d.id] });
    expect(
      c.cmd.tasks.removeDep(c.ctx(), { blockerId: a.id, blockedId: b.id }).result.removed,
    ).toBe(true);
  });
});

describe('tasks: derived state', () => {
  test('ready needs approved leaf, todo, blockers done, no active run', () => {
    const c = makeCore();
    const blocker = newTask(c, 'blocker');
    const t = newTask(c, 't');
    c.cmd.tasks.addDep(c.ctx(), { blockerId: blocker.id, blockedId: t.id });
    const state = (id: string) => c.query.tasks.get({ id }).task;
    expect(state(t.id)).toMatchObject({ ready: false, displayState: 'todo' });
    c.cmd.tasks.update(c.ctx(), { id: blocker.id, expectVersion: 0, patch: { intent: 'done' } });
    expect(state(t.id)).toMatchObject({ ready: true, displayState: 'ready' });
    const run = startRun(c, t.id);
    expect(state(t.id)).toMatchObject({
      ready: false,
      displayState: 'running',
      currentRunId: run.id,
    });
    c.cmd.runs.transition(c.ctx(), { id: run.id, to: 'killed', confidence: 'certain' });
    expect(state(t.id)).toMatchObject({ ready: true, displayState: 'ready' });
    newTask(c, 'child', t.id);
    expect(state(t.id)).toMatchObject({ ready: false, childCount: 1 });
  });

  test('home shows top-level tasks only, with subtree badges', () => {
    const c = makeCore();
    const root = newTask(c, 'root');
    const a = newTask(c, 'a', root.id);
    const b = newTask(c, 'b', a.id);
    newTask(c, 'other');
    c.cmd.tasks.update(c.ctx(), { id: b.id, expectVersion: 0, patch: { intent: 'done' } });
    const r = startRun(c, a.id);
    c.cmd.runs.started(c.ctx(), {
      id: r.id,
      pid: 1,
      pgid: 1,
      sid: 1,
      pidStart: 'x',
      daemonEpoch: 1,
    });
    c.cmd.asks.create(c.ctx({ actor: `run:${r.id}` }), { body: 'which db?', taskId: b.id });
    c.cmd.asks.create(c.ctx(), { body: 'to captain', taskId: b.id, routeTo: 'captain' });
    const home = c.query.tasks.tree({});
    expect(home.nodes.map((n) => n.title)).toEqual(['root', 'other']);
    expect(home.nodes[0]?.badges).toEqual({
      total: 2,
      done: 1,
      running: 1,
      failed: 0,
      asksForUser: 1,
      costUsd: 0,
      costIsEstimate: false,
      ownCostUsd: 0,
    });
    c.cmd.runs.usage(c.ctx(), { id: r.id, costUsd: 1.25, costIsEstimate: true });
    expect(c.query.tasks.tree({}).nodes[0]?.badges).toMatchObject({
      costUsd: 1.25,
      costIsEstimate: true,
    });
  });
});

describe('tasks: log, history, archive', () => {
  test('log goes to history only', () => {
    const c = makeCore();
    const t = newTask(c, 'x');
    const { seq } = c.cmd.tasks.log(c.ctx(), {
      id: t.id,
      kind: 'evidence',
      text: '42 pass',
    }).result;
    c.cmd.tasks.update(c.ctx(), { id: t.id, expectVersion: 0, patch: { intent: 'verify' } });
    const h = c.query.tasks.history({ id: t.id });
    expect(h.items.map((i) => i.text)).toEqual([
      'created "x"',
      'evidence: 42 pass',
      'intent: todo → verify',
    ]);
    expect(h.items[1]?.seq).toBe(seq);
    const page = c.query.tasks.history({ id: t.id, limit: 2 });
    expect(page.items).toHaveLength(2);
    expect(c.query.tasks.history({ id: t.id, cursor: page.nextCursor ?? '' }).items).toHaveLength(
      1,
    );
  });

  test('archive refuses active runs, then archives the subtree and closes its asks', () => {
    const c = makeCore();
    const root = newTask(c, 'root');
    const child = newTask(c, 'child', root.id);
    const run = startRun(c, child.id);
    c.cmd.asks.create(c.ctx(), { body: 'q', taskId: child.id });
    expect(() => c.cmd.tasks.archive(c.ctx(), { id: root.id })).toThrow(
      expect.objectContaining({ code: 'forbidden' }),
    );
    c.cmd.runs.transition(c.ctx(), { id: run.id, to: 'killed', confidence: 'certain' });
    const out = c.cmd.tasks.archive(c.ctx(), { id: root.id }).result;
    expect(out).toEqual({ archived: [root.id, child.id], asksDismissed: 1 });
    expect(c.query.tasks.tree({}).nodes).toEqual([]);
    expect(c.query.tasks.tree({ includeArchived: true }).nodes[0]?.displayState).toBe('archived');
    expect(() => newTask(c, 'late', root.id)).toThrow(
      expect.objectContaining({ code: 'conflict' }),
    );
    expect(() => c.cmd.tasks.unarchive(c.ctx(), { id: child.id })).toThrow();
    expect(c.cmd.tasks.unarchive(c.ctx(), { id: root.id }).result.restored).toHaveLength(2);
  });
});

describe('tasks: no repository (§15.2)', () => {
  test('top-level only; repo and noRepo exclude each other; setting one clears the other', () => {
    const c = makeCore();
    const root = newTask(c, 'research', undefined, { noRepo: true });
    expect(root).toMatchObject({ noRepo: true, repo: null });
    const kid = newTask(c, 'read', root.id);
    expect(kid.noRepo).toBe(false);
    // Repeating the tree's choice on a subtask is a no-op; contradicting it is refused.
    expect(newTask(c, 'x', root.id, { noRepo: true }).noRepo).toBe(false);
    expect(() => newTask(c, 'x2', root.id, { repo: 'alpha' })).toThrow(CaptainError);
    const coded = newTask(c, 'code');
    expect(() => newTask(c, 'x3', coded.id, { noRepo: true })).toThrow(/top-level task/);
    // The tree's own repository repeated on a subtask is accepted; another one names the tree's.
    const inAlpha = newTask(c, 'in alpha', undefined, { repo: 'alpha' });
    expect(newTask(c, 'a1', inAlpha.id, { repo: 'alpha/' }).repo).toBeNull();
    expect(() => newTask(c, 'a2', inAlpha.id, { repo: 'beta' })).toThrow(/in alpha.*leave --repo/);
    expect(() => newTask(c, 'y', undefined, { noRepo: true, repo: 'alpha' })).toThrow(
      /repo or noRepo/,
    );
    const withRepo = c.cmd.tasks.update(c.ctx(), {
      id: root.id,
      expectVersion: root.version,
      patch: { repo: 'alpha' },
    }).result.task;
    expect(withRepo).toMatchObject({ repo: 'alpha', noRepo: false });
    const back = c.cmd.tasks.update(c.ctx(), {
      id: root.id,
      expectVersion: withRepo.version,
      patch: { noRepo: true },
    }).result.task;
    expect(back).toMatchObject({ repo: null, noRepo: true });
    expect(() =>
      c.cmd.tasks.update(c.ctx(), {
        id: kid.id,
        expectVersion: kid.version,
        patch: { noRepo: true },
      }),
    ).toThrow(/top-level/);
  });

  test('noRepo cannot change once the tree has a worktree; a move keeps the tree’s place', () => {
    const c = makeCore();
    const root = newTask(c, 'code');
    c.cmd.worktrees.record(c.ctx(), {
      taskId: root.id,
      repo: '/r',
      path: '/w/x',
      branch: `captain/${root.id}`,
      baseSha: 'a'.repeat(40),
    });
    expect(() =>
      c.cmd.tasks.update(c.ctx(), {
        id: root.id,
        expectVersion: root.version,
        patch: { noRepo: true },
      }),
    ).toThrow(/worktrees/);
    const plain = newTask(c, 'plain', undefined, { noRepo: true });
    const kid = newTask(c, 'kid', plain.id);
    const out = c.cmd.tasks.move(c.ctx(), {
      id: kid.id,
      expectVersion: kid.version,
      newParentId: null,
    }).result.task;
    expect(out).toMatchObject({ parentId: null, noRepo: true, repo: null });
  });
});
