import {
  AskSchema,
  CaptainError,
  CommentThreadSchema,
  RunSchema,
  TaskDepSchema,
  TaskSchema,
  type Event,
  type RunId,
} from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { createMockTransport, defaultFixtures, fixtureId } from '../src/transport/mock/index.ts';

const tick = (ms = 5) => new Promise((r) => setTimeout(r, ms));
const T = (n: number) => fixtureId('t', n);

describe('fixtures', () => {
  test('match the protocol schemas', () => {
    const fx = defaultFixtures();
    for (const t of fx.tasks) TaskSchema.parse(t);
    for (const r of fx.runs) RunSchema.parse(r);
    for (const a of fx.asks) AskSchema.parse(a);
    for (const d of fx.deps) TaskDepSchema.parse(d);
    for (const c of fx.comments ?? []) CommentThreadSchema.parse(c);
  });

  test('ids are unique and their display tails differ', () => {
    const fx = defaultFixtures();
    const ids = [...fx.tasks, ...fx.runs, ...fx.asks].map((x) => x.id);
    expect(new Set(ids).size).toBe(ids.length);
    expect(new Set(ids.map((id) => id.slice(-8))).size).toBe(ids.length);
  });
});

describe('mock transport', () => {
  test('task.tree without a root lists top-level tasks only, with child rollups', async () => {
    const t = createMockTransport();
    const { nodes } = await t.call('task.tree', {});
    expect(nodes.every((n) => n.parentId === null)).toBe(true);
    const adapters = nodes.find((n) => n.id === T(1));
    expect(adapters?.badges).toMatchObject({ total: 4, done: 2, running: 1, asksForUser: 3 });
    const wiki = nodes.find((n) => n.id === T(9));
    expect(wiki?.badges.failed).toBe(1);
  });

  test('a short id resolves like the daemon does (unique tail)', async () => {
    const t = createMockTransport();
    const { task } = await t.call('task.get', { id: `t_${T(4).slice(-8)}` });
    expect(task.title).toBe('Codex adapter');
  });

  test('task.update enforces CAS', async () => {
    const t = createMockTransport();
    const { task } = await t.call('task.get', { id: T(5) });
    await t.call('task.update', { id: task.id, expectVersion: task.version, patch: { size: 'M' } });
    await expect(
      t.call('task.update', { id: task.id, expectVersion: task.version, patch: { size: 'L' } }),
    ).rejects.toMatchObject({ code: 'conflict' });
  });

  test('invalid params are rejected with a validation error', async () => {
    const t = createMockTransport();
    await expect(t.call('task.create', { title: '' })).rejects.toMatchObject({
      code: 'validation',
    });
  });

  test('subscribers get events for their topics only', async () => {
    const t = createMockTransport();
    const seen: Event[] = [];
    const runSeen: Event[] = [];
    t.subscribe(['task'], (e) => seen.push(e));
    t.subscribe(['run'], (e) => runSeen.push(e));
    await t.call('task.create', { title: 'New thing' });
    await tick();
    expect(seen.map((e) => e.type)).toEqual(['task.created']);
    expect(runSeen).toEqual([]);
  });

  test('a run starts, goes idle, and a second start on the same task is a conflict', async () => {
    const t = createMockTransport();
    const { task } = await t.call('task.create', { title: 'Try it' });
    const { run } = await t.call('run.start', { taskId: task.id });
    expect(run.state).toBe('starting');
    await expect(t.call('run.start', { taskId: task.id })).rejects.toMatchObject({
      code: 'conflict',
    });
    await tick(40);
    const after = await t.call('run.get', { id: run.id });
    expect(after.run.state).toBe('idle');
    const { task: node } = await t.call('task.get', { id: task.id });
    expect(node.displayState).toBe('running');
    expect(node.currentRunId).toBe(run.id);
  });

  test('destructive calls need confirmed', async () => {
    const t = createMockTransport();
    const live = fixtureId('r', 4);
    await expect(t.call('run.stop', { id: live })).rejects.toBeInstanceOf(CaptainError);
    const { run } = await t.call('run.stop', { id: live }, { confirmed: true });
    expect(run.state).toBe('exited');
  });

  test('terminal: snapshot first, then output; keystrokes only while taken over', async () => {
    const t = createMockTransport();
    const id = fixtureId('r', 4) as RunId;
    const ch = await t.openTerminal(id, { cols: 80, rows: 24 });
    const dec = new TextDecoder();
    let snapshot = '';
    let output = '';
    ch.onSnapshot((b) => (snapshot += dec.decode(b)));
    ch.onOutput((b) => (output += dec.decode(b)));
    await tick();
    expect(snapshot).toContain('Claude Code');

    ch.write('ignored');
    await tick();
    expect(output).toBe('');

    await t.call('run.takeover', { id, on: true });
    ch.write('hi\r');
    expect(output).toContain('hi');
    expect(output).toContain('(you typed) hi');

    await t.call('run.takeover', { id, on: false });
    output = '';
    ch.write('x');
    expect(output).toBe('');
    ch.close();
  });

  test('status changes reach listeners and calls fail while disconnected', async () => {
    const t = createMockTransport();
    const states: string[] = [];
    t.onStatus((s) => states.push(s.state));
    await tick();
    t.setStatus({ state: 'disconnected', retryInMs: 1000 });
    await expect(t.call('task.tree', {})).rejects.toMatchObject({ code: 'daemon_unavailable' });
    expect(states).toEqual(['connected', 'disconnected']);
  });
});

describe('mock connectors', () => {
  test('add, sign in, change roles, remove', async () => {
    const t = createMockTransport({ latencyMs: 0 });
    const url = 'https://mcp.example.test/mcp';
    const { connector } = await t.call('connector.add', { name: 'atl', url });
    expect(connector).toMatchObject({ roles: ['captain'], state: 'needs_login' });
    await expect(t.call('connector.add', { name: 'atl', url })).rejects.toThrow(CaptainError);

    const login = await t.call('connector.login', { name: 'atl' });
    expect(login.authorizeUrl).toMatch(/^https:/);
    await t.call('connector.complete', {
      url: 'http://127.0.0.1:4811/oauth/callback?code=c&state=atl',
    });
    const set = await t.call('connector.set', { name: 'atl', roles: ['captain', 'leader'] });
    expect(set.connector).toMatchObject({ state: 'connected', roles: ['captain', 'leader'] });

    expect((await t.call('connector.remove', { name: 'atl' }, { confirmed: true })).removed).toBe(
      true,
    );
    expect((await t.call('connector.list', {})).items).toEqual([]);
    await expect(t.call('connector.login', { name: 'atl' })).rejects.toThrow(CaptainError);
  });

  test('only https URLs are accepted', async () => {
    const t = createMockTransport({ latencyMs: 0 });
    await expect(
      t.call('connector.add', { name: 'atl', url: 'http://mcp.example.test/mcp' }),
    ).rejects.toThrow();
  });
});
