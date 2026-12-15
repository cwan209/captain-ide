import type { Event, TransportStatus } from '@captain/protocol';
import { afterEach, expect, test } from 'vitest';
import { DaemonClient } from '../src/main/daemonClient.ts';
import { FakeDaemon, until, welcome } from './fakeDaemon.ts';

const fakes: FakeDaemon[] = [];
const clients: DaemonClient[] = [];
afterEach(async () => {
  for (const c of clients.splice(0)) c.stop();
  for (const f of fakes.splice(0)) await f.close();
});

function client(path: string) {
  const c = new DaemonClient({
    socketPath: path,
    buildHash: 'test',
    clientVersion: '0.0.0',
    credential: () => ({ kind: 'user', key: 'k'.repeat(32) }),
    backoffMs: () => 20,
  });
  clients.push(c);
  return c;
}

const event = (seq: number): Event => ({
  seq,
  ts: '2026-12-14T10:00:00.000Z',
  actor: 'user',
  type: 'task.created',
  entity: 'task',
  entityId: 't_019b1c2e000070008000000100000001',
  payload: {},
  cmdId: null,
});

test('handshake sends hello with the user credential, then calls round-trip', async () => {
  const fake = new FakeDaemon((f, sock) => {
    if (f['t'] === 'hello') FakeDaemon.send(sock, welcome);
    if (f['t'] === 'req') {
      if (f['method'] === 'task.tree') {
        FakeDaemon.send(sock, { t: 'res', id: f['id'], ok: true, result: { nodes: [], deps: [] } });
      } else {
        FakeDaemon.send(sock, {
          t: 'res',
          id: f['id'],
          ok: false,
          error: { code: 'not_found', message: 'nope' },
        });
      }
    }
  });
  fakes.push(fake);
  await fake.listen();
  const c = client(fake.path);
  const statuses: TransportStatus[] = [];
  c.onStatus((s) => statuses.push(s));
  c.start();
  await until(() => c.status.state === 'connected');
  expect(c.status).toEqual({ state: 'connected', actor: 'user', daemonEpoch: 7 });
  expect(fake.received[0]).toMatchObject({
    t: 'hello',
    mode: 'control',
    client: { kind: 'desktop' },
    credential: { kind: 'user' },
  });

  await expect(c.call('task.tree', {}, undefined)).resolves.toEqual({
    ok: true,
    result: { nodes: [], deps: [] },
  });
  await expect(c.call('task.get', { id: 't_1234' }, undefined)).resolves.toMatchObject({
    ok: false,
    error: { code: 'not_found' },
  });
});

test('calls fail fast while disconnected; it reconnects and resubscribes from the last seq', async () => {
  let connections = 0;
  const fake = new FakeDaemon((f, sock) => {
    if (f['t'] === 'hello') {
      connections += 1;
      FakeDaemon.send(sock, welcome);
    }
    if (f['t'] === 'sub' && connections === 1) {
      FakeDaemon.send(sock, { t: 'evt', sub: f['id'], event: event(41) });
      FakeDaemon.send(sock, { t: 'evt', sub: f['id'], event: event(42) });
    }
  });
  fakes.push(fake);
  await fake.listen();
  const c = client(fake.path);
  expect(await c.call('task.tree', {}, undefined)).toMatchObject({
    ok: false,
    error: { code: 'daemon_unavailable' },
  });

  const seen: number[] = [];
  c.subscribe('s1', ['task'], undefined, (e) => seen.push(e.seq));
  c.start();
  await until(() => seen.length === 2);

  fake.dropAll();
  await until(() => c.status.state === 'disconnected');
  await until(() => connections === 2 && c.status.state === 'connected');
  await until(() => fake.received.filter((f) => (f as { t: string }).t === 'sub').length === 2);
  const subs = fake.received.filter((f) => (f as { t: string }).t === 'sub');
  expect(subs[1]).toMatchObject({ topics: ['task'], sinceSeq: 42 });
});

test('version mismatch is reported, not retried fast', async () => {
  const fake = new FakeDaemon((f, sock) => {
    if (f['t'] === 'hello') {
      FakeDaemon.send(sock, {
        t: 'reject',
        error: { code: 'version_mismatch', message: 'old', data: { buildHash: 'abc123' } },
      });
    }
  });
  fakes.push(fake);
  await fake.listen();
  const c = client(fake.path);
  c.start();
  await until(() => c.status.state === 'version_mismatch');
  expect(c.status).toEqual({
    state: 'version_mismatch',
    daemonBuild: 'abc123',
    clientBuild: 'test',
  });
  await new Promise((r) => setTimeout(r, 100));
  expect(fake.received.length).toBe(1);
});

test('a garbage frame closes the connection instead of crashing main', async () => {
  const fake = new FakeDaemon((f, sock) => {
    if (f['t'] === 'hello') sock.write(Buffer.from([0, 0, 0, 3, 0x7b, 0x7b, 0x7b]));
  });
  fakes.push(fake);
  await fake.listen();
  const c = client(fake.path);
  c.start();
  await until(() => c.status.state === 'disconnected');
});

test('a hint rides on the disconnected status until the daemon answers', async () => {
  const fake = new FakeDaemon((f, sock) => {
    if (f['t'] === 'hello') FakeDaemon.send(sock, welcome);
  });
  fakes.push(fake);
  const c = new DaemonClient({
    socketPath: fake.path,
    buildHash: 'test',
    clientVersion: '0.0.0',
    credential: () => undefined,
    backoffMs: () => 60_000,
  });
  clients.push(c);
  c.start();
  await until(() => c.status.state === 'disconnected');
  c.setHint('starting captaind');
  expect(c.status).toMatchObject({ state: 'disconnected', hint: 'starting captaind' });
  await fake.listen();
  // The backoff says a minute; retrySoon reconnects now that something should be listening.
  c.retrySoon(10);
  expect(c.status).toMatchObject({ state: 'disconnected', retryInMs: 10 });
  await until(() => c.status.state === 'connected');
  c.stop();
  expect('hint' in c.status).toBe(false);
});
