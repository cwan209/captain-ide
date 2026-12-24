// Exploratory testing 12/22 (C4, real Claude): the daemon restarted while Captain was answering. That
// answer and the messages queued behind it were gone without a word, after a crash and a plain stop.
// Captain is now told what it had not answered; with nothing unanswered it still resumes for free.
import type { CaptainMessage, Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const CUT_OFF = "Quoll's daemon restarted";

async function until(what: string, fn: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const history = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items;
const answers = async (w: World) =>
  (await history(w)).filter((m) => m.kind === 'assistant_text').map((m) => m.body);
const run = async (w: World) => (await w.capJson<{ run: Run | null }>`captain status`).run;
/** What Captain was told about restarts, one entry each time. */
const notes = (w: World) =>
  w
    .agentLog()
    .filter((e) => e.t === 'input' && String(e['text']).includes(CUT_OFF))
    .map((e) => String(e['text']));
const got = (w: World, text: string) =>
  w.agentLog().some((e) => e.t === 'input' && String(e['text']).includes(text));

const captain = () =>
  world({ agents: { captain: 'captain-long' }, env: { CAPTAIN_CAPTAIN_TERMINAL: '1' } });

async function hello(w: World): Promise<void> {
  await w.capJson`captain send ${'hello'}`;
  await until('the first answer', async () => (await answers(w)).includes('Answered.'));
  await until('an idle Quoll', async () => (await run(w))?.state === 'idle');
}

describe.skipIf(!realDaemonAvailable())(
  'the daemon restarts while Quoll answers',
  { timeout: 90_000 },
  () => {
    test.each(['stop', 'kill9'] as const)('what was unanswered is not lost (%s)', async (how) => {
      const w = await captain();
      await hello(w);
      await w.capJson`captain send ${'write a long story'}`;
      await until('the story started', async () => (await run(w))?.state === 'working');
      await w.capJson`captain send ${'is CI green?'}`;
      await w.capJson`captain send ${'and rename the task'}`;
      await until('both queued', () => Promise.resolve(got(w, 'and rename the task')));

      await w.daemon[how]();
      await w.daemon.start();
      await until('Quoll caught up', async () => (await answers(w)).includes('Caught up.'));
      expect(notes(w)).toHaveLength(1);
      const [note = ''] = notes(w);
      const at = ['write a long story', 'is CI green?', 'and rename the task'].map((t) =>
        note.indexOf(`The person: ${t}`),
      );
      expect(at).not.toContain(-1);
      expect([...at].sort((a, b) => a - b)).toEqual(at);
      expect(note).not.toContain('hello');

      // Answered now: the next restart costs nothing, and Captain still hears the person.
      await until('an idle Quoll', async () => (await run(w))?.state === 'idle');
      const before = await run(w);
      await w.daemon[how]();
      await w.daemon.start();
      await until('Quoll back', async () => (await run(w))?.resumedFrom === before?.id);
      await until('an idle Quoll', async () => (await run(w))?.state === 'idle');
      expect(notes(w)).toHaveLength(1);
      await w.capJson`captain send ${'thanks'}`;
      await until('an answer', async () => {
        const all = await answers(w);
        return all.lastIndexOf('Answered.') > all.indexOf('Caught up.');
      });
    });

    // The app writes to the run it knows, which after a restart is over until it hears of the new one.
    test('words to the run from before the restart reach Quoll', async () => {
      const w = await captain();
      await hello(w);
      const before = await run(w);
      await w.daemon.stop();
      await w.daemon.start();
      await until('Quoll back', async () => (await run(w))?.resumedFrom === before?.id);
      await w.capJson`run send ${before?.id ?? ''} --text ${'are you there?'}`;
      await until('the words', () => Promise.resolve(got(w, 'are you there?')));
      const said = (await history(w)).filter((m) => m.body === 'are you there?');
      expect(said).toHaveLength(1);
    });

    test('a message out of Claude’s queue counts, the one answered before it does not', async () => {
      const w = await captain();
      await hello(w);
      await w.capJson`captain send ${'take a note'}`;
      await until('the note started', async () => (await run(w))?.state === 'working');
      await w.capJson`captain send ${'write a long story'}`;
      // Claude starts on it by itself: no hook says so, only its own status.
      await until('the first answer', async () => (await answers(w)).includes('Noted.'));
      await new Promise((r) => setTimeout(r, 1000));

      await w.daemon.kill9();
      await w.daemon.start();
      await until('Quoll caught up', async () => (await answers(w)).includes('Caught up.'));
      const [note = ''] = notes(w);
      expect(note).toContain('The person: write a long story');
      expect(note).not.toContain('take a note');
    });

    // The app sends with `run.send`. While Quoll runs a command the words wait in the daemon, and
    // no prompt hook has told the chat of them.
    test.each(['stop', 'kill9'] as const)(
      'what the app sent to a busy Quoll is not lost (%s)',
      async (how) => {
        const w = await world({
          agents: { captain: 'captain-slow-checkpoint' },
          env: { CAPTAIN_CAPTAIN_TERMINAL: '1' },
        });
        const { runId } = await w.capJson<{ runId: string }>`captain send ${'please checkpoint'}`;
        await until('its command', async () => (await run(w))?.state === 'working');
        await w.capJson`run send ${runId} --text ${'a second thought'}`;
        await w.capJson`run send ${runId} --text ${'is CI green?'}`;
        await w.daemon[how]();
        await w.daemon.start();
        await until('Quoll told', () => Promise.resolve(notes(w).length > 0));
        expect(notes(w)[0]).toContain('The person: a second thought');
        expect(notes(w)[0]).toContain('The person: is CI green?');
        const said = (await history(w)).filter((m) => m.body === 'is CI green?');
        expect(said).toHaveLength(1);
      },
    );

    // Real app 12/22: stopped 0.7 s after the first of three answers, the other two never came. The
    // run read as idle, for no hook says that Claude goes on with its queue.
    test.each([
      ['stop', 0],
      ['kill9', 0],
      ['stop', 3000],
    ] as const)('it had just answered the first of three (%s, %i ms)', async (how, ms) => {
      const w = await captain();
      await hello(w);
      await w.capJson`captain send ${'take a note'}`;
      await until('the note started', async () => (await run(w))?.state === 'working');
      await w.capJson`captain send ${'write a long story'}`;
      await w.capJson`captain send ${'is CI green?'}`;
      await until('the first answer', async () => (await answers(w)).includes('Noted.'));
      await new Promise((r) => setTimeout(r, ms));

      await w.daemon[how]();
      await w.daemon.start();
      await until('Quoll caught up', async () => (await answers(w)).includes('Caught up.'));
      const [note = ''] = notes(w);
      expect(note).toContain('The person: write a long story');
      expect(note).toContain('The person: is CI green?');
      expect(note).not.toContain('take a note');
    });

    test('an idle Quoll is told nothing', async () => {
      const w = await captain();
      await hello(w);
      const before = await run(w);
      await w.daemon.kill9();
      await w.daemon.start();
      await until('Quoll back', async () => (await run(w))?.resumedFrom === before?.id);
      await until('an idle Quoll', async () => (await run(w))?.state === 'idle');
      await new Promise((r) => setTimeout(r, 1000));
      expect(notes(w)).toEqual([]);
    });
  },
);
