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
import {
  VERIFIER_POLICY,
  VerifyService,
  verifierModels,
  type CommandResult,
} from '../src/domains/verify/index.ts';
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
  const repos: string[] = [];
  const state = { value: 'clean' };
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
    worktreeOf: () => Promise.resolve({ path: '/wt', baseSha: 'abc123', repo: '/ws/alpha' }),
    worktreeState: () => Promise.resolve(state.value),
    routeFor: () => 'user',
    commands: (repo) => {
      repos.push(repo ?? '(none)');
      return opts.commands ?? [];
    },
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
    repos,
    handOver,
    intent,
    asks,
    setRun,
    state,
  };
}

describe('task.verify (§12, §13)', () => {
  test('a failing verify command sends the work back without starting a verifier', async () => {
    const s = setup({ commands: ['pnpm lint', 'pnpm test'], failing: 'pnpm lint' });
    s.handOver();
    await tick();
    expect(s.ran).toEqual(['pnpm lint']);
    // The task's own repository picks the commands (§15.1).
    expect(s.repos).toEqual(['/ws/alpha']);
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
    // The worker is FinishedTasks' to stop.
    expect(s.stopped).toEqual([verifierId]);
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
    // Once more, fresh; only a second silence reaches Needs you.
    expect(s.asks()).toEqual([]);
    expect(s.started).toHaveLength(2);
    const again = s.core.query.runs
      .list({ taskId: s.task.id })
      .items.find((r) => r.role === 'verifier' && r.id !== verifierId)?.id;
    if (again === undefined) throw new Error('no second verifier');
    s.setRun(again, 'working');
    s.setRun(again, 'idle');
    await tick();
    expect(s.asks()).toEqual([expect.objectContaining({ kind: 'stuck', taskId: s.task.id })]);
    expect(s.stopped).toEqual([verifierId, again]);
    expect(s.started).toHaveLength(2);
  });

  test('a verifier that changed the worktree has its verdict voided', async () => {
    const s = setup();
    s.handOver();
    await tick();
    const verifierId = s.core.query.runs
      .list({ taskId: s.task.id })
      .items.find((r) => r.role === 'verifier')?.id;
    if (verifierId === undefined) throw new Error('no verifier run');
    s.state.value = 'edited';
    s.verify.recordFromVerifier(verifierId, { result: 'pass', summary: 'looks fine' });
    await tick();
    expect(s.intent()).toBe('verify');
    expect(s.asks()).toEqual([expect.objectContaining({ kind: 'stuck' })]);
    expect(s.asks()[0]?.body).toContain('verdict is void');
  });
});

describe('cross-verify (§21.1, #40)', () => {
  const verifiersOf = (s: ReturnType<typeof setup>) =>
    s.core.query.runs.list({ taskId: s.task.id }).items.filter((r) => r.role === 'verifier');

  test('--verifiers takes a comma list or repeated flags, and not with --model', () => {
    expect(verifierModels(undefined, ['haiku,sonnet'], 'haiku')).toEqual(['haiku', 'sonnet']);
    expect(verifierModels(undefined, ['haiku', ' opus '], 'haiku')).toEqual(['haiku', 'opus']);
    expect(verifierModels('sonnet', undefined, 'haiku')).toEqual(['sonnet']);
    expect(verifierModels(undefined, [], 'haiku')).toEqual(['haiku']);
    expect(() => verifierModels('opus', ['haiku'], 'haiku')).toThrow(/not both/);
  });

  test('verifiers that disagree raise an ask and decide nothing', async () => {
    const s = setup();
    const out = await s.verify.verify(s.task.id, undefined, ['haiku', 'sonnet']);
    expect(out.verifierRunIds).toHaveLength(2);
    expect(s.started.map((r) => r.model)).toEqual(['haiku', 'sonnet']);
    s.handOver('user');
    const [a, b] = verifiersOf(s).sort((x, y) => (x.model < y.model ? -1 : 1));
    if (a === undefined || b === undefined) throw new Error('two verifiers expected');
    s.verify.recordFromVerifier(a.id, { result: 'pass', passed: 2, total: 2, summary: 'ok' });
    await tick();
    // Half the panel is no verdict yet.
    expect(s.asks()).toEqual([]);
    expect(s.intent()).toBe('verify');
    s.verify.recordFromVerifier(b.id, {
      result: 'partial',
      passed: 1,
      total: 2,
      summary: 'a2 missing',
    });
    await tick();
    const [ask] = s.asks();
    expect(ask).toMatchObject({ kind: 'verify_fail', routeTo: 'user' });
    expect(ask?.body).toContain('Verifiers disagree');
    expect(ask?.body).toContain('- haiku: pass 2/2: ok');
    expect(ask?.body).toContain('- sonnet: partial 1/2: a2 missing');
    expect(s.intent()).toBe('verify');
    expect(s.sent).toEqual([]);
    expect(s.stopped.sort()).toEqual([a.id, b.id].sort());
  });

  test('verifiers that agree act as one: PASS finishes, a shared FAIL reports every reason', async () => {
    const pass = setup();
    pass.handOver('user');
    await pass.verify.verify(pass.task.id, undefined, ['haiku,sonnet']);
    for (const r of verifiersOf(pass)) {
      pass.verify.recordFromVerifier(r.id, { result: 'pass', summary: 'ok' });
    }
    await tick();
    expect(pass.intent()).toBe('done');
    expect(pass.asks()).toEqual([]);

    const fail = setup();
    fail.handOver('user');
    await fail.verify.verify(fail.task.id, undefined, ['haiku', 'sonnet']);
    const scores = [2, 0];
    for (const r of verifiersOf(fail)) {
      fail.verify.recordFromVerifier(r.id, {
        result: 'partial',
        passed: scores.pop() ?? 0,
        total: 3,
        summary: `${r.model} says no`,
      });
    }
    await tick();
    const body = fail.asks()[0]?.body ?? '';
    expect(body).toMatch(/partial \(0\/3\)/);
    expect(body).toContain('haiku says no');
    expect(body).toContain('sonnet says no');
    expect(fail.intent()).toBe('todo');
  });

  test('one quiet verifier makes the panel stuck, with what the others said', async () => {
    const s = setup();
    await s.verify.verify(s.task.id, undefined, ['haiku', 'sonnet']);
    const [a, b] = verifiersOf(s);
    if (a === undefined || b === undefined) throw new Error('two verifiers expected');
    s.verify.recordFromVerifier(a.id, { result: 'pass', summary: 'ok' });
    s.setRun(b.id, 'working');
    s.setRun(b.id, 'idle');
    await tick();
    // The panel is started again once; quiet again, it is stuck.
    const second = verifiersOf(s).filter((r) => r.id !== a.id && r.id !== b.id);
    expect(second).toHaveLength(2);
    const [c, d] = second;
    if (c === undefined || d === undefined) throw new Error('two verifiers expected');
    s.verify.recordFromVerifier(c.id, { result: 'pass', summary: 'ok' });
    s.setRun(d.id, 'working');
    s.setRun(d.id, 'idle');
    await tick();
    expect(s.asks()).toEqual([expect.objectContaining({ kind: 'stuck' })]);
    expect(s.asks()[0]?.body).toContain('The others said');
  });
});
