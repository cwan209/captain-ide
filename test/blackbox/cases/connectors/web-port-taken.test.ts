// The loopback web port carries agents' connectors. When another program holds it at start, the
// person is told, and the daemon takes it once it is free, without a restart (12/22).
import { createServer, type AddressInfo } from 'node:net';
import type { Ask } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(IMPL === 'ts' || !realDaemonAvailable())('a taken web port', () => {
  test('is a card until the port is free, then the daemon listens', async () => {
    const other = createServer();
    await new Promise<void>((r) => other.listen(0, '127.0.0.1', r));
    const { port } = other.address() as AddressInfo;
    try {
      const w = await world({ env: { CAPTAIN_WEB_PORT: String(port) } });
      const cards = async () =>
        (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.filter((a) =>
          a.body.includes(`web port ${String(port)}`),
        );
      await expect.poll(async () => (await cards()).length, { timeout: 20_000 }).toBe(1);

      await new Promise((r) => other.close(r));
      await expect.poll(async () => (await cards()).length, { timeout: 20_000 }).toBe(0);
      expect((await fetch(`http://127.0.0.1:${String(port)}/mcp/x`)).status).toBe(401);
    } finally {
      other.close();
    }
  }, 60_000);
});
