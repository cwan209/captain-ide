// #194: a worker that had asked a question polled `capi ask list` in a sleep loop. `capi ask create`
// now points at `capi wait`, and that wait really ends when the ask is answered.
import { shortId, type Ask } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('asks: waiting for an answer', { timeout: 60_000 }, () => {
  test('ask create names the wait; the wait ends when the ask is answered', async () => {
    const w = await world();
    const made =
      await w.cap`ask create ${'Postgres or SQLite for the cache?'} --route-to user --json`;
    expect(made.code).toBe(0);
    const { ask } = (made.envelope as { data: { ask: Ask } }).data;
    const wait = `capi wait --any ${shortId(ask.id)}:answered,dismissed --timeout 90s`;
    // stderr, so the --json envelope on stdout stays the only thing there.
    expect(made.stderr).toContain(wait);
    expect(made.stdout.trim().split('\n')).toHaveLength(1);

    const pending = w.capArgv([
      'wait',
      '--any',
      `${shortId(ask.id)}:answered,dismissed`,
      '--timeout',
      '30s',
      '--json',
    ]);
    await new Promise((r) => setTimeout(r, 500));
    await w.capJson`ask answer ${ask.id} --text ${'SQLite'}`;
    const r = await pending;
    expect(r.code).toBe(0);
    expect(r.envelope).toMatchObject({ ok: true, data: { outcome: 'met', index: 0 } });
  });
});
