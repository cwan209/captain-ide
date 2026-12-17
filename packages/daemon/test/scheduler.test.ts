import { createCore, openDb, type Core } from '@captain/core';
import { RunIdSchema, type Run, type RunState } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { Bus } from '../src/bus.ts';
import { Scheduler } from '../src/domains/scheduler/index.ts';
import type { StartRunRequest } from '../src/domains/runs/index.ts';
import { quietLog } from './helpers.ts';

const ctx = () => ({ actor: 'user' as const, now: new Date().toISOString() });
const ready = { brief: 'b', acceptance: 'a' };

function setup(maxWorkers = 3, fail: (req: StartRunRequest) => boolean = () => false) {
  const core = createCore(openDb(':memory:'));
  const started: StartRunRequest[] = [];
  let n = 0;
  const startRun = (req: StartRunRequest): Promise<Run> => {
    if (fail(req)) return Promise.reject(new Error('git worktree add failed'));
    started.push(req);
    const { run } = core.cmd.runs.create(ctx(), {
      taskId: req.taskId,
      role: req.role,
      adapter: 'claude-code',
      model: req.model,
      cwd: '/tmp',
      runToken: `tok-${++n}-0123456789abcdef`,
      logPath: '/tmp/x.log',
    }).result;
    return Promise.resolve(run);
  };
  const scheduler = new Scheduler({
    core: () => core,
    startRun,
    now: () => new Date().toISOString(),
    defaultModel: 'haiku',
    bus: new Bus(),
    log: quietLog,
    config: { enabled: true, maxWorkers, settleMs: 0 },
  });
  return { core, scheduler, started };
}

const task = (core: Core, title: string, parentId?: string, extra = {}) =>
  core.cmd.tasks.create(ctx(), {
    title,
    ...ready,
    ...(parentId === undefined ? {} : { parentId }),
    ...extra,
  }).result.task;

function setRun(core: Core, runId: string, state: RunState) {
  core.cmd.runs.transition(ctx(), {
    id: RunIdSchema.parse(runId),
    to: state,
    confidence: 'certain',
  });
}

describe('scheduler (§13)', () => {
  test('starts ready subtasks in batch order, never top-level tasks', async () => {
    const { core, scheduler, started } = setup();
    task(core, 'solo card');
    const root = task(core, 'root');
    const a = task(core, 'a', root.id, { model: 'sonnet' });
    const b = task(core, 'b', root.id);
    core.cmd.tasks.addDep(ctx(), { blockerId: a.id, blockedId: b.id });

    await scheduler.pass();
    expect(started.map((r) => r.taskId)).toEqual([a.id]);
    expect(started[0]).toMatchObject({ role: 'worker', model: 'sonnet' });
    expect(started[0]?.brief).toContain('# a');

    // b waits for a to be done, not for a's run to end.
    await scheduler.pass();
    expect(started).toHaveLength(1);
    for (const intent of ['verify', 'done'] as const) {
      const v = core.query.tasks.get({ id: a.id }).task.version;
      core.cmd.tasks.update(ctx(), { id: a.id, expectVersion: v, patch: { intent } });
    }
    await scheduler.pass();
    expect(started.map((r) => r.taskId)).toEqual([a.id, b.id]);
    expect(started[1]?.model).toBe('haiku');
  });

  test('drafts wait for approval; a blocked parent holds back its subtree', async () => {
    const { core, scheduler, started } = setup();
    const draft = task(core, 'draft', undefined, { phase: 'draft' });
    task(core, 'x', draft.id);
    const first = task(core, 'first');
    const later = task(core, 'later');
    task(core, 'later.1', later.id);
    core.cmd.tasks.addDep(ctx(), { blockerId: first.id, blockedId: later.id });
    await scheduler.pass();
    expect(started).toEqual([]);

    core.cmd.plans.approve(ctx(), { id: draft.id, expectVersion: 0 });
    await scheduler.pass();
    expect(started.map((r) => r.taskId)).toHaveLength(1);
  });

  test('a one-step plan (a top-level draft without subtasks) runs once approved', async () => {
    const { core, scheduler, started } = setup();
    task(core, 'card');
    const solo = task(core, 'solo', undefined, { phase: 'draft' });
    await scheduler.pass();
    expect(started).toEqual([]);

    core.cmd.plans.approve(ctx(), { id: solo.id, expectVersion: 0 });
    await scheduler.pass();
    expect(started.map((r) => r.taskId)).toEqual([solo.id]);
    expect(started[0]?.role).toBe('worker');
    await scheduler.pass();
    expect(started).toHaveLength(1);
  });

  test('caps live workers, counting ones started by hand', async () => {
    const { core, scheduler, started } = setup(2);
    const root = task(core, 'root');
    const kids = ['a', 'b', 'c', 'd'].map((t) => task(core, t, root.id));
    await scheduler.pass();
    expect(started).toHaveLength(2);
    // One ends: one more may start.
    const runId = core.query.tasks.get({ id: kids[0]?.id ?? '' }).task.currentRunId ?? '';
    setRun(core, runId, 'starting');
    setRun(core, runId, 'exited');
    await scheduler.pass();
    expect(started).toHaveLength(3);
  });

  test('never starts a task twice, even after its run ended without finishing it', async () => {
    const { core, scheduler, started } = setup();
    const root = task(core, 'root');
    const a = task(core, 'a', root.id);
    await scheduler.pass();
    const runId = core.query.tasks.get({ id: a.id }).task.currentRunId ?? '';
    setRun(core, runId, 'starting');
    setRun(core, runId, 'exited');
    await scheduler.pass();
    await scheduler.pass();
    expect(started).toHaveLength(1);
  });

  test('critical path first', async () => {
    const { core, scheduler, started } = setup(1);
    const root = task(core, 'root');
    task(core, 'short', root.id, { size: 'S' });
    const long = task(core, 'long', root.id, { size: 'L' });
    await scheduler.pass();
    expect(started.map((r) => r.taskId)).toEqual([long.id]);
  });

  test('a task that fails to start raises one ask and waits until it changes', async () => {
    let failing = true;
    const { core, scheduler, started } = setup(3, () => failing);
    const root = task(core, 'root');
    const a = task(core, 'a', root.id);
    await scheduler.pass();
    await scheduler.pass();
    const asks = core.query.asks.list({}).items;
    expect(asks).toHaveLength(1);
    expect(asks[0]).toMatchObject({ kind: 'stuck', taskId: a.id, routeTo: 'user' });

    failing = false;
    await scheduler.pass();
    expect(started).toHaveLength(0);
    core.cmd.tasks.update(ctx(), { id: a.id, expectVersion: 0, patch: { model: 'sonnet' } });
    await scheduler.pass();
    expect(started).toHaveLength(1);
  });
});
