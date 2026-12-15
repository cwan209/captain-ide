import { chmod } from 'node:fs/promises';
import { createServer, type Server } from 'node:net';
import { handleConnection, type ConnectionDeps } from './connection.ts';

/** Listen on the Unix socket, 0600 (§9.1). Binding is done by lifecycle/singleInstance. */
export function createSocketServer(deps: ConnectionDeps): Server {
  return createServer((sock) => {
    handleConnection(sock, deps);
  });
}

export async function restrictSocket(path: string): Promise<void> {
  await chmod(path, 0o600);
}
