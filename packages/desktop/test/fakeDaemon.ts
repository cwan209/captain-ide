import { mkdtempSync } from 'node:fs';
import { createServer, type Server, type Socket } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { FrameDecoder, encodeFrame } from '@captain/protocol';

/** A scripted captaind on a temp Unix socket: records frames, replies with whatever a test says. */
export class FakeDaemon {
  readonly path = join(mkdtempSync(join(tmpdir(), 'cap-desktop-')), 'd.sock');
  readonly received: unknown[] = [];
  readonly sockets: Socket[] = [];
  private server: Server | null = null;

  private readonly onFrame: (frame: Record<string, unknown>, sock: Socket) => void;

  constructor(onFrame: (frame: Record<string, unknown>, sock: Socket) => void) {
    this.onFrame = onFrame;
  }

  listen(): Promise<void> {
    this.server = createServer((sock) => {
      this.sockets.push(sock);
      const dec = new FrameDecoder();
      // After `attach` a terminal connection carries binary frames; JSON decoding stops there.
      let binary = false;
      sock.on('data', (chunk: Buffer) => {
        if (binary) return;
        for (const m of dec.push(new Uint8Array(chunk))) {
          this.received.push(m);
          this.onFrame(m as Record<string, unknown>, sock);
          if ((m as { t?: unknown }).t === 'attach') binary = true;
        }
      });
      sock.on('error', () => undefined);
    });
    const server = this.server;
    return new Promise((resolve) => server.listen(this.path, resolve));
  }

  static send(sock: Socket, frame: unknown): void {
    sock.write(encodeFrame(frame));
  }

  dropAll(): void {
    for (const s of this.sockets) s.destroy();
  }

  close(): Promise<void> {
    this.dropAll();
    const server = this.server;
    return new Promise((resolve) => {
      if (server === null) resolve();
      else
        server.close(() => {
          resolve();
        });
    });
  }
}

export const welcome = {
  t: 'welcome',
  protocol: '0.2.0',
  buildHash: 'test',
  actor: 'user',
  daemonEpoch: 7,
};

export async function until(check: () => boolean, ms = 2000): Promise<void> {
  const end = Date.now() + ms;
  while (!check()) {
    if (Date.now() > end) throw new Error('timed out waiting');
    await new Promise((r) => setTimeout(r, 5));
  }
}
