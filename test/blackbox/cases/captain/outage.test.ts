// Exploratory I101 (12/24, real Claude Code): after an outage of Claude's servers every worker went
// on by itself, but the person's message to Captain lay there until they wrote again. Rust only.
import type { CaptainMessage } from '@captain/protocol';
import { afterEach, expect, describe, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { sleep, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const history = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items;

describe.skipIf(!realDaemonAvailable())('an outage of Claude', { timeout: 60_000 }, () => {
  test('Captain answers the message by itself once it is over', async () => {
    const w = await world({
      agents: { captain: 'captain-outage' },
      env: { CAPTAIN_CAPTAIN_TERMINAL: '1', CAPTAIN_TEST_OUTAGE_MS: '1000' },
    });
    await w.capJson`captain send ${'what is blocked?'}`;
    await until('the answer', async () =>
      (await history(w)).some((m) => m.body === 'Here is your answer.'),
    );
    const told = (await history(w)).filter(
      (m) => m.kind === 'user_text' && m.body.startsWith("Claude's servers could not be reached"),
    );
    expect(told).toHaveLength(2);
    for (const m of told) {
      expect(m.origin).toBe('system');
      expect(m.body.match(/The person: what is blocked\?/g)).toHaveLength(1);
    }
    // Answered: nothing more comes.
    await sleep(6000);
    expect((await history(w)).filter((m) => m.kind === 'user_text')).toHaveLength(3);
  });
});
