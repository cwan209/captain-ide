import { createCore, openDb, type Core, type Ctx } from '@captain/core';
import { RunIdSchema, type Run, type RunId, type RunState } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { Bus } from '../src/bus.ts';
import { Leaders } from '../src/domains/scheduler/leaders.ts';
import type { StartRunRequest } from '../src/domains/runs/index.ts';
import { quietLog } from './helpers.ts';

const ctx = (actor: 'user' | 'captain' | 'system' = 'user'): Ctx => ({
  actor,
  now: new Date().toISOString(),
});
const ready = { brief: 'b', acceptance: 'a' };

function setup(opts: { verifyTree?: (id: string) => Promise<void> } = {}) {
  const core = createCore(openDb(':memory:'));
  const started: StartRunRequest[] = [];
  const sent: { runId: RunId; text: string }[] = [];
  const stopped: RunId[] = [];
  let n = 0;
  const bus = new Bus();
  const leaders = new Leaders({
    core: () => core,
    startRun: (req) => {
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
      setRun(core, run.id, 'starting');
      return Promise.resolve(run as Run);
    },
    sendToRun: (runId, text) => {
      sent.push({ runId, text });
      return Promise.resolve();
    },
    stopRun: (runId) => {
      stopped.push(runId);
      return Promise.resolve();
    },
    now: () => new Date().toISOString(),
    defaultModel: 'haiku',
    bus,
    log: quietLog,
    ...(opts.verifyTree === undefined ? {} : { verifyTree: opts.verifyTree }),
  });
  // What the scheduler does: everything core commits reaches the leaders.
  const track = <T extends { events: Parameters<Leaders['observe']>[0] }>(out: T): T => {
    leaders.observe(out.events);
    return out;
  };
  return { core, leaders, started, sent, stopped, track };
}

function setRun(core: Core, runId: string, state: RunState) {
  core.cmd.runs.transition(ctx(), {
    id: RunIdSchema.parse(runId),
    to: state,
    confidence: 'certain',
  });
}

const task = (core: Core, title: string, parentId?: string, extra = {}) =>
  core.cmd.tasks.create(ctx(), {
    title,
    ...ready,
    ...(parentId === undefined ? {} : { parentId }),
    ...extra,
  }).result.task;

describe('leaders (§11)', () => {
  test('one leader per approved top-level task with work left, started once', async () => {
    const { core, leaders, started } = setup();
    task(core, 'card without subtasks');
    const draft = task(core, 'draft plan', undefined, { phase: 'draft' });
    task(core, 'x', draft.id);
    const root = task(core, 'Ship it', undefined, { model: 'sonnet' });
    task(core, 'a', root.id);

    await leaders.pass();
    expect(started.map((r) => [r.taskId, r.role, r.model])).toEqual([
      [root.id, 'leader', 'sonnet'],
    ]);
    expect(started[0]?.brief).toContain('## You lead this task');
    expect(started[0]?.brief).toContain(`capi task set ${root.id} --intent verify`);
    const leaderRunId = core.query.tasks.get({ id: root.id }).task.leaderRunId;
    expect(leaderRunId).not.toBeNull();

    // Again, and after the leader ends: no second leader.
    await leaders.pass();
    setRun(core, leaderRunId ?? '', 'exited');
    await leaders.pass();
    expect(started).toHaveLength(1);
  });

  test('tells its leader what changed below, in one message per pass', async () => {
    const { core, leaders, sent, track } = setup();
    const root = task(core, 'Ship it');
    const a = task(core, 'a', root.id);
    const b = task(core, 'b', root.id);
    await leaders.pass();
    const leader = core.query.tasks.get({ id: root.id }).task.leaderRunId ?? '';

    track(
      core.cmd.tasks.update(ctx('captain'), {
        id: a.id,
        expectVersion: 0,
        patch: { intent: 'verify' },
      }),
    );
    track(
      core.cmd.tasks.update(ctx(), { id: b.id, expectVersion: 0, patch: { intent: 'blocked' } }),
    );
    await leaders.pass();
    expect(sent).toHaveLength(1);
    expect(sent[0]?.runId).toBe(leader);
    expect(sent[0]?.text).toContain('"a" is now verify');
    expect(sent[0]?.text).toContain('"b" is now blocked');
    // The tree's state comes along, so the leader need not poll for it.
    expect(sent[0]?.text).toContain(`- ${a.id} "a": verify`);
    expect(sent[0]?.text).toContain('No open asks for you.');
    await leaders.pass();
    expect(sent).toHaveLength(1);
  });

  test('says when every subtask is done, and stops the leader once the task is finished', async () => {
    const { core, leaders, sent, stopped, track } = setup();
    const root = task(core, 'Ship it');
    const a = task(core, 'a', root.id);
    await leaders.pass();
    const leader = core.query.tasks.get({ id: root.id }).task.leaderRunId ?? '';
    for (const [v, intent] of [
      [0, 'verify'],
      [1, 'done'],
    ] as const) {
      track(core.cmd.tasks.update(ctx(), { id: a.id, expectVersion: v, patch: { intent } }));
    }
    await leaders.pass();
    expect(sent.at(-1)?.text).toContain('Every subtask is done');

    const v = core.query.tasks.get({ id: root.id }).task.version;
    core.cmd.tasks.update(ctx(), { id: root.id, expectVersion: v, patch: { intent: 'verify' } });
    core.cmd.tasks.update(ctx(), { id: root.id, expectVersion: v + 1, patch: { intent: 'done' } });
    await leaders.pass();
    expect(stopped).toEqual([leader]);
  });

  test('after a daemon restart it follows the resumed leader: news, all-done and stop reach it', async () => {
    const { core, leaders, sent, stopped, started, track } = setup();
    const root = task(core, 'Ship it');
    const a = task(core, 'a', root.id);
    await leaders.pass();
    const old = core.query.tasks.get({ id: root.id }).task.leaderRunId ?? '';
    // Restart: the old run is interrupted, a resumed run carries on its session.
    setRun(core, old, 'interrupted');
    const resumed = core.cmd.runs.create(ctx(), {
      taskId: root.id,
      role: 'leader',
      adapter: 'claude-code',
      model: 'haiku',
      cwd: '/tmp',
      resumedFrom: old,
      runToken: 'tok-resumed-0123456789abcdef',
      logPath: '/tmp/x.log',
    }).result.run;
    setRun(core, resumed.id, 'starting');

    track(
      core.cmd.tasks.update(ctx(), { id: a.id, expectVersion: 0, patch: { intent: 'verify' } }),
    );
    await leaders.pass();
    expect(core.query.tasks.get({ id: root.id }).task.leaderRunId).toBe(resumed.id);
    expect(started).toHaveLength(1);
    expect(sent.at(-1)).toMatchObject({ runId: resumed.id });

    track(core.cmd.tasks.update(ctx(), { id: a.id, expectVersion: 1, patch: { intent: 'done' } }));
    await leaders.pass();
    expect(sent.at(-1)?.text).toContain('Every subtask is done');
    for (const intent of ['verify', 'done'] as const) {
      const v = core.query.tasks.get({ id: root.id }).task.version;
      core.cmd.tasks.update(ctx(), { id: root.id, expectVersion: v, patch: { intent } });
    }
    await leaders.pass();
    expect(stopped).toEqual([resumed.id]);
  });

  test('with verification on its own, a finished tree is handed to it, not left to the leader', async () => {
    const verified: string[] = [];
    const { core, leaders, sent, track } = setup({
      verifyTree: (id) => {
        verified.push(id);
        return Promise.resolve();
      },
    });
    const root = task(core, 'Ship it');
    const a = task(core, 'a', root.id);
    await leaders.pass();
    for (const [v, intent] of [
      [0, 'verify'],
      [1, 'done'],
    ] as const) {
      track(core.cmd.tasks.update(ctx(), { id: a.id, expectVersion: v, patch: { intent } }));
    }
    await leaders.pass();
    expect(verified).toEqual([root.id]);
    expect(core.query.tasks.get({ id: root.id }).task.intent).toBe('verify');
    expect(sent.at(-1)?.text).toContain(
      'Every subtask of this task is done. Captain set it to verify',
    );
  });

  test('a task in the middle of the tree is verified once its own subtasks are done', async () => {
    const verified: string[] = [];
    const { core, leaders, sent, track } = setup({
      verifyTree: (id) => {
        verified.push(id);
        return Promise.resolve();
      },
    });
    const root = task(core, 'Ship it');
    const mid = task(core, 'Part A', root.id);
    const leaf = task(core, 'A1', mid.id);
    task(core, 'Part B', root.id);
    await leaders.pass();
    expect(verified).toEqual([]);
    for (const [v, intent] of [
      [0, 'verify'],
      [1, 'done'],
    ] as const) {
      track(core.cmd.tasks.update(ctx(), { id: leaf.id, expectVersion: v, patch: { intent } }));
    }
    await leaders.pass();
    // Part A, not the root: Part B is still open.
    expect(verified).toEqual([mid.id]);
    expect(core.query.tasks.get({ id: mid.id }).task.intent).toBe('verify');
    expect(core.query.tasks.get({ id: root.id }).task.intent).toBe('todo');
    expect(sent.at(-1)?.text).toContain('Every subtask of');
    expect(sent.at(-1)?.text).toContain('"Part A" is done');
    await leaders.pass();
    expect(verified).toEqual([mid.id]);
  });
  test("the daemon's own state changes reach the leader; its other edits do not", async () => {
    const { core, leaders, sent, track } = setup();
    const root = task(core, 'Ship it');
    const a = task(core, 'a', root.id);
    task(core, 'b', root.id);
    await leaders.pass();
    track(
      core.cmd.tasks.update(ctx('system'), {
        id: a.id,
        expectVersion: 0,
        patch: { intent: 'verify' },
      }),
    );
    track(
      core.cmd.tasks.update(ctx('system'), { id: a.id, expectVersion: 1, patch: { title: 'a2' } }),
    );
    await leaders.pass();
    const text = sent.at(-1)?.text ?? '';
    expect(text).toContain('"a" is now verify');
    expect(text.match(/is now/g)).toHaveLength(1);
  });
});
