import { CaptainError, FrameDecoder, PROTOCOL_VERSION, encodeFrame } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { adoptWsToken, createWebSocketTransport } from '../src/transport/websocket.ts';

/** Just enough of a browser WebSocket for the transport; the test plays the daemon. */
class FakeSocket {
  static readonly OPEN = 1;
  static last: FakeSocket | undefined;
  readonly sent: unknown[] = [];
  readyState = 0;
  binaryType = 'blob';
  onopen: (() => void) | null = null;
  onmessage: ((m: { data: unknown }) => void) | null = null;
  onclose: ((e: { code: number }) => void) | null = null;
  private readonly decoder = new FrameDecoder();

  readonly protocols: string[] | undefined;

  constructor(_url: string, protocols?: string[]) {
    this.protocols = protocols;
    FakeSocket.last = this;
  }

  send(data: Uint8Array): void {
    this.sent.push(...this.decoder.push(data));
  }

  close(): void {
    this.readyState = 3;
    this.onclose?.({ code: 1006 });
  }

  open(): void {
    this.readyState = FakeSocket.OPEN;
    this.onopen?.();
  }

  serve(frame: unknown): void {
    const bytes = encodeFrame(frame);
    const buf = new ArrayBuffer(bytes.byteLength);
    new Uint8Array(buf).set(bytes);
    this.onmessage?.({ data: buf });
  }

  welcome(): void {
    this.serve({
      t: 'welcome',
      protocol: PROTOCOL_VERSION,
      buildHash: 'dev',
      actor: 'user',
      daemonEpoch: 1,
    });
  }
}

const transport = (connectWaitMs?: number, token: () => string | null = () => 'tok') =>
  createWebSocketTransport({
    url: 'ws://127.0.0.1/ws',
    buildHash: 'dev',
    token,
    WebSocketImpl: FakeSocket as unknown as typeof WebSocket,
    ...(connectWaitMs === undefined ? {} : { connectWaitMs }),
  });

const socket = (): FakeSocket => {
  if (FakeSocket.last === undefined) throw new Error('no socket');
  return FakeSocket.last;
};

const ignore = (): void => undefined;

describe('websocket token', () => {
  test('the login redirect fragment is stored and removed from the address bar', () => {
    const store = new Map<string, string>();
    const storage = {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => void store.set(k, v),
    };
    const urls: string[] = [];
    const loc = { hash: '#captain-ws-token=abc_-1', pathname: '/', search: '?x=1' };
    expect(adoptWsToken(loc, storage, (u) => urls.push(u))).toBe('abc_-1');
    expect(urls).toEqual(['/?x=1']);
    // Later loads (no fragment) use the stored token; a new login replaces it.
    expect(adoptWsToken({ ...loc, hash: '' }, storage, (u) => urls.push(u))).toBe('abc_-1');
    expect(adoptWsToken({ ...loc, hash: '#captain-ws-token=new' }, storage, ignore)).toBe('new');
    expect(urls).toEqual(['/?x=1']);
  });

  test('no stored token and no fragment: null', () => {
    const storage = { getItem: () => null, setItem: ignore };
    expect(adoptWsToken({ hash: '', pathname: '/', search: '' }, storage, ignore)).toBeNull();
  });

  test('the socket offers captain.v1 and the token as subprotocols', () => {
    transport(undefined, () => 'sekret');
    expect(socket().protocols).toEqual(['captain.v1', 'captain-token.sekret']);
  });

  test('without a token no socket is opened and calls fail at once', async () => {
    FakeSocket.last = undefined;
    const t = transport(undefined, () => null);
    expect(FakeSocket.last).toBeUndefined();
    const states: string[] = [];
    t.onStatus((s) => states.push(s.state));
    expect(states).toEqual(['disconnected']);
    const err = await t.call('system.status', {}).catch((e: unknown) => e);
    expect(err).toBeInstanceOf(CaptainError);
  });
});

describe('websocket transport', () => {
  test('a call made before the handshake waits for it instead of failing', async () => {
    const t = transport();
    const ws = socket();
    ws.open();
    const answer = t.call('system.status', {}).catch((e: unknown) => e);
    await new Promise((r) => setTimeout(r, 10));
    expect(ws.sent.map((f) => (f as { t: string }).t)).toEqual(['hello']);

    ws.welcome();
    const req = ws.sent.at(-1) as { t: string; id: number; method: string };
    expect(req).toMatchObject({ t: 'req', method: 'system.status' });
    ws.serve({ t: 'res', id: req.id, ok: false, error: { code: 'not_found', message: 'x' } });
    const err = await answer;
    expect(err).toBeInstanceOf(CaptainError);
    expect((err as CaptainError).code).toBe('not_found');
  });

  test('with no handshake in time it fails as daemon_unavailable', async () => {
    const t = transport(20);
    socket().open();
    const err = await t.call('system.status', {}).catch((e: unknown) => e);
    expect((err as CaptainError).code).toBe('daemon_unavailable');
  });
});
