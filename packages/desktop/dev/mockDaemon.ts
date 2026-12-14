import { existsSync, mkdirSync, rmSync } from 'node:fs';
import { createServer, type Socket } from 'node:net';
import { join } from 'node:path';
import {
  CaptainError,
  ClientFrameSchema,
  FrameDecoder,
  PROTOCOL_VERSION,
  TerminalFrameDecoder,
  encodeFrame,
  encodeTerminalFrame,
  isMethodName,
  type ParamsOf,
} from '@captain/protocol';
import { createMockTransport } from '@captain/ui/mock';

/**
 * A stand-in captaind for running the real Electron shell before lines A–C land: the mock
 * Transport's data, served over the real socket protocol (§9.1). It exercises everything the
 * desktop shell does (handshake, calls, subscriptions, terminal frames) without core or ptys.
 *
 *   pnpm --filter @captain/desktop mock-daemon    # then, in another shell:
 *   pnpm --filter @captain/desktop build && pnpm --filter @captain/desktop start:mock
 */
const home = process.env['CAPTAIN_HOME'] ?? '/tmp/captain-mock';
mkdirSync(home, { recursive: true, mode: 0o700 });
const sockPath = join(home, 'captaind.sock');
if (existsSync(sockPath)) rmSync(sockPath);

const mock = createMockTransport({ latencyMs: 30 });
const enc = new TextEncoder();
let epoch = 1;

function welcome(sock: Socket) {
  sock.write(
    encodeFrame({
      t: 'welcome',
      protocol: PROTOCOL_VERSION,
      buildHash: 'mock',
      actor: 'user',
      daemonEpoch: epoch,
    }),
  );
}

function snapshotPayload(ansi: Uint8Array, cols: number, rows: number): Uint8Array {
  const header = enc.encode(JSON.stringify({ cols, rows, seq: 0 }));
  const out = new Uint8Array(4 + header.length + ansi.length);
  new DataView(out.buffer).setUint32(0, header.length, false);
  out.set(header, 4);
  out.set(ansi, 4 + header.length);
  return out;
}

const server = createServer((sock) => {
  const json = new FrameDecoder();
  const term = new TerminalFrameDecoder();
  let mode: 'control' | 'terminal' | null = null;
  let attached: { write: (d: Uint8Array) => void; close: () => void } | null = null;
  const subs = new Map<number, { close: () => void }>();

  sock.on('error', () => undefined);
  sock.on('close', () => {
    for (const s of subs.values()) s.close();
    attached?.close();
  });

  sock.on('data', (chunk: Buffer) => {
    const bytes = new Uint8Array(chunk);
    if (attached !== null) {
      for (const f of term.push(bytes)) if (f.type === 'input') attached.write(f.payload);
      return;
    }
    for (const raw of json.push(bytes)) {
      const parsed = ClientFrameSchema.safeParse(raw);
      if (!parsed.success) {
        sock.destroy();
        return;
      }
      const f = parsed.data;
      switch (f.t) {
        case 'hello':
          mode = f.mode;
          welcome(sock);
          break;
        case 'req': {
          const { id, method } = f;
          if (!isMethodName(method)) {
            sock.write(
              encodeFrame({
                t: 'res',
                id,
                ok: false,
                error: { code: 'not_found', message: method },
              }),
            );
            break;
          }
          mock.call(method, f.params as ParamsOf<typeof method>, f.opts).then(
            (result) => sock.write(encodeFrame({ t: 'res', id, ok: true, result })),
            (err: unknown) => {
              const e =
                err instanceof CaptainError ? err : new CaptainError('internal', String(err));
              sock.write(encodeFrame({ t: 'res', id, ok: false, error: e.toBody() }));
            },
          );
          break;
        }
        case 'sub':
          subs.set(
            f.id,
            mock.subscribe(
              f.topics,
              (event) => sock.write(encodeFrame({ t: 'evt', sub: f.id, event })),
              {
                ...(f.sinceSeq === undefined ? {} : { sinceSeq: f.sinceSeq }),
              },
            ),
          );
          break;
        case 'unsub':
          subs.get(f.id)?.close();
          subs.delete(f.id);
          break;
        case 'attach': {
          if (mode !== 'terminal') {
            sock.destroy();
            return;
          }
          const { cols, rows } = f;
          mock.openTerminal(f.runId, { cols, rows }).then(
            (ch) => {
              ch.onSnapshot((d) =>
                sock.write(encodeTerminalFrame('snapshot', snapshotPayload(d, cols, rows))),
              );
              ch.onOutput((d) => sock.write(encodeTerminalFrame('output', d)));
              ch.onEnded((i) =>
                sock.write(encodeTerminalFrame('ended', enc.encode(JSON.stringify(i)))),
              );
              attached = {
                write: (d) => {
                  ch.write(d);
                },
                close: () => {
                  ch.close();
                },
              };
            },
            () => sock.destroy(),
          );
          break;
        }
      }
    }
  });
});

server.listen(sockPath, () => {
  process.stdout.write(`mock captaind listening on ${sockPath}\n`);
});
process.on('SIGTERM', () => {
  epoch += 1;
  server.close();
  process.exit(0);
});
