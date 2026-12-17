import type { Role } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { makeCore, newToken, type TestCore } from './helpers.ts';

const newTask = (c: TestCore, title: string, parentId?: string) =>
  c.cmd.tasks.create(c.ctx(), { title, ...(parentId === undefined ? {} : { parentId }) }).result
    .task;

interface RunOpts {
  role?: Role;
  sessionRef?: string;
  resumedFrom?: string;
}

/** A run that reported `usd` as its running total; null task = a Captain run. */
function spend(c: TestCore, taskId: string | null, usd: number, o: RunOpts = {}) {
  const run = c.cmd.runs.create(c.ctx(), {
    taskId,
    role: o.role ?? (taskId === null ? 'captain' : 'worker'),
    adapter: 'claude-code',
    model: 'haiku',
    cwd: '/tmp',
    runToken: newToken(),
    logPath: '/tmp/x.log',
    ...(o.sessionRef === undefined ? {} : { sessionRef: o.sessionRef }),
    ...(o.resumedFrom === undefined ? {} : { resumedFrom: o.resumedFrom }),
  }).result.run;
  c.cmd.runs.usage(c.ctx(), { id: run.id, costUsd: usd, costIsEstimate: o.role !== 'verifier' });
  return run;
}

const badges = (c: TestCore, id: string) =>
  c.query.tasks.tree({ rootId: id, includeArchived: true }).nodes.find((n) => n.id === id)?.badges;

describe('cost per task and tree', () => {
  test('a parent sums its children, leader and verifier runs included', () => {
    const c = makeCore();
    const root = newTask(c, 'root');
    const a = newTask(c, 'a', root.id);
    const b = newTask(c, 'b', root.id);
    spend(c, root.id, 0.5, { role: 'leader' });
    spend(c, a.id, 1);
    spend(c, a.id, 0.25, { role: 'verifier' });
    spend(c, b.id, 2);
    expect(badges(c, root.id)).toMatchObject({ costUsd: 3.75, ownCostUsd: 0.5 });
    expect(badges(c, a.id)).toMatchObject({ costUsd: 1.25, ownCostUsd: 1.25 });
    expect(c.query.runs.cost({ taskId: root.id })).toEqual({
      tasks: { usd: 3.75, isEstimate: true, sessions: 4 },
      captain: null,
      byRole: {
        captain: { usd: 0, isEstimate: false, sessions: 0 },
        leader: { usd: 0.5, isEstimate: true, sessions: 1 },
        worker: { usd: 3, isEstimate: true, sessions: 2 },
        verifier: { usd: 0.25, isEstimate: false, sessions: 1 },
      },
    });
  });

  test("Captain's runs stay apart from the tasks'", () => {
    const c = makeCore();
    const t = newTask(c, 't');
    spend(c, t.id, 1);
    spend(c, null, 9.7, { sessionRef: 's-captain-1' });
    spend(c, null, 0.3, { sessionRef: 's-captain-2' });
    const all = c.query.runs.cost({});
    expect(all.tasks).toEqual({ usd: 1, isEstimate: true, sessions: 1 });
    expect(all.captain?.usd).toBeCloseTo(10);
    expect(all.captain?.sessions).toBe(2);
    expect(all.byRole.captain.usd).toBeCloseTo(10);
    expect(badges(c, t.id)?.costUsd).toBe(1);
  });

  test('a resumed session counts once: its total carries on from the run before', () => {
    const c = makeCore();
    const t = newTask(c, 't');
    const first = spend(c, t.id, 0.0102, { sessionRef: 'sess-1' });
    spend(c, t.id, 0.0151, { sessionRef: 'sess-1', resumedFrom: first.id });
    spend(c, t.id, 0.004, { sessionRef: 'sess-2' });
    expect(badges(c, t.id)?.costUsd).toBeCloseTo(0.0191);
    expect(c.query.runs.cost({ taskId: t.id }).tasks.sessions).toBe(2);
  });

  test('a resumed run reports only its own spend (#182), so run costs add up', () => {
    const c = makeCore();
    const t = newTask(c, 't');
    const first = spend(c, t.id, 0.0102, { sessionRef: 'sess-1' });
    const second = spend(c, t.id, 0.0151, { sessionRef: 'sess-1', resumedFrom: first.id });
    c.cmd.runs.usage(c.ctx(), { id: second.id, costUsd: 0.02 });
    const third = spend(c, t.id, 0.03, { sessionRef: 'sess-1', resumedFrom: second.id });
    const own = [first, second, third].map((r) => c.query.runs.get({ id: r.id }).run.costUsd);
    expect(own[0]).toBeCloseTo(0.0102);
    expect(own[1]).toBeCloseTo(0.0098);
    expect(own[2]).toBeCloseTo(0.01);
    expect(badges(c, t.id)?.costUsd).toBeCloseTo(0.03);
    expect(c.query.runs.cost({ taskId: t.id }).tasks.sessions).toBe(1);
  });

  test("a resume that didn't restore the session's total counts from 0", () => {
    const c = makeCore();
    const t = newTask(c, 't');
    const first = spend(c, t.id, 0.5, { sessionRef: 'sess-1' });
    const second = spend(c, t.id, 0.1, { sessionRef: 'sess-1', resumedFrom: first.id });
    // Growing past the earlier total later must not flip it to "carried on".
    c.cmd.runs.usage(c.ctx(), { id: second.id, costUsd: 0.7 });
    expect(c.query.runs.get({ id: second.id }).run.costUsd).toBeCloseTo(0.7);
    expect(badges(c, t.id)?.costUsd).toBeCloseTo(1.2);
  });

  test('archived children still count: hiding work does not refund it', () => {
    const c = makeCore();
    const root = newTask(c, 'root');
    const kept = newTask(c, 'kept', root.id);
    const gone = newTask(c, 'gone', root.id);
    spend(c, kept.id, 1);
    const r = spend(c, gone.id, 2);
    c.cmd.runs.transition(c.ctx(), { id: r.id, to: 'killed', confidence: 'certain' });
    c.cmd.tasks.archive(c.ctx(), { id: gone.id });
    const home = c.query.tasks.tree({}).nodes.find((n) => n.id === root.id);
    expect(home?.badges).toMatchObject({ total: 1, costUsd: 3, ownCostUsd: 0 });
    expect(c.query.runs.cost({ taskId: root.id }).tasks.usd).toBe(3);
  });

  test('runs that never reported a cost count for nothing', () => {
    const c = makeCore();
    const t = newTask(c, 't');
    c.cmd.runs.create(c.ctx(), {
      taskId: t.id,
      role: 'worker',
      adapter: 'claude-code',
      model: 'haiku',
      cwd: '/tmp',
      runToken: newToken(),
      logPath: '/tmp/x.log',
    });
    expect(badges(c, t.id)).toMatchObject({ costUsd: 0, ownCostUsd: 0, costIsEstimate: false });
    expect(c.query.runs.cost({}).tasks.sessions).toBe(0);
  });
});
