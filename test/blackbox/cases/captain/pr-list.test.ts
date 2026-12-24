// Real Claude, 12/24: while the person merged stacked PRs one by one, twelve messages came in twelve
// minutes. The PRs that wait now stand in one list, and a new one takes the place of the last.
import type { CaptainMessage } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('the list of PRs in the chat', { timeout: 60_000 }, () => {
  test('names the list it replaces, and the same list again is no message', async () => {
    const w = await world({ agents: { captain: 'captain-pr-list' } });
    await w.capJson`captain send ${'hello'}`;
    const history = async () =>
      (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items;
    await expect
      .poll(async () => (await history()).some((m) => m.body === 'Up.'), { timeout: 30_000 })
      .toBe(true);
    const items = await history();
    const said = items.filter((m) => m.origin === 'captain_say' && m.kind === 'assistant_text');
    expect(said.map((m) => m.body)).toEqual([
      '1. PR 7, 2. PR 8 after it',
      'Something else.',
      '1. PR 8',
    ]);
    const [first, , second] = said.map((m) => m.id);
    expect(items.filter((m) => m.body.startsWith('pr-list ')).map((m) => m.body)).toEqual([
      `pr-list ${String(first)} -`,
      `pr-list ${String(second)} ${String(first)}`,
    ]);
  });
});
