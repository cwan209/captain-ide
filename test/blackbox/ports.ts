import { createServer, type AddressInfo } from 'node:net';

/** A loopback port nothing listens on, for a daemon whose web port the test must know. */
export async function freePort(): Promise<number> {
  const probe = createServer();
  await new Promise<void>((r) => probe.listen(0, '127.0.0.1', r));
  const { port } = probe.address() as AddressInfo;
  await new Promise((r) => probe.close(r));
  return port;
}
