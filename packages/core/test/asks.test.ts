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
