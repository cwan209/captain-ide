import { execFileSync, spawn } from 'node:child_process';
import { existsSync, rmSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { listProcesses } from '../src/domains/runs/supervisor.ts';
import { controlClient, startTest, tmpHome, tmpRepo, until, userCredential } from './helpers.ts';

const cleanups: (() => Promise<void> | void)[] = [];
afterEach(async () => {
  for (const c of cleanups.splice(0).reverse()) await c();
});

describe('daemon on core', () => {
  test('task → run.start → idle, all over the socket; events replay and stream', async () => {
    const workspace = tmpRepo();
    cleanups.push(() => {
      rmSync(workspace, { recursive: true, force: true });
    });
    const t = await startTest(undefined, { workspace });
    cleanups.push(() => t.cleanup());
    const c = await controlClient(t.config, userCredential(t.config));
    cleanups.push(() => {
      c.close();
    });

    const created = await c.call('task.create', {
      title: 'Write the README',
      brief: 'one paragraph',
    });
    expect(created).toMatchObject({ ok: true, result: { task: { title: 'Write the README' } } });
    const taskId = (created['result'] as { task: { id: string } }).task.id;

    // Subscribe from the start: task.created must be replayed, run events must follow live.
    const evts: { type: string }[] = [];
    c.onFrame((f) => {
      if (f['t'] === 'evt') evts.push(f['event'] as { type: string });
    });
    c.send({ t: 'sub', id: 99, topics: ['task', 'run'], sinceSeq: 0 });

    const started = await c.call('run.start', { taskId });
    expect(started).toMatchObject({
      ok: true,
      result: {
        run: { state: 'starting', role: 'worker', cwd: join(t.config.worktreesDir, taskId) },
      },
    });
    // The run works in the task's own worktree, on the task's branch (issue #58).
    const wt = join(t.config.worktreesDir, taskId);
    expect(existsSync(join(wt, 'README.md'))).toBe(true);
    const runId = (started['result'] as { run: { id: string } }).run.id;

    const waited = await c.call('events.wait', {
      any: [{ kind: 'run', id: runId, states: ['idle'] }],
      timeoutMs: 8000,
    });
    expect(waited).toMatchObject({ ok: true, result: { outcome: 'met', index: 0 } });
    await until(() => evts.some((e) => e.type === 'run.state_changed'), 3000, 'run events');
    expect(evts[0]?.type).toBe('task.created');
    expect(evts.map((e) => e.type)).toEqual(expect.arrayContaining(['run.created', 'run.started']));

    const stopped = await c.call('run.stop', { id: runId, force: true }, { confirmed: true });
    expect(stopped).toMatchObject({ ok: true, result: { run: { state: 'killed' } } });
    await until(() => evts.some((e) => e.type === 'run.ended'), 3000, 'run.ended');

    // Delete (§5.9): a dry run frees nothing; the real one removes the run's directory too.
    const runDir = join(t.config.runsDir, runId);
    expect(existsSync(runDir)).toBe(true);
    const preview = await c.call('task.delete', { id: taskId }, { dryRun: true });
    expect(preview).toMatchObject({ ok: true, result: { tasks: 1, runs: 1 } });
    expect((preview['result'] as { bytesFreed: number }).bytesFreed).toBeGreaterThan(0);
    expect(existsSync(runDir)).toBe(true);
    expect(await c.call('task.delete', { id: taskId })).toMatchObject({
      ok: false,
      error: { code: 'confirm_required' },
    });
    const deleted = await c.call('task.delete', { id: taskId }, { confirmed: true });
    expect(deleted).toMatchObject({ ok: true, result: { tasks: 1, runs: 1 } });
    expect(existsSync(runDir)).toBe(false);
    // Its worktree went with it, and the branch too: it held nothing main lacks.
    expect(existsSync(wt)).toBe(false);
    expect(
      execFileSync('git', ['branch', '--list', `captain/${taskId}`], { cwd: workspace }).toString(),
    ).toBe('');
    expect(await c.call('task.get', { id: taskId })).toMatchObject({
      ok: false,
      error: { code: 'not_found' },
    });
  }, 30_000);

  test("comment events stream to 'task' subscribers (TUI plan page, #164)", async () => {
    const workspace = tmpRepo();
    cleanups.push(() => {
      rmSync(workspace, { recursive: true, force: true });
    });
    const t = await startTest(undefined, { workspace });
    cleanups.push(() => t.cleanup());
    const c = await controlClient(t.config, userCredential(t.config));
    cleanups.push(() => {
      c.close();
    });
    const evts: { type: string; entity: string }[] = [];
    c.onFrame((f) => {
      if (f['t'] === 'evt') evts.push(f['event'] as { type: string; entity: string });
    });
    c.send({ t: 'sub', id: 7, topics: ['task'], sinceSeq: 0 });
    const created = await c.call('task.create', { title: 'Plan', brief: 'retry with jitter' });
    const taskId = (created['result'] as { task: { id: string } }).task.id;
    const added = await c.call('comment.add', {
      taskId,
      field: 'brief',
      quote: 'jitter',
      body: 'full jitter?',
    });
    const threadId = (added['result'] as { thread: { id: string } }).thread.id;
    await c.call('comment.resolve', { threadId });
    await until(() => evts.some((e) => e.type === 'comment.resolved'), 3000, 'comment events');
    expect(
      evts.filter((e) => e.type.startsWith('comment.')).map((e) => [e.type, e.entity]),
    ).toEqual([
      ['comment.added', 'task'],
      ['comment.resolved', 'task'],
    ]);
  });

  test('restart: a run the old daemon left live is killed, interrupted, and asked about', async () => {
    const home = tmpHome();
    const a = await startTest(home);
    const ctx = { actor: 'user' as const, now: new Date().toISOString() };
    const { task } = a.daemon.core.cmd.tasks.create(ctx, { title: 't' }).result;
    const sleeper = spawn('sleep', ['300'], { detached: true, stdio: 'ignore' });
    cleanups.push(() => {
      sleeper.kill('SIGKILL');
    });
    const pid = sleeper.pid ?? 0;
    const start = await until(
      async () => (await listProcesses()).find((p) => p.pid === pid)?.start,
      3000,
      'ps',
    );
    const { run } = a.daemon.core.cmd.runs.create(ctx, {
      taskId: task.id,
      role: 'worker',
      adapter: 'claude-code',
      model: 'opus',
      cwd: '/tmp',
      runToken: 'x'.repeat(32),
      logPath: 'output.log',
    }).result;
    a.daemon.core.cmd.runs.started(ctx, {
      id: run.id,
      pid,
      pgid: pid,
      sid: pid,
      pidStart: start,
      daemonEpoch: 1,
    });
    // A crash, as far as the DB knows: the row stays live; the new daemon must clean up.
    await a.daemon.shutdown('test');

    const b = await startTest(home);
    cleanups.push(() => b.cleanup());
    expect(b.daemon.epoch).toBe(2);
    expect(b.daemon.core.query.runs.get({ id: run.id }).run.state).toBe('interrupted');
    await until(
      async () => !(await listProcesses()).some((p) => p.pid === pid),
      3000,
      'sleep killed',
    );
    const asks = b.daemon.core.query.asks.list({});
    expect(asks.items).toMatchObject([{ kind: 'interrupted', runId: run.id }]);
  }, 20_000);

  test('restart: a run left queued (never spawned) is killed, not counted as interrupted', async () => {
    const home = tmpHome();
    const a = await startTest(home);
    const ctx = { actor: 'user' as const, now: new Date().toISOString() };
    const { task } = a.daemon.core.cmd.tasks.create(ctx, { title: 't' }).result;
    const { run } = a.daemon.core.cmd.runs.create(ctx, {
      taskId: task.id,
      role: 'worker',
      adapter: 'claude-code',
      model: 'opus',
      cwd: '/tmp',
      runToken: 'y'.repeat(32),
      logPath: 'output.log',
    }).result;
    await a.daemon.shutdown('test');

    const b = await startTest(home);
    cleanups.push(() => b.cleanup());
    expect(b.daemon.core.query.runs.get({ id: run.id }).run).toMatchObject({
      state: 'killed',
      lastSignal: 'reconciler:never_started',
    });
    expect(b.daemon.core.query.asks.list({}).items).toEqual([]);
  }, 20_000);
});
