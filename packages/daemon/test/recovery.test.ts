import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createCore, openDb, type RunRecord } from '@captain/core';
import type { RunState } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { createClock } from '../src/clock.ts';
import { stuckRuns } from '../src/domains/runs/reaper.ts';
import { testConfig, startTest, tmpHome, until } from './helpers.ts';

const cleanups: (() => Promise<void> | void)[] = [];
afterEach(async () => {
  for (const c of cleanups.splice(0).reverse()) await c();
});

function workdir(): string {
  const dir = mkdtempSync('/tmp/cpt-wt-');
  cleanups.push(() => {
    rmSync(dir, { recursive: true, force: true });
  });
  return dir;
}

/**
 * What a crashed daemon leaves: a run row that still says `was`, with a session and no process.
 * Written straight into the DB, then the daemon starts on that home as launchd would restart it.
 */
function crashedRun(home: string, was: 'idle' | 'working', cwd: string) {
  const db = openDb(testConfig(home).dbPath);
  const core = createCore(db);
  const ctx = { actor: 'system' as const, now: new Date().toISOString() };
  core.cmd.meta.startDaemon(ctx, { version: 'dev' });
  const { task } = core.cmd.tasks.create(ctx, { title: 'resume me', brief: 'do the thing' }).result;
  const { run } = core.cmd.runs.create(ctx, {
    taskId: task.id,
    role: 'worker',
    adapter: 'claude-code',
    model: 'opus',
    cwd,
    sessionRef: '0b0e7a3e-6a35-4b0c-9a51-3c2f9d1e8a11',
    runToken: 'z'.repeat(32),
    logPath: join(home, 'runs', 'old.log'),
  }).result;
  // pid 2^22-1: no such process, so the reconciler only has to mark it.
  core.cmd.runs.started(ctx, {
    id: run.id,
    pid: 4_194_303,
    pgid: 4_194_303,
    sid: 4_194_303,
    pidStart: 'Thu Jan  1 00:00:00 1970',
    daemonEpoch: 1,
  });
  core.cmd.runs.transition(ctx, { id: run.id, to: 'working', confidence: 'certain' });
  if (was === 'idle')
    core.cmd.runs.transition(ctx, { id: run.id, to: 'idle', confidence: 'certain' });
  db.close();
  return { taskId: task.id, runId: run.id };
}

async function restart(home: string, workspace: string) {
  const t = await startTest(home, { workspace, runs: { resumeGraceMs: 3000 } });
  cleanups.push(() => t.cleanup());
  return t;
}

describe('session recovery after a daemon crash (§7.5)', () => {
  test('an idle run is resumed on the same session, losslessly: no ask', async () => {
    const home = tmpHome();
    const cwd = workdir();
    const { runId } = crashedRun(home, 'idle', cwd);
    const t = await restart(home, cwd);
    const core = t.daemon.core;
    expect(core.query.runs.get({ id: runId }).run.state).toBe('interrupted');
    const next = core.query.runs.list({}).items.find((r) => r.resumedFrom === runId);
    expect(next).toMatchObject({ cwd, sessionRef: '0b0e7a3e-6a35-4b0c-9a51-3c2f9d1e8a11' });
    await until(
      () => core.query.runs.get({ id: next?.id ?? '' }).run.state === 'idle',
      8000,
      'idle',
    );
    expect(core.query.asks.list({}).items).toEqual([]);
    expect(t.daemon.runs.service.screen(next?.id ?? '').text).toContain('Nothing was lost');
  }, 20_000);

  test('idle but with background work at the crash is not lossless (Mac mini, 12/15)', async () => {
    const home = tmpHome();
    const cwd = workdir();
    const { runId } = crashedRun(home, 'idle', cwd);
    // What the Stop hook with background_tasks left behind in the run directory.
    mkdirSync(join(home, 'runs', runId), { recursive: true });
    writeFileSync(
      join(home, 'runs', runId, 'turn.json'),
      JSON.stringify({ backgroundWork: true, at: new Date().toISOString() }),
    );
    const t = await restart(home, cwd);
    const core = t.daemon.core;
    const next = core.query.runs.list({}).items.find((r) => r.resumedFrom === runId);
    expect(core.query.asks.list({}).items).toMatchObject([{ kind: 'interrupted', runId }]);
    await until(
      () => t.daemon.runs.service.screen(next?.id ?? '').text.includes('background tasks'),
      8000,
      'background note',
    );
  }, 20_000);

  test('a working run is resumed with a warning and an interrupted ask', async () => {
    const home = tmpHome();
    const cwd = workdir();
    const { runId } = crashedRun(home, 'working', cwd);
    const t = await restart(home, cwd);
    const core = t.daemon.core;
    const next = core.query.runs.list({}).items.find((r) => r.resumedFrom === runId);
    expect(next).toBeDefined();
    expect(core.query.asks.list({}).items).toMatchObject([{ kind: 'interrupted', runId }]);
    await until(
      () => t.daemon.runs.service.screen(next?.id ?? '').text.includes('may not have completed'),
      8000,
      'lossy note',
    );
  }, 20_000);

  test('a session that cannot be resumed falls back to a fresh session from the brief', async () => {
    const home = tmpHome();
    const cwd = workdir();
    writeFileSync(join(cwd, '.fake-no-session'), '');
    const { runId, taskId } = crashedRun(home, 'idle', cwd);
    const t = await restart(home, cwd);
    const core = t.daemon.core;
    const fresh = await until(
      () =>
        core.query.runs
          .list({})
          .items.find((r) => r.taskId === taskId && r.resumedFrom === null && r.id !== runId),
      8000,
      'fresh run',
    );
    expect(fresh.sessionRef).not.toBe('0b0e7a3e-6a35-4b0c-9a51-3c2f9d1e8a11');
    const resumed = core.query.runs.list({}).items.find((r) => r.resumedFrom === runId);
    expect(resumed?.state).toBe('exited');
    // The ask is written once the fresh run has started, a moment after its row appears.
    await until(() => core.query.asks.list({}).items.length > 0, 8000, 'ask');
    expect(core.query.asks.list({}).items).toMatchObject([
      { kind: 'interrupted', runId: fresh.id },
    ]);
    await until(
      () => t.daemon.runs.service.screen(fresh.id).text.includes('do the thing'),
      8000,
      'brief',
    );
  }, 20_000);

  test('a crash loop starts in safe mode: nothing resumed, run.start refused, an ask per run', async () => {
    const home = tmpHome();
    const cwd = workdir();
    const { runId } = crashedRun(home, 'idle', cwd);
    // Two more starts without a clean exit: with the next one, three crashes inside a minute.
    const db = openDb(testConfig(home).dbPath);
    const core0 = createCore(db);
    for (let i = 0; i < 2; i++)
      core0.cmd.meta.startDaemon(
        { actor: 'system', now: new Date().toISOString() },
        { version: 'dev' },
      );
    db.close();
    const t = await restart(home, cwd);
    expect(t.daemon.phase).toBe('safe_mode');
    const core = t.daemon.core;
    expect(core.query.runs.list({}).items.filter((r) => r.resumedFrom === runId)).toEqual([]);
    expect(core.query.asks.list({}).items).toMatchObject([{ kind: 'interrupted', runId }]);
  }, 20_000);

  test('a clean shutdown is not a crash', async () => {
    const home = tmpHome();
    const a = await startTest(home);
    await a.daemon.shutdown('test');
    const b = await startTest(home);
    cleanups.push(() => b.cleanup());
    expect(b.daemon.phase).toBe('ready');
  });
});

describe('reaper (§6.3)', () => {
  const base = Date.parse('2026-12-15T00:00:00.000Z');
  const run = (state: RunState, at: number, extra: Partial<RunRecord> = {}): RunRecord =>
    ({
      id: `r_${String(at)}`,
      state,
      takenOver: false,
      startedAt: new Date(base).toISOString(),
      lastSignalAt: new Date(base + at).toISOString(),
      lastOutputAt: null,
      costBaseUsd: null,
      ...extra,
    }) as RunRecord;
  const limits = { silentMs: 15 * 60_000, startingMs: 60_000 };

  test('working silent past the limit, starting past a minute; idle and taken-over never', () => {
    const now = base + 16 * 60_000;
    const runs = [
      run('working', 0),
      run('working', 2 * 60_000),
      run('starting', 14 * 60_000),
      run('idle', 0),
      run('working', 1, { takenOver: true }),
    ];
    expect(stuckRuns(runs, now, limits, () => undefined).map((r) => r.id)).toEqual([
      'r_0',
      `r_${String(14 * 60_000)}`,
    ]);
    // Terminal output counts as activity.
    expect(stuckRuns([run('working', 0)], now, limits, () => now - 1000)).toEqual([]);
  });

  test('the test clock moves the reaper: a silent working run goes stuck with an ask', async () => {
    const clock = createClock();
    const t = await startTest(undefined, { clock });
    cleanups.push(() => t.cleanup());
    const svc = t.daemon.runs.service;
    const { task } = t.daemon.core.cmd.tasks.create(
      { actor: 'user', now: clock.now() },
      { title: 'a task' },
    ).result;
    const r = await svc.startRun({
      taskId: task.id,
      role: 'worker',
      brief: 'first task',
      model: 'opus',
      cwd: workdir(),
    });
    await until(() => svc.get(r.id).state === 'idle', 8000, 'idle');
    // Force it to `working` the way a UserPromptSubmit would, then let 16 minutes pass.
    svc.ingestHook(r.id, 'UserPromptSubmit', { session_id: 'x', prompt: 'long one' });
    expect(svc.get(r.id).state).toBe('working');
    clock.advance(16 * 60_000);
    expect(svc.get(r.id)).toMatchObject({ state: 'stuck', confidence: 'guessed' });
    expect(t.daemon.core.query.asks.list({}).items).toMatchObject([{ kind: 'stuck', runId: r.id }]);
    // A late hook signal brings it back.
    svc.ingestHook(r.id, 'Stop', {
      session_id: 'x',
      last_assistant_message: 'done',
      background_tasks: [],
    });
    expect(svc.get(r.id).state).toBe('idle');
    // Every turn end is recorded for the next daemon (background work makes a resume lossy).
    const turnFile = join(t.config.runsDir, r.id, 'turn.json');
    await until(() => existsSync(turnFile), 3000, 'turn.json');
    expect(JSON.parse(readFileSync(turnFile, 'utf8'))).toMatchObject({ backgroundWork: false });
  }, 20_000);
});
