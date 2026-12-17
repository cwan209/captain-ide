import { CaptainError } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { createCore, openDb, replay } from '../src/index.ts';
import { makeCore, TOKEN, type TestCore } from './helpers.ts';

const setup = (c: TestCore) => {
  const task = c.cmd.tasks.create(c.ctx(), { title: 't' }).result.task;
  const run = c.cmd.runs.create(c.ctx(), {
    taskId: task.id,
    role: 'worker',
    adapter: 'claude-code',
    model: 'sonnet',
    cwd: '/tmp',
    runToken: TOKEN,
    logPath: '/tmp/x.log',
  }).result.run;
  return { task, run };
};

const codeOf = (fn: () => unknown): string | null => {
  try {
    fn();
    return null;
  } catch (e) {
    return e instanceof CaptainError ? e.code : 'other';
  }
};

describe('asks: permission decisions and routing', () => {
  test('a permission ask is found by its request and decided once', () => {
    const c = makeCore();
    const { task, run } = setup(c);
    const { ask } = c.cmd.asks.create(c.ctx({ actor: 'system' }), {
      body: 'Bash: rm -rf build',
      kind: 'permission',
      runId: run.id,
      taskId: task.id,
      requestId: 'req-1',
    }).result;
    expect(c.query.asks.openPermission({ runId: run.id, requestId: 'req-1' })?.id).toBe(ask.id);
    expect(c.query.asks.openPermission({ runId: run.id, requestId: 'req-2' })).toBeNull();

    const denied = c.cmd.asks.decide(c.ctx(), {
      id: ask.id,
      decision: 'deny',
      message: 'not in prod',
    }).result.ask;
    expect(denied).toMatchObject({ state: 'answered', answer: 'deny: not in prod' });
    expect(c.query.asks.openPermission({ runId: run.id, requestId: 'req-1' })).toBeNull();
    expect(codeOf(() => c.cmd.asks.decide(c.ctx(), { id: ask.id, decision: 'allow' }))).toBe(
      'conflict',
    );
  });

  test('only permission asks take a decision', () => {
    const c = makeCore();
    const { ask } = c.cmd.asks.create(c.ctx(), { body: 'which db?' }).result;
    expect(codeOf(() => c.cmd.asks.decide(c.ctx(), { id: ask.id, decision: 'allow' }))).toBe(
      'validation',
    );
  });

  test('route and reroute move open asks, with events that replay', () => {
    const c = makeCore();
    const { task, run } = setup(c);
    const leader = `leader:${run.id}` as const;
    const a = c.cmd.asks.create(c.ctx(), { body: 'q1', taskId: task.id, routeTo: leader }).result
      .ask;
    const b = c.cmd.asks.create(c.ctx(), { body: 'q2', taskId: task.id, routeTo: leader }).result
      .ask;
    expect(c.cmd.asks.route(c.ctx(), { id: a.id, routeTo: 'user' }).result.ask.routeTo).toBe(
      'user',
    );
    const out = c.cmd.asks.reroute(c.ctx({ actor: 'system' }), {
      from: leader,
      to: 'user',
      reason: 'leader ended',
    });
    expect(out.result.rerouted).toBe(1);
    expect(out.events.map((e) => [e.type, e.entityId])).toEqual([['ask.routed', b.id]]);
    expect(c.query.asks.list({ routeTo: 'user', state: 'open' }).items).toHaveLength(2);
    // A rebuilt database agrees with the live one.
    const fresh = openDb(':memory:');
    replay(fresh, c.query.events.read({ limit: 1000 }));
    const rebuilt = createCore(fresh);
    expect(
      rebuilt.query.asks
        .list({ routeTo: 'user' })
        .items.map((x) => x.id)
        .sort(),
    ).toEqual([a.id, b.id].sort());
  });
});

describe('asks: review tree by tree (#103)', () => {
  test('ask.trees groups open asks per top-level tree, in tree order, others loose', () => {
    const c = makeCore();
    const mk = (title: string, parentId?: string) =>
      c.cmd.tasks.create(c.ctx(), { title, ...(parentId === undefined ? {} : { parentId }) }).result
        .task;
    const a = mk('tree A');
    const a1 = mk('A1', a.id);
    const a2 = mk('A2', a.id);
    const a21 = mk('A2.1', a2.id);
    const b = mk('tree B');
    mk('tree C');
    const ask = (body: string, taskId?: string, routeTo?: 'captain') =>
      c.cmd.asks.create(c.ctx({ actor: 'system' }), {
        body,
        kind: 'verify_fail',
        ...(taskId === undefined ? {} : { taskId }),
        ...(routeTo === undefined ? {} : { routeTo }),
      }).result.ask;
    // Raised out of tree order on purpose.
    ask('b root', b.id);
    ask('a2.1', a21.id);
    ask('a1 first', a1.id);
    ask('a1 second', a1.id);
    ask('nobody', undefined);
    ask('for captain', a.id, 'captain');
    const answered = ask('answered', a.id);
    c.cmd.asks.dismiss(c.ctx(), { id: answered.id });

    const got = c.query.asks.trees({});
    expect(got.trees.map((t) => [t.title, t.asks.map((x) => x.body)])).toEqual([
      ['tree A', ['a1 first', 'a1 second', 'a2.1']],
      ['tree B', ['b root']],
    ]);
    expect(got.loose.map((x) => x.body)).toEqual(['nobody']);
    expect(c.query.asks.trees({ routeTo: 'captain' }).trees.map((t) => t.rootId)).toEqual([a.id]);
  });

  test('a task node carries its newest verdict', () => {
    const c = makeCore();
    const t = c.cmd.tasks.create(c.ctx(), { title: 't' }).result.task;
    expect(c.query.tasks.get({ id: t.id }).task.verdict).toBeNull();
    const rec = (result: 'pass' | 'fail' | 'partial', now: string, passed?: number) =>
      c.cmd.verdicts.record(c.ctx({ now }), {
        taskId: t.id,
        runId: null,
        verifierRunId: null,
        stage: passed === undefined ? 'commands' : 'verifier',
        result,
        ...(passed === undefined ? {} : { passed, total: 12 }),
        summary: 's',
      });
    rec('fail', '2026-12-16T10:00:00.000Z');
    rec('partial', '2026-12-16T10:05:00.000Z', 10);
    expect(c.query.tasks.get({ id: t.id }).task.verdict).toMatchObject({
      stage: 'verifier',
      result: 'partial',
      passed: 10,
      total: 12,
    });
  });
});

describe('asks: who closed it and why (#103 follow-up)', () => {
  test('answer, decide and dismiss record closedBy; dismiss keeps its reason', () => {
    const c = makeCore();
    const a = c.cmd.asks.create(c.ctx(), { body: 'q1' }).result.ask;
    expect(a).toMatchObject({ closedBy: null, closeReason: null });
    expect(c.cmd.asks.answer(c.ctx(), { id: a.id, text: 'yes' }).result.ask).toMatchObject({
      closedBy: 'user',
      closeReason: null,
    });
    const b = c.cmd.asks.create(c.ctx(), { body: 'q2' }).result.ask;
    c.cmd.asks.dismiss(c.ctx({ actor: 'system' }), { id: b.id, reason: 'verified again' });
    expect(c.query.asks.get(b.id).ask).toMatchObject({
      state: 'dismissed',
      closedBy: 'system',
      closeReason: 'verified again',
    });
  });
});
