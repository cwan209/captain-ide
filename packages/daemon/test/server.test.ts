import { spawn } from 'node:child_process';
import { rmSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { METHOD_NAMES } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { probeDaemon } from '../src/lifecycle/singleInstance.ts';
import { PENDING, createHandlers } from '../src/server/handlers.ts';
import { controlClient, startTest, testConfig, tmpHome, until, userCredential } from './helpers.ts';

const cleanups: (() => Promise<void> | void)[] = [];
afterEach(async () => {
  for (const c of cleanups.splice(0).reverse()) await c();
});

async function daemon() {
  const t = await startTest();
  cleanups.push(() => t.cleanup());
  return t;
}

describe('handshake and dispatch', () => {
  test('user hello → welcome; status is ready', async () => {
    const { config } = await daemon();
    const c = await controlClient(config, userCredential(config));
    cleanups.push(() => {
      c.close();
    });
    expect(c.welcome).toMatchObject({
      t: 'welcome',
      actor: 'user',
      buildHash: 'dev',
      daemonEpoch: 1,
    });
    const res = await c.call('system.status');
    expect(res).toMatchObject({
      ok: true,
      result: { phase: 'ready', liveRuns: 0, pid: process.pid },
    });
    expect(await c.call('run.list')).toMatchObject({
      ok: true,
      result: { items: [], nextCursor: null },
    });
  });

  test('protocol mismatch and a wrong user key are rejected at hello', async () => {
    const { config } = await daemon();
    const old = await controlClient(config, userCredential(config), '0.0.1');
    cleanups.push(() => {
      old.close();
    });
    expect(old.welcome).toMatchObject({ t: 'reject', error: { code: 'version_mismatch' } });
    // Same major, newer minor (a capi updated before the daemon restarted): accepted.
    const newer = await controlClient(config, userCredential(config), '1.99.0');
    cleanups.push(() => {
      newer.close();
    });
    expect(newer.welcome).toMatchObject({ t: 'welcome' });
    const bad = await controlClient(config, { kind: 'user', key: 'x'.repeat(64) });
    cleanups.push(() => {
      bad.close();
    });
    expect(bad.welcome).toMatchObject({ t: 'reject', error: { code: 'forbidden' } });
    const fakeRun = await controlClient(config, {
      kind: 'run',
      runId: `r_${'0'.repeat(32)}` as never,
      token: 'not-a-real-token-1234',
    });
    cleanups.push(() => {
      fakeRun.close();
    });
    expect(fakeRun.welcome).toMatchObject({ t: 'reject', error: { code: 'forbidden' } });
  });

  test('errors: unknown method, bad params, permissions, not found, confirmation', async () => {
    const { config } = await daemon();
    const ext = await controlClient(config);
    cleanups.push(() => {
      ext.close();
    });
    expect(ext.welcome).toMatchObject({ actor: 'external' });
    expect(await ext.call('nope.nothing')).toMatchObject({ ok: false, error: { code: 'usage' } });
    expect(await ext.call('run.get', { id: 'zz' })).toMatchObject({
      ok: false,
      error: { code: 'validation' },
    });
    expect(
      await ext.call('run.signal', { event: 'Stop', payload: {}, at: new Date().toISOString() }),
    ).toMatchObject({
      ok: false,
      error: { code: 'forbidden' },
    });
    // external's run.send scope is 'token', which can't be checked yet: refused, not allowed.
    expect(await ext.call('run.send', { id: 'r_1234', text: 'hi' })).toMatchObject({
      ok: false,
      error: { code: 'forbidden' },
    });

    const user = await controlClient(config, userCredential(config));
    cleanups.push(() => {
      user.close();
    });
    expect(await user.call('task.delete', { id: 't_1234' }, { confirmed: true })).toMatchObject({
      ok: false,
      error: { code: 'not_found' },
    });
    expect(await user.call('run.stop', { id: 'r_1234' })).toMatchObject({
      ok: false,
      error: { code: 'confirm_required' },
    });
    expect(await user.call('run.stop', { id: 'r_1234' }, { confirmed: true })).toMatchObject({
      ok: false,
      error: { code: 'not_found' },
    });
    const who = await user.call('system.whoami');
    expect(who).toMatchObject({ ok: true, result: { kind: 'user', runId: null } });
  });

  test('handler table: every method has a handler or is pending on core, never both', () => {
    const handlers = Object.keys(
      createHandlers({
        core: () => ({}) as never,
        runs: () => ({}) as never,
        worktrees: () => ({}) as never,
        sources: () => ({}) as never,
        subscriptions: () => ({}) as never,
        verify: () => ({}) as never,
        planReviews: () => ({}) as never,
        planCheck: () => ({}) as never,
        backups: () => ({}) as never,
        cleanup: () => Promise.resolve(),
        captain: () => ({}) as never,
        connectors: () => ({}) as never,
        web: {} as never,
        clock: {} as never,
        testMode: true,
        limits: {} as never,
        bus: {} as never,
        log: {} as never,
        defaultModel: 'opus',
        status: () => ({}) as never,
      }),
    );
    for (const h of handlers) expect(METHOD_NAMES).toContain(h);
    expect(handlers.filter((h) => (PENDING as string[]).includes(h))).toEqual([]);
    expect([...handlers, ...PENDING].sort()).toEqual([...METHOD_NAMES].sort());
  });
});

describe('single instance', () => {
  test('a second daemon on the same home exits 0 and leaves the first alone', async () => {
    const first = await daemon();
    const entry = resolve(import.meta.dirname, '../src/main.ts');
    const child = spawn(process.execPath, [entry], {
      env: { ...process.env, CAPTAIN_HOME: first.home },
      stdio: 'ignore',
    });
    const code = await new Promise<number | null>((r) => child.on('exit', r));
    expect(code).toBe(0);
    expect(await probeDaemon(first.config.socketPath)).toBe(true);
  });

  test('two daemons started at once over a stale socket: exactly one survives', async () => {
    const home = tmpHome();
    cleanups.push(() => {
      rmSync(home, { recursive: true, force: true });
    });
    const entry = resolve(import.meta.dirname, '../src/main.ts');
    const env = { ...process.env, CAPTAIN_HOME: home };
    const procs = [0, 1].map(() => spawn(process.execPath, [entry], { env, stdio: 'ignore' }));
    const exits = procs.map((p) => new Promise<number | null>((r) => p.on('exit', r)));
    cleanups.push(() => {
      for (const p of procs) p.kill('SIGTERM');
    });
    const config = testConfig(home);
    await until(async () => probeDaemon(config.socketPath), 10_000, 'a daemon');
    const firstExit = await Promise.race(exits.map((e, i) => e.then((code) => ({ i, code }))));
    expect(firstExit.code).toBe(0);
    // The owner-check interval (2 s) has had time to make any double binder leave.
    await new Promise((r) => setTimeout(r, 2500));
    const alive = procs.filter((p) => p.exitCode === null && p.signalCode === null);
    expect(alive).toHaveLength(1);
    expect(await probeDaemon(join(home, 'captaind.sock'))).toBe(true);
  }, 20_000);
});
