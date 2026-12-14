import { CaptainError } from '@captain/protocol';
import { expect, test } from 'vitest';
import { createBridgeTransport } from '../src/renderer/bridgeTransport.ts';
import type { CaptainBridge, WireResult } from '../src/shared/bridge.ts';

function bridge(result: WireResult): CaptainBridge {
  return {
    call: () => Promise.resolve(result),
    subscribe: () => Promise.resolve('s1'),
    unsubscribe: () => undefined,
    openTerminal: () => Promise.reject(new Error('no')),
    confirm: () => Promise.resolve(false),
    onStatus: () => () => undefined,
  };
}

test('errors come back as CaptainError with code and hint', async () => {
  const t = createBridgeTransport(
    bridge({ ok: false, error: { code: 'conflict', message: 'changed', hint: 're-read' } }),
  );
  const err: unknown = await t.call('task.get', { id: 't_1234' }).catch((e: unknown) => e);
  expect(err).toBeInstanceOf(CaptainError);
  expect(err).toMatchObject({ code: 'conflict', hint: 're-read' });
});

test('results are validated against the method table', async () => {
  const bad = createBridgeTransport(bridge({ ok: true, result: { nodes: 'nope' } }));
  await expect(bad.call('task.tree', {})).rejects.toMatchObject({ code: 'internal' });
  const good = createBridgeTransport(bridge({ ok: true, result: { nodes: [], deps: [] } }));
  await expect(good.call('task.tree', {})).resolves.toEqual({ nodes: [], deps: [] });
});
