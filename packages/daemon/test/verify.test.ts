import { createCore, openDb, type Ctx } from '@captain/core';
import {
  RunIdSchema,
  type Event,
  type Run,
  type RunId,
  type RunState,
  type TaskId,
} from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { Bus } from '../src/bus.ts';
import type { StartRunRequest } from '../src/domains/runs/index.ts';
import { VERIFIER_POLICY, VerifyService, type CommandResult } from '../src/domains/verify/index.ts';
import { quietLog } from './helpers.ts';

const now = () => new Date().toISOString();
const ctx = (actor: Ctx['actor'] = 'user'): Ctx => ({ actor, now: now() });
const tick = () => new Promise((r) => setTimeout(r, 0));

function setup(opts: { commands?: string[]; failing?: string; auto?: boolean } = {}) {
  const core = createCore(openDb(':memory:'));
  const bus = new Bus();
  // What the daemon does: every commit reaches the bus.
  const publish = <T extends { events: readonly Event[] }>(out: T): T => {
    bus.emit('core.events', out.events);
    return out;
  };
  const started: StartRunRequest[] = [];
  const sent: { runId: RunId; text: string }[] = [];
  const stopped: RunId[] = [];
  const ran: string[] = [];
  let n = 0;
  const makeRun = (taskId: TaskId, role: Run['role'], model = 'sonnet'): Run => {
    const { run } = publish(
      core.cmd.runs.create(ctx(), {
        taskId,
        role,
        adapter: 'claude-code',
        model,
        cwd: '/tmp',
        runToken: `tok-${++n}-0123456789abcdef`,
        logPath: '/tmp/x.log',
      }),
    ).result;
    setRun(run.id, 'starting');
    return core.query.runs.get({ id: run.id }).run;
  };
  const setRun = (id: string, to: RunState) => {
    const out = core.cmd.runs.transition(ctx(), {
      id: RunIdSchema.parse(id),
      to,
      confidence: 'certain',
    });
    publish(out);
    bus.emit('run.changed', core.query.runs.get({ id }).run);
  };
  const verify = new VerifyService({
    core: () => core,
    startRun: (req) => {
      started.push(req);
      return Promise.resolve(makeRun(req.taskId ?? ('' as TaskId), req.role, req.model));
    },
    sendToRun: (runId, text) => {
      sent.push({ runId, text });
      return Promise.resolve();
    },
    stopRun: (runId) => {
      stopped.push(runId);
      setRun(runId, 'killed');
      return Promise.resolve();
    },
    worktreeOf: () => Promise.resolve({ path: '/wt', baseSha: 'abc123' }),
    routeFor: () => 'user',
    commands: () => opts.commands ?? [],
    bus,
    log: quietLog,
    now,
    model: 'haiku',
    auto: opts.auto ?? true,
    commandTimeoutMs: 1000,
    runCommand: (command): Promise<CommandResult> => {
      ran.push(command);
      return Promise.resolve({
        command,
        ok: command !== opts.failing,
        output: command === opts.failing ? '2 tests failed' : 'ok',
      });
    },
  });
  verify.start();

  const task = publish(
    core.cmd.tasks.create(ctx(), { title: 'Add login', brief: 'b', acceptance: 'a1\na2' }),
  ).result.task;
  core.cmd.tasks.log(ctx(), { id: task.id, kind: 'evidence', text: 'tests pass' });
  const worker = makeRun(task.id, 'worker');
  setRun(worker.id, 'working');
  const handOver = (actor: Ctx['actor'] = `run:${worker.id}`) => {
    const v = core.query.tasks.get({ id: task.id }).task.version;
    publish(
      core.cmd.tasks.update(ctx(actor), {
        id: task.id,
        expectVersion: v,
        patch: { intent: 'verify' },
      }),
    );
  };
  const intent = () => core.query.tasks.get({ id: task.id }).task.intent;
  const asks = () => core.query.asks.list({}).items;
  return {
    core,
    verify,
    task,
    worker,
    started,
    sent,
    stopped,
    ran,
    handOver,
    intent,
    asks,
    setRun,
  };
}

describe('task.verify (§12, §13)', () => {
  test('a failing verify command sends the work back without starting a verifier', async () => {
    const s = setup({ commands: ['pnpm lint', 'pnpm test'], failing: 'pnpm lint' });
    s.handOver();
    await tick();
    expect(s.ran).toEqual(['pnpm lint']);
    expect(s.started).toEqual([]);
    const [v] = s.core.query.verdicts.list(s.task.id);
    expect(v).toMatchObject({ stage: 'commands', result: 'fail', runId: s.worker.id });
    expect(v?.summary).toContain('2 tests failed');
    expect(s.asks()).toEqual([
      expect.objectContaining({ kind: 'verify_fail', taskId: s.task.id, routeTo: 'user' }),
    ]);
    expect(s.intent()).toBe('todo');
    expect(s.sent[0]).toMatchObject({ runId: s.worker.id });
    expect(s.sent[0]?.text).toContain('set the task to verify again');
  });

  test('commands pass → a read-only verifier on haiku → PASS finishes the task', async () => {
    const s = setup({ commands: ['pnpm test'] });
    s.handOver();
    await tick();
    expect(s.started).toHaveLength(1);
    const req = s.started[0];
    expect(req).toMatchObject({ role: 'verifier', model: 'haiku', policy: VERIFIER_POLICY });
    expect(req?.brief).toContain('git diff abc123');
    expect(req?.brief).toContain('tests pass');
    expect(req?.brief).toContain('capi verdict record');

    const verifierId = s.core.query.runs
      .list({ taskId: s.task.id })
      .items.find((r) => r.role === 'verifier')?.id;
    if (verifierId === undefined) throw new Error('no verifier run');
    s.verify.recordFromVerifier(verifierId, {
      result: 'pass',
      passed: 2,
      total: 2,
      summary: 'all 2 criteria hold',
    });
    await tick();
    expect(s.intent()).toBe('done');
    expect(s.stopped.sort()).toEqual([s.worker.id, verifierId].sort());
    expect(s.core.query.verdicts.list(s.task.id).map((v) => [v.stage, v.result])).toEqual([
      ['verifier', 'pass'],
      ['commands', 'pass'],
    ]);
    // One verdict per verification.
    expect(() =>
      s.verify.recordFromVerifier(verifierId, { result: 'fail', summary: 'again' }),
    ).toThrow(/already has a verdict/);
  });

  test('PARTIAL goes back to the worker and to Needs you with the score', async () => {
    const s = setup();
    s.handOver();
    await tick();
    const verifierId = s.core.query.runs
      .list({ taskId: s.task.id })
      .items.find((r) => r.role === 'verifier')?.id;
    if (verifierId === undefined) throw new Error('no verifier run');
    s.verify.recordFromVerifier(verifierId, {
      result: 'partial',
      passed: 1,
      total: 2,
      summary: 'a2: no test for empty input',
    });
    await tick();
    expect(s.intent()).toBe('todo');
    expect(s.asks()[0]?.body).toContain('partial (1/2)');
    expect(s.asks()[0]?.body).toContain('a2: no test for empty input');
    expect(s.stopped).toEqual([verifierId]);
  });

  test('only an agent handing over starts it on its own; a person runs it by hand', async () => {
    const s = setup();
    s.handOver('user');
    await tick();
    expect(s.started).toHaveLength(0);
    const out = await s.verify.verify(s.task.id, 'sonnet');
    expect(out.verifierRunId).not.toBeNull();
    expect(s.started[0]?.model).toBe('sonnet');
    await expect(s.verify.verify(s.task.id)).rejects.toThrow(/already being verified/);
  });

  test('a verifier that stops without a verdict raises an ask', async () => {
    const s = setup();
    s.handOver();
    await tick();
    const verifierId = s.core.query.runs
      .list({ taskId: s.task.id })
      .items.find((r) => r.role === 'verifier')?.id;
    if (verifierId === undefined) throw new Error('no verifier run');
    s.setRun(verifierId, 'working');
    s.setRun(verifierId, 'idle');
    await tick();
    expect(s.asks()).toEqual([expect.objectContaining({ kind: 'stuck', taskId: s.task.id })]);
    expect(s.stopped).toEqual([verifierId]);
  });
});
