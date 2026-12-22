import { readFileSync } from 'node:fs';
import { createConnection } from 'node:net';
import { join } from 'node:path';
import {
  encodeFrame,
  encodeTerminalFrame,
  FrameDecoder,
  PROTOCOL_VERSION,
} from '@captain/protocol';
import type { World } from './harness.ts';

/** Presses keys in a run's terminal as the person who took it over, then hands it back. */
export async function pressKeys(w: World, runId: string, keys: string): Promise<void> {
  await w.capJson`run takeover ${runId} --on true`;
  const sock = createConnection(join(w.home, 'captaind.sock'));
  const dec = new FrameDecoder();
  const welcome = new Promise<void>((resolve, reject) => {
    sock.once('error', reject);
    sock.on('data', (d: Buffer) => {
      dec.feed(d);
      if (dec.next() !== undefined) resolve();
    });
  });
  const key = readFileSync(join(w.home, 'user.key'), 'utf8').trim();
  sock.write(
    encodeFrame({
      t: 'hello',
      protocol: PROTOCOL_VERSION,
      buildHash: 'dev',
      client: { kind: 'cli', version: '0' },
      mode: 'terminal',
      credential: { kind: 'user', key },
    }),
  );
  await welcome;
  sock.removeAllListeners('data');
  sock.resume();
  sock.write(encodeFrame({ t: 'attach', runId, cols: 80, rows: 24 }));
  sock.write(encodeTerminalFrame('input', new TextEncoder().encode(keys)));
  await new Promise((r) => setTimeout(r, 300));
  sock.destroy();
  await w.capJson`run takeover ${runId} --on false`;
}
