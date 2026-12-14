import { canTransition, newId, RunStateSchema, type RunState } from '@captain/protocol';
import fc from 'fast-check';
import { describe, expect, test } from 'vitest';
import { makeCore, newToken, type TestCore } from './helpers.ts';

function workerRun(c: TestCore) {
  const task = c.cmd.tasks.create(c.ctx(), { title: 't' }).result.task;
  return c.cmd.runs.create(c.ctx(), {
    taskId: task.id,
    role: 'worker',
    adapter: 'claude-code',
    model: 'sonnet',
    cwd: '/w',
    runToken: newToken(),
    logPath: '/l',
  }).result.run;
}

/** Drive a fresh run to `state` along a legal path. */
const PATH: Record<RunState, RunState[]> = {
  queued: [],
  starting: ['starting'],
  working: ['starting', 'working'],
  idle: ['starting', 'working', 'idle'],
  waiting_permission: ['starting', 'working', 'waiting_permission'],
  errored: ['starting', 'working', 'errored'],
  stuck: ['starting', 'stuck'],
  exited: ['starting', 'exited'],
  killed: ['killed'],
  interrupted: ['starting', 'interrupted'],
};

describe('runs', () => {
  test('create takes an id chosen by the daemon, once', () => {
    const c = makeCore();
    const task = c.cmd.tasks.create(c.ctx(), { title: 't' }).result.task;
    const id = newId('run');
    const params = {
      id,
      taskId: task.id,
      role: 'worker' as const,
      adapter: 'claude-code',
      model: 'sonnet',
      cwd: '/w',
      runToken: newToken(),
      logPath: `/runs/${id}/output.log`,
    };
    expect(c.cmd.runs.create(c.ctx(), params).result.run.id).toBe(id);
    expect(() => c.cmd.runs.create(c.ctx(), { ...params, runToken: newToken() })).toThrow(
      /already exists/,
    );
  });

  test('the transition command accepts exactly the protocol table', { timeout: 60_000 }, () => {
    const states = RunStateSchema.options;
    fc.assert(
      fc.property(fc.constantFrom(...states), fc.constantFrom(...states), (from, to) => {
        const c = makeCore();
        const run = workerRun(c);
        for (const s of PATH[from]) {
          c.cmd.runs.transition(c.ctx(), { id: run.id, to: s, confidence: 'certain' });
        }
        const attempt = () =>
          c.cmd.runs.transition(c.ctx(), { id: run.id, to, confidence: 'certain' });
        if (canTransition(from, to)) {
          expect(attempt().result.run.state).toBe(to);
        } else {
          const seq = c.query.events.lastSeq();
          expect(attempt).toThrow(expect.objectContaining({ code: 'conflict' }));
          expect(c.query.runs.get({ id: run.id }).run.state).toBe(from);
          expect(c.query.events.lastSeq()).toBe(seq);
        }
      }),
      { numRuns: 200 },
    );
  });

  test('the run token never reaches an event or the wire view', () => {
    const c = makeCore();
    const run = workerRun(c);
    c.cmd.runs.started(c.ctx(), {
      id: run.id,
      pid: 10,
      pgid: 10,
      sid: 10,
      pidStart: 'Mon',
      daemonEpoch: 1,
    });
    const all = JSON.stringify(c.query.events.read({}));
    expect(all).not.toContain(run.runToken);
    expect(JSON.stringify(c.query.runs.get({ id: run.id }))).not.toContain(run.runToken);
    expect(c.query.runs.get({ id: run.id }).run).not.toHaveProperty('pid');
    expect(c.query.runs.byToken(run.runToken)?.id).toBe(run.id);
    c.cmd.runs.transition(c.ctx(), {
      id: run.id,
      to: 'exited',
      confidence: 'certain',
      exitCode: 0,
    });
    expect(c.query.runs.byToken(run.runToken)).toBeNull();
  });

  test('ending a run records ended_at and exit code; usage and takeover emit events', () => {
    const c = makeCore();
    const run = workerRun(c);
    c.cmd.runs.transition(c.ctx(), { id: run.id, to: 'starting', confidence: 'guessed' });
    expect(c.cmd.runs.update(c.ctx(), { id: run.id, takenOver: true }).events[0]?.type).toBe(
      'run.updated',
    );
    const u = c.cmd.runs.usage(c.ctx(), { id: run.id, tokensIn: 100, ctxPct: 41 });
    expect(u.events[0]?.payload).toEqual({
      before: { tokensIn: 0, ctxPct: null },
      after: { tokensIn: 100, ctxPct: 41 },
    });
    const end = c.cmd.runs.transition(c.ctx(), {
      id: run.id,
      to: 'exited',
      confidence: 'certain',
      exitCode: 0,
    });
    expect(end.events[0]?.type).toBe('run.ended');
    expect(end.result.run).toMatchObject({ exitCode: 0, state: 'exited' });
    expect(end.result.run.endedAt).not.toBeNull();
  });

  test('touch updates liveness without events, and not after the end', () => {
    const c = makeCore();
    const run = workerRun(c);
    const out = c.cmd.runs.touch(c.ctx(), { id: run.id, signal: 'hook:PostToolUse' });
    expect(out.events).toEqual([]);
    expect(c.query.runs.get({ id: run.id }).run.lastSignal).toBe('hook:PostToolUse');
    c.cmd.runs.transition(c.ctx(), { id: run.id, to: 'killed', confidence: 'certain' });
    expect(c.cmd.runs.touch(c.ctx(), { id: run.id, signal: 'late' }).result.touched).toBe(false);
  });

  test('captain runs have no task, others must; list pages newest first', () => {
    const c = makeCore();
    const base = { adapter: 'claude-code', model: 'opus', cwd: '/', logPath: '/l' };
    expect(() =>
      c.cmd.runs.create(c.ctx(), { ...base, taskId: null, role: 'worker', runToken: newToken() }),
    ).toThrow();
    const cap = c.cmd.runs.create(c.ctx(), {
      ...base,
      taskId: null,
      role: 'captain',
      runToken: newToken(),
    }).result.run;
    const w = workerRun(c);
    const p1 = c.query.runs.list({ limit: 1 });
    expect(p1.items.map((r) => r.id)).toEqual([w.id]);
    const p2 = c.query.runs.list({ limit: 1, cursor: p1.nextCursor ?? '' });
    expect(p2.items.map((r) => r.id)).toEqual([cap.id]);
    expect(p2.nextCursor).toBeNull();
    expect(c.query.runs.list({ live: true }).items).toEqual([]);
    expect(c.query.runs.active().map((r) => r.id)).toEqual([cap.id, w.id]);
  });
});
