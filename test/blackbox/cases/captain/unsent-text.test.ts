// The person's words when Captain's terminal is not at an empty prompt (exploratory test 12/22,
// C16): with unsent text left there, a "yes, start" from the chat went through the inbox, and
// Captain refused it as another session's. Rust daemon only.
import type { Ask, CaptainMessage, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean> | boolean, ms = 30_000) {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

const inputs = (w: World) => w.agentLog().filter((e) => e.t === 'input');
const got = (w: World, text: string) => inputs(w).find((e) => String(e['text']).includes(text));
const box = (w: World) => w.agentLog().findLast((e) => e.t === 'stash' || e.t === 'box');
const waiting = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.filter((a) =>
    a.body.includes('could not be delivered'),
  );

/** Captain's run, once it answered `first` and what that leaves in its terminal shows. */
async function after(w: World, first: string, shows: string): Promise<string> {
  await w.capJson`captain send ${first}`;
  let id = '';
  await until(`"${shows}" on the screen`, async () => {
    id = (await w.capJson<{ run: Run | null }>`captain status`).run?.id ?? '';
    if (id === '') return false;
    return (await w.capJson<{ text: string }>`run screen ${id}`).text.includes(shows);
  });
  return id;
}

describe.skipIf(!realDaemonAvailable())(
  "the person's words and a terminal that is not at an empty prompt",
  { timeout: 120_000 },
  () => {
    const start = () =>
      world({ agents: { captain: 'captain-draft' }, env: { CAPTAIN_CAPTAIN_TERMINAL: '1' } });

    for (const [first, draft] of [
      ['leave text', 'half a thought'],
      ['leave command', '/rewind'],
    ] as const)
      test(`"${draft}" left unsent: the words arrive as the person's, the text stays`, async () => {
        const w = await start();
        await after(w, first, draft);
        for (const text of ['yes, go ahead', 'and one more']) {
          expect(await w.capJson`captain send ${text}`).toMatchObject({ outcome: 'delivered' });
          await until(`"${text}"`, () => got(w, text) !== undefined);
          expect(got(w, text)).toMatchObject({ via: 'paste', text });
          await until('the text back', () => box(w)?.['box'] === draft);
        }
        expect(inputs(w).some((e) => e['via'] === 'socket')).toBe(false);
      });

    test('a menu left open: the words wait with a card, then go as the person’s', async () => {
      const w = await start();
      await after(w, 'open menu', 'Select model');
      expect(await w.capJson`captain send ${'yes, go ahead'}`).toMatchObject({ outcome: 'queued' });
      expect(await w.capJson`captain send ${'second'}`).toMatchObject({ outcome: 'queued' });
      await until('the card', async () => (await waiting(w)).length === 1);
      expect((await waiting(w))[0]?.body).toContain('): yes, go ahead');
      expect(got(w, 'yes, go')).toBeUndefined();

      await until('both', () => got(w, 'second') !== undefined);
      expect(inputs(w).slice(-2)).toMatchObject([
        { via: 'paste', text: 'yes, go ahead' },
        { via: 'paste', text: 'second' },
      ]);
      await until('no card', async () => (await waiting(w)).length === 0);
    });

    test('many words in a row, while each takes a turn, arrive in the order they were sent', async () => {
      const w = await world({
        agents: { captain: 'captain-slow-turns' },
        env: { CAPTAIN_CAPTAIN_TERMINAL: '1' },
      });
      const sent = Array.from({ length: 8 }, (_, i) => `word ${String(i)}.`);
      for (const text of sent) await w.capJson`captain send ${text}`;
      const arrived = () => inputs(w).flatMap((e) => String(e['text']).match(/word \d+\./g) ?? []);
      await until('all of them', () => arrived().length >= sent.length, 60_000);
      expect(arrived()).toEqual(sent);
    });

    test('a waiting message can be taken back', async () => {
      const w = await start();
      await after(w, 'open menu', 'Select model');
      await w.capJson`captain send ${'never mind'}`;
      expect(await w.capJson`captain recall`).toMatchObject({
        text: 'never mind',
        outcome: 'withdrawn',
      });
      await w.capJson`captain send ${'this one'}`;
      await until('the next one', () => got(w, 'this one') !== undefined);
      expect(got(w, 'never mind')).toBeUndefined();
      expect(await waiting(w)).toEqual([]);
      const { items } = await w.capJson<{ items: CaptainMessage[] }>`captain history`;
      expect(items.filter((m) => m.kind === 'user_text').at(-1)?.body).toBe('this one');
    });

    // News that needs no answer goes along with the next message. Taken back with that one, Quoll
    // never read it (12/24).
    test('what went along with a message taken back goes with the next one', async () => {
      const w = await start();
      await after(w, 'open menu', 'Select model');
      const { task } = await w.capJson<{ task: Task }>`task new ${'KV cache'}`;
      await w.capJson`task delete ${task.id} --yes`;
      await w.capJson`captain send ${'never mind'}`;
      expect(await w.capJson`captain recall`).toMatchObject({ outcome: 'withdrawn' });
      await w.capJson`captain send ${'this one'}`;
      await until('the next one', () => got(w, 'this one') !== undefined);
      expect(got(w, 'this one')?.['text']).toContain('"KV cache" was deleted by the person');
    });
  },
);
