import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import {
  decodeSnapshot,
  encodeTerminalFrame,
  type AgentEventEnvelope,
  type RunId,
} from '@captain/protocol';
import headless from '@xterm/headless';
import { afterEach, describe, expect, test } from 'vitest';
import type { BusEvents } from '../src/bus.ts';
import { controlClient, startTest, terminalClient, until, userCredential } from './helpers.ts';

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

async function setup(trust: 'trusted' | 'untrusted' | 'unknown' = 'trusted', graceMs?: number) {
  const t = await startTest(undefined, {
    runs: {
      trust: () => Promise.resolve(trust),
      ...(graceMs === undefined ? {} : { graceMs }),
    },
  });
  cleanups.push(() => t.cleanup());
  const events: AgentEventEnvelope[] = [];
  const needs: BusEvents['run.needs_user'][] = [];
  t.daemon.bus.on('run.agent_event', (e) => events.push(e));
  t.daemon.bus.on('run.needs_user', (e) => needs.push(e));
  const svc = t.daemon.runs.service;
  const { task } = t.daemon.core.cmd.tasks.create(
    { actor: 'user', now: new Date().toISOString() },
    { title: 'a task' },
  ).result;
  const start = (cwd = workdir()) =>
    svc.startRun({ taskId: task.id, role: 'worker', brief: 'first task', model: 'opus', cwd });
  return { ...t, svc, events, needs, start };
}

describe('a worker run with a fake claude in a pty', () => {
  test('hooks flow through capi hook into run state; send, screen, stop', async () => {
    // The graceful stop waits for the SessionEnd hook, a `capi hook` process. The helpers' 300 ms
    // grace is shorter than that under load (a parallel typecheck in pre-push), and the SIGTERM that
    // follows cut the hook off. 5 s is the daemon's default.
    const { svc, events, start, config } = await setup('trusted', 5000);
    const run = await start();
    expect(run.state).toBe('starting');

    // SessionStart, UserPromptSubmit and Stop all go through `capi hook` → run.signal.
    await until(() => events.some((e) => e.event.t === 'turn_ended'), 8000, 'first turn_ended');
    expect(events.map((e) => e.event.t)).toEqual([
      'session_started',
      'turn_started',
      'user_input',
      'turn_ended',
    ]);
    expect(events.at(-1)?.event).toEqual({
      t: 'turn_ended',
      lastMessage: 'did first task',
      backgroundWork: false,
    });
    await until(() => svc.get(run.id).state === 'idle', 3000, 'idle');

    // The fake has no inbox socket, so delivery falls back to a paste at the empty prompt.
    await until(() => svc.screen(run.id).atInputPrompt, 3000, 'prompt');
    expect(await svc.sendToRun(run.id, 'second task', 'user')).toBe('delivered');
    await until(
      () => events.filter((e) => e.event.t === 'turn_ended').length === 2,
      8000,
      'second turn',
    );
    expect(svc.screen(run.id).text).toContain('working on: second task');

    // The same through the socket API, as the user.
    const c = await controlClient(config, userCredential(config));
    cleanups.push(() => {
      c.close();
    });
    expect(await c.call('run.get', { id: run.id.slice(-8).replace(/^/, 'r_') })).toMatchObject({
      ok: true,
      result: { run: { id: run.id, state: 'idle', lastSignal: 'hook:Stop' } },
    });
    // Take-over: the person's keystrokes reach the pty, and the flag is on the run row.
    expect(await c.call('run.takeover', { id: run.id, on: true })).toMatchObject({
      ok: true,
      result: { run: { id: run.id, takenOver: true } },
    });
    const typing = await terminalClient(config, run.id);
    await typing.next('snapshot');
    typing.send(encodeTerminalFrame('input', new TextEncoder().encode('typed by hand\r')));
    await until(() => svc.screen(run.id).text.includes('working on: typed by hand'), 8000, 'typed');
    typing.close();
    expect(await c.call('run.takeover', { id: run.id, on: false })).toMatchObject({
      ok: true,
      result: { run: { takenOver: false } },
    });

    // Graceful stop types /exit, which only happens at an empty prompt.
    await until(() => svc.screen(run.id).atInputPrompt, 3000, 'prompt before stop');
    const stopped = await c.call('run.stop', { id: run.id }, { confirmed: true });
    expect(stopped).toMatchObject({ ok: true, result: { run: { state: 'killed' } } });
    expect(events.at(-1)?.event).toEqual({ t: 'session_ended', reason: 'prompt_input_exit' });
  }, 30_000);

  test('terminal: snapshot then live output; re-attach shows the same screen', async () => {
    const { svc, events, start, config } = await setup();
    const run = await start();
    await until(() => events.some((e) => e.event.t === 'turn_ended'), 8000, 'turn');

    const t1 = await terminalClient(config, run.id);
    const snap1 = decodeSnapshot((await t1.next('snapshot')).payload);
    expect(snap1.data).toContain('working on: first task');
    // Input is ignored unless the run is taken over.
    t1.send(encodeTerminalFrame('input', new TextEncoder().encode('ignored\r')));
    t1.close();

    // Replay the second snapshot into a fresh terminal: what a reopened window would show.
    const t2 = await terminalClient(config, run.id);
    const snap2 = decodeSnapshot((await t2.next('snapshot')).payload);
    const term = new headless.Terminal({
      cols: snap2.cols,
      rows: snap2.rows,
      allowProposedApi: true,
    });
    await new Promise<void>((r) => {
      term.write(snap2.data, r);
    });
    const shown: string[] = [];
    for (let i = 0; i < term.rows; i++)
      shown.push(term.buffer.active.getLine(i)?.translateToString(true) ?? '');
    expect(shown.join('\n')).toContain('working on: first task');
    expect(shown.join('\n')).not.toContain('ignored');

    expect(await svc.sendToRun(run.id, 'live one', 'user')).toBe('delivered');
    await until(
      () =>
        t2.frames.some(
          (f) => f.type === 'output' && new TextDecoder().decode(f.payload).includes('live one'),
        ),
      5000,
      'live output',
    );
    await svc.stopRun(run.id, { force: true });
    const ended = JSON.parse(new TextDecoder().decode((await t2.next('ended')).payload)) as {
      state: string;
    };
    expect(ended.state).toBe('killed');
    t2.close();
    term.dispose();
  }, 30_000);
});

describe('spawn failure', () => {
  test('the run leaves queued (killed, spawn_failed) and the error reaches the caller', async () => {
    // Anything supervisor.start throws counts, e.g. node-pty's "posix_spawnp failed".
    const t = await startTest(undefined, {
      runs: { trust: () => Promise.reject(new Error('posix_spawnp failed.')) },
    });
    cleanups.push(() => t.cleanup());
    const ctx = { actor: 'user' as const, now: new Date().toISOString() };
    const { task } = t.daemon.core.cmd.tasks.create(ctx, { title: 't' }).result;
    const svc = t.daemon.runs.service;
    await expect(
      svc.startRun({ taskId: task.id, role: 'worker', brief: 'b', model: 'opus', cwd: workdir() }),
    ).rejects.toThrow('posix_spawnp');
    expect(svc.list({}).items).toMatchObject([{ state: 'killed', lastSignal: 'spawn_failed' }]);
  });
});

describe('workspace trust (spike §8): never answered by keystroke, never written', () => {
  test('known-untrusted directory: no spawn, run stays queued, a person is asked', async () => {
    const { start, needs, svc } = await setup('untrusted');
    const run = await start();
    expect(run.state).toBe('queued');
    expect(run.lastSignal).toBe('blocked:workspace_trust');
    expect(svc.list({ live: true }).items).toEqual([]);
    expect(needs).toMatchObject([{ runId: run.id, kind: 'workspace_trust' }]);
  });

  test('dialog on screen: reported as blocked → stuck, nothing typed', async () => {
    const t = await setup('unknown');
    const { start, needs, svc } = t;
    const cwd = workdir();
    writeFileSync(`${cwd}/.fake-untrusted`, '');
    const run = await start(cwd);
    await until(() => svc.get(run.id).state === 'stuck', 5000, 'stuck');
    expect(svc.get(run.id)).toMatchObject({
      lastSignal: 'blocked:workspace_trust',
      confidence: 'guessed',
    });
    expect(needs.map((n) => n.kind)).toEqual(['workspace_trust']);
    // A message now must not be typed into the dialog.
    expect(await svc.sendToRun(run.id, 'yes', 'user')).toBe('asked_user');
    expect(svc.get(run.id).state).toBe('stuck');
    const open = () =>
      t.daemon.core.query.asks
        .list({ state: 'open' })
        .items.filter((a) => a.runId === run.id && a.kind === 'stuck');
    expect(open()).toHaveLength(1);
    const undelivered = () =>
      t.daemon.core.query.asks
        .list({ state: 'open' })
        .items.filter((a) => a.runId === run.id && a.kind === 'question');
    expect(undelivered().map((a) => a.body)).toEqual([
      expect.stringContaining('could not be delivered safely'),
    ]);
    await svc.stopRun(run.id, { force: true });
    // #149: the run is over, so "it is stuck" is moot and must not linger in Needs you; nor does
    // a message nobody is left to receive (12/17).
    await until(() => open().length === 0, 5000, 'stuck ask dismissed');
    await until(() => undelivered().length === 0, 5000, 'undelivered ask dismissed');
  }, 20_000);
});

describe('sessions and credentials', () => {
  test('resume refuses a live session; run tokens authenticate only their run', async () => {
    const { start, svc } = await setup();
    const run = await start();
    await expect(
      svc.startRun({
        taskId: null,
        role: 'worker',
        brief: 'x',
        model: 'opus',
        cwd: '/tmp',
        resume: { from: run.id },
      }),
    ).rejects.toThrow(/still live/);
    expect(svc.verifyToken(run.id, 'wrong-token-wrong-token-xx')).toBeNull();
    expect(svc.verifyToken(`r_${'1'.repeat(32)}` as RunId, 'whatever-whatever-1')).toBeNull();
    await svc.stopRun(run.id, { force: true });
  }, 20_000);
});
