// Taking back a message to Captain (1.37, Luke 12/22): one Captain never read is withdrawn, one it
// already works on stops its turn, an answered one stays. Rust daemon only.
import type { CaptainMessage, Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

interface Recalled {
  messageId: string | null;
  text: string;
  outcome: 'withdrawn' | 'stopped';
}

async function until(what: string, fn: () => Promise<boolean> | boolean, ms = 30_000) {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

const rows = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items;
const run = async (w: World) => (await w.capJson<{ run: Run | null }>`captain status`).run;
const said = async (w: World, text: string) =>
  (await rows(w)).filter((m) => m.kind === 'user_text' && m.body.includes(text));
const mark = async (w: World, id: string | null) =>
  (await rows(w)).find((m) => m.kind === 'event' && m.body.startsWith(`recalled ${id ?? '?'} `))
    ?.body;
/** What reached the agent as a turn of its own or in one, in order. */
const inputs = (w: World) =>
  w
    .agentLog()
    .filter((e) => e.t === 'input')
    .map((e) => String(e['text']));

async function answered(w: World): Promise<string> {
  await w.capJson`captain send ${'hello'}`;
  await until('the first answer', async () => (await rows(w)).some((m) => m.body === 'Answered.'));
  await until('idle', async () => (await run(w))?.state === 'idle');
  return (await run(w))?.id ?? '';
}

/** As the desktop sends to a live Captain. */
async function say(w: World, id: string, text: string): Promise<void> {
  await w.capJson`run send ${id} --text ${text}`;
  await until(`"${text}" in the history`, async () => (await said(w, text)).length === 1);
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'taking back a message to Captain',
  { timeout: 120_000 },
  () => {
    const start = () =>
      world({
        agents: { captain: 'captain-recall' },
        env: { CAPTAIN_CAPTAIN_TERMINAL: '1' },
      });

    test('withdraws a message nothing came of yet, and Captain takes the next one', async () => {
      const w = await start();
      const id = await answered(w);
      await say(w, id, 'ponder this');
      const r = await w.capJson<Recalled>`captain recall`;
      expect(r).toMatchObject({ text: 'ponder this', outcome: 'withdrawn' });
      expect(await mark(w, r.messageId)).toMatch(/withdrawn$/);
      await until('idle', async () => (await run(w))?.state === 'idle');
      await say(w, id, 'the edited words');
      await until(
        'the answer',
        async () => (await rows(w)).filter((m) => m.body === 'Answered.').length === 2,
      );
      // Typed as the person's, not passed on through the inbox: the box was left empty.
      expect(w.agentLog().find((e) => e['text'] === 'the edited words')?.['via']).toBe('paste');
    });

    // Claude's input box ran these itself: `/clear` emptied Captain's memory without a sign.
    test('reads a slash command or a bare exit as words, and shows them as written', async () => {
      const w = await start();
      const id = await answered(w);
      for (const text of ['/clear', '/Users/luke/a.rs is wrong', 'exit']) {
        await say(w, id, text);
        await until('idle', async () => (await run(w))?.state === 'idle');
        expect((await said(w, text))[0]?.body).toBe(text);
        const typed = w.agentLog().find((e) => String(e['text']).startsWith(`> ${text}`));
        expect(typed?.['via']).toBe('paste');
        // Without this line Haiku believed the command had run and "forgot" what it still knew.
        expect(String(typed?.['text']).includes('No command ran')).toBe(!text.includes('/a.rs'));
      }
      await say(w, id, '/ponder this');
      expect(await w.capJson<Recalled>`captain recall`).toMatchObject({
        text: '/ponder this',
        outcome: 'withdrawn',
      });
    });

    test('stops a turn that already put something out, and says so', async () => {
      const w = await start();
      const id = await answered(w);
      await say(w, id, 'dig here');
      await until('output', async () =>
        (await w.capJson<{ text: string }>`run screen ${id}`).text.includes('Digging'),
      );
      const r = await w.capJson<Recalled>`captain recall`;
      expect(r).toMatchObject({ text: 'dig here', outcome: 'stopped' });
      expect(await mark(w, r.messageId)).toMatch(/stopped$/);
      await until('idle', async () => (await run(w))?.state === 'idle');
    });

    test('takes one message out of the queue; the turn and the other one go on', async () => {
      const w = await start();
      const id = await answered(w);
      await say(w, id, 'ponder first');
      await say(w, id, 'second words');
      await say(w, id, 'third words');
      const r = await w.capJson<Recalled>`captain recall`;
      expect(r).toMatchObject({ text: 'third words', outcome: 'withdrawn' });
      expect((await run(w))?.state).toBe('working');
      expect(w.agentLog().some((e) => e.t === 'interrupt')).toBe(false);
      await until(
        'the other message sent again',
        () => inputs(w).filter((t) => t === 'second words').length === 2,
      );
      expect(await said(w, 'second words')).toHaveLength(1);
      // The next one back is the other queued message, then the one worked on.
      expect((await w.capJson<Recalled>`captain recall`).text).toBe('second words');
      expect((await w.capJson<Recalled>`captain recall`).text).toBe('ponder first');
    });

    test('withdraws a message that waited and then got a turn of its own', async () => {
      const w = await start();
      const id = await answered(w);
      await say(w, id, 'nap a little');
      await say(w, id, 'ponder next');
      await until('the first answer', async () => (await rows(w)).some((m) => m.body === 'Slept.'));
      // As real Claude: no hook says the queued message is being worked on.
      await until('the queued one taken', async () => {
        const r = await run(w);
        return r?.state === 'idle' && r.agentStatus === 'working';
      });
      const r = await w.capJson<Recalled>`captain recall`;
      expect(r).toMatchObject({ text: 'ponder next', outcome: 'withdrawn' });
    });

    test('an answered message stays', async () => {
      const w = await start();
      await answered(w);
      const r = await w.cap`captain recall --json`;
      expect(r.envelope).toMatchObject({ ok: false, error: { code: 'conflict' } });
      expect(await said(w, 'hello')).toHaveLength(1);
    });

    test('the first message of a new session takes the session with it', async () => {
      const w = await start();
      await w.capJson`captain send ${'ponder the start'}`;
      await until('working', async () => (await run(w))?.state === 'working');
      const old = (await run(w))?.id;
      const r = await w.capJson<Recalled>`captain recall`;
      expect(r).toMatchObject({ text: 'ponder the start', outcome: 'withdrawn' });
      await w.capJson`captain send ${'hello again'}`;
      await until('the answer', async () => (await rows(w)).some((m) => m.body === 'Answered.'));
      const now = await run(w);
      expect(now?.id).not.toBe(old);
      expect(now?.resumedFrom).toBeNull();
    });
  },
);
