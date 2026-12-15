import { mkdtempSync, rmSync } from 'node:fs';
import { createServer, type Server, type Socket } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { ClientFrameSchema, encodeFrame, FrameDecoder } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { connect } from '../src/client.ts';

let dir = '';
let server: Server | null = null;

afterEach(() => {
  server?.close();
  server = null;
  if (dir) rmSync(dir, { recursive: true, force: true });
});

/** A daemon that speaks just enough of §9.1 to exercise the client. */
function serve(
  onFrame: (frame: unknown, reply: (f: unknown) => void, sock: Socket) => void,
): Promise<string> {
  dir = mkdtempSync(join(tmpdir(), 'cap-client-'));
  const path = join(dir, 'captaind.sock');
  server = createServer((sock) => {
    const dec = new FrameDecoder();
    sock.on('data', (chunk: Buffer) => {
      for (const f of dec.push(new Uint8Array(chunk)))
        onFrame(ClientFrameSchema.parse(f), (r) => sock.write(encodeFrame(r)), sock);
    });
  });
  return new Promise((resolve) =>
    server?.listen(path, () => {
      resolve(path);
    }),
  );
}

const opts = (socketPath: string) => ({
  socketPath,
  buildHash: 'dev',
  clientVersion: 'dev',
  connectTimeoutMs: 500,
});

describe('socket client', () => {
  test('handshake, then requests resolve by id even out of order', async () => {
    const reqs: unknown[] = [];
    const path = await serve((f, reply) => {
      const frame = f as { t: string; id?: number; method?: string };
      if (frame.t === 'hello')
        reply({ t: 'welcome', protocol: '0.2.0', buildHash: 'dev', actor: 'user', daemonEpoch: 1 });
      if (frame.t === 'req') {
        reqs.push(frame);
        const delay = frame.method === 'slow.call' ? 30 : 0;
        setTimeout(() => {
          reply({ t: 'res', id: frame.id, ok: true, result: { method: frame.method } });
        }, delay);
      }
    });
    const conn = await connect(opts(path));
    expect(conn.actor).toBe('user');
    const [a, b] = await Promise.all([
      conn.call('slow.call', {}),
      conn.call('fast.call', {}, { dryRun: true }),
    ]);
    expect(a).toEqual({ method: 'slow.call' });
    expect(b).toEqual({ method: 'fast.call' });
    expect(reqs[1]).toMatchObject({ opts: { dryRun: true } });
    conn.close();
  });

  test('error responses and handshake rejects become CaptainErrors', async () => {
    const path = await serve((f, reply) => {
      const frame = f as { t: string; id?: number };
      if (frame.t === 'hello')
        reply({
          t: 'welcome',
          protocol: '0.2.0',
          buildHash: 'dev',
          actor: 'external',
          daemonEpoch: 1,
        });
      if (frame.t === 'req')
        reply({
          t: 'res',
          id: frame.id,
          ok: false,
          error: { code: 'conflict', message: 'version 3 ≠ 2', data: { current: 3 } },
        });
    });
    const conn = await connect(opts(path));
    await expect(conn.call('task.update', {})).rejects.toMatchObject({
      code: 'conflict',
      exitCode: 4,
      data: { current: 3 },
    });
    conn.close();
    server?.close();

    const path2 = await serve((f, reply) => {
      if ((f as { t: string }).t === 'hello')
        reply({ t: 'reject', error: { code: 'version_mismatch', message: 'build abc ≠ dev' } });
    });
    await expect(connect(opts(path2))).rejects.toMatchObject({
      code: 'version_mismatch',
      exitCode: 6,
    });
  });

  test('no daemon, or a daemon that never answers, is daemon_unavailable (exit 6)', async () => {
    await expect(connect(opts('/nonexistent/captaind.sock'))).rejects.toMatchObject({
      code: 'daemon_unavailable',
      exitCode: 6,
    });
    const path = await serve(() => undefined);
    await expect(connect(opts(path))).rejects.toMatchObject({ code: 'daemon_unavailable' });
  });

  test('a daemon that dies mid-call fails the pending call instead of hanging', async () => {
    const path = await serve((f, reply, sock) => {
      const frame = f as { t: string };
      if (frame.t === 'hello')
        reply({ t: 'welcome', protocol: '0.2.0', buildHash: 'dev', actor: 'user', daemonEpoch: 1 });
      if (frame.t === 'req') sock.destroy();
    });
    const conn = await connect(opts(path));
    await expect(conn.call('task.get', {})).rejects.toMatchObject({ code: 'daemon_unavailable' });
  });
});
