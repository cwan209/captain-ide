// Exploratory I101 (12/24, real Claude Code): after an outage of Claude's servers every worker went
// on by itself, but the person's message to Captain lay there until they wrote again; the same after
// the usage limit. Rust only.
import type { Ask, CaptainMessage } from '@captain/protocol';
import { afterEach, expect, describe, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { sleep, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const history = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items;

const told = async (w: World, why: string) =>
  (await history(w)).filter((m) => m.kind === 'user_text' && m.body.startsWith(why));
const answered = async (w: World) =>
  (await history(w)).some((m) => m.body === 'Here is your answer.');

describe.skipIf(!realDaemonAvailable())('Captain is stopped by', { timeout: 60_000 }, () => {
  test('an outage of Claude: it answers by itself once that is over', async () => {
    const w = await world({
      agents: { captain: 'captain-outage' },
      env: { CAPTAIN_CAPTAIN_TERMINAL: '1', CAPTAIN_TEST_OUTAGE_MS: '1000' },
    });
    await w.capJson`captain send ${'what is blocked?'}`;
    await until('the answer', () => answered(w));
    const notes = await told(w, "Claude's servers could not be reached");
    expect(notes).toHaveLength(2);
    for (const m of notes) {
      expect(m.origin).toBe('system');
      expect(m.body.match(/The person: what is blocked\?/g)).toHaveLength(1);
    }
    // Answered: nothing more comes.
    await sleep(6000);
    expect((await history(w)).filter((m) => m.kind === 'user_text')).toHaveLength(3);
  });

  test('the usage limit: with one card until then, also when nobody else waits', async () => {
    const w = await world({
      agents: { captain: 'captain-limit' },
      env: { CAPTAIN_CAPTAIN_TERMINAL: '1', CAPTAIN_TEST_LIMIT_MS: '2000' },
    });
    await w.capJson`captain send ${'what is blocked?'}`;
    await until('the answer', () => answered(w));
    const notes = await told(w, 'The usage limit was reached');
    expect(notes).toHaveLength(2);
    expect(notes[1]?.body).toContain('The person: what is blocked?');
    const cards = async () => (await w.capJson<{ items: Ask[] }>`ask list`).items;
    await until('the card to close', async () => (await cards()).every((a) => a.state !== 'open'));
    await sleep(5000);
    expect(await cards()).toHaveLength(1);
    expect((await history(w)).filter((m) => m.kind === 'user_text')).toHaveLength(3);
  });
});
