import { stat, unlink } from 'node:fs/promises';
import { connect, type Server } from 'node:net';
import { FrameDecoder, PROTOCOL_VERSION, encodeFrame } from '@captain/protocol';

/**
 * Is a daemon answering on `path`? Connect and hello; any welcome or reject means yes.
 * A leftover socket file with nobody behind it refuses the connection.
 */
export function probeDaemon(path: string, timeoutMs = 1000): Promise<boolean> {
  return new Promise((resolve) => {
    const sock = connect(path);
    const dec = new FrameDecoder();
    const done = (alive: boolean) => {
      clearTimeout(timer);
      sock.destroy();
      resolve(alive);
    };
    const timer = setTimeout(() => {
      done(false);
    }, timeoutMs);
    sock.once('error', () => {
      done(false);
    });
    sock.once('connect', () => {
      sock.write(
        encodeFrame({
          t: 'hello',
          protocol: PROTOCOL_VERSION,
          buildHash: 'probe',
          client: { kind: 'cli', version: 'probe' },
          mode: 'control',
        }),
      );
    });
    sock.on('data', (chunk: Buffer) => {
      try {
        if (dec.push(chunk).length > 0) done(true);
      } catch {
        done(true);
      }
    });
  });
}

function listen(server: Server, path: string): Promise<'ok' | 'in_use'> {
  return new Promise((resolve, reject) => {
    const onError = (err: NodeJS.ErrnoException) => {
      server.off('listening', onListening);
      if (err.code === 'EADDRINUSE') resolve('in_use');
      else reject(err);
    };
    const onListening = () => {
      server.off('error', onError);
      resolve('ok');
    };
    server.once('error', onError);
    server.once('listening', onListening);
    server.listen(path);
  });
}

export type Acquired = { ok: true; inode: number } | { ok: false; reason: 'another_daemon' };

/**
 * The socket is the lock (§7.1). Node has no flock, so:
 * bind; if the path is taken, probe it; alive → another daemon wins; dead → unlink and bind again.
 * Two daemons racing over a stale file can both unlink and bind; the one whose socket file was
 * replaced finds out through `stillOwner` and leaves, so at most one stays.
 */
export async function acquireSocket(server: Server, path: string): Promise<Acquired> {
  for (let attempt = 0; attempt < 3; attempt++) {
    if ((await listen(server, path)) === 'ok') {
      return { ok: true, inode: (await stat(path)).ino };
    }
    if (await probeDaemon(path)) return { ok: false, reason: 'another_daemon' };
    await unlink(path).catch(() => undefined);
  }
  return { ok: false, reason: 'another_daemon' };
}

/** Is the socket file at `path` still the one we bound? */
export async function stillOwner(
  path: string,
  inode: number,
): Promise<'yes' | 'replaced' | 'missing'> {
  try {
    return (await stat(path)).ino === inode ? 'yes' : 'replaced';
  } catch {
    return 'missing';
  }
}
