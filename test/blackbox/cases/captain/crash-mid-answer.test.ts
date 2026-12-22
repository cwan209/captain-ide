// Exploratory testing 12/22 (C38): Captain's own process died while it was answering, the daemon
// stayed up. That answer and the messages queued behind it were gone without a word. Captain is now
// started again and told what it had not answered. Rust daemon only.
import type { Ask, CaptainMessage, Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const CRASHED = "Captain's process ended unexpectedly";

async function until(what: string, fn: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const history = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items;
const answered = async (w: World, text: string) =>
  (await history(w)).some((m) => m.kind === 'assistant_text' && m.body === text);
const run = async (w: World) => (await w.capJson<{ run: Run | null }>`captain status`).run;
const inputs = (w: World) =>
  w
    .agentLog()
    .filter((e) => e.t === 'input')
    .map((e) => String(e['text']));
const notes = (w: World) => inputs(w).filter((t) => t.includes(CRASHED));
const cards = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.map((a) => a.body);

/** Kills the fake Captain of this test that started last, by its pid. */
function crash(w: World): void {
  const pid = w.agentLog().findLast((e) => e.t === 'start')?.pid;
  if (pid === undefined) throw new Error('no Captain started');
  process.kill(pid, 'SIGKILL');
}

async function hello(): Promise<World> {
  const w = await world({
    agents: { captain: 'captain-long' },
    env: { CAPTAIN_CAPTAIN_TERMINAL: '1' },
  });
  await w.capJson`captain send ${'hello'}`;
  await until('the first answer', () => answered(w, 'Answered.'));
  await until('an idle Captain', async () => (await run(w))?.state === 'idle');
  return w;
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  "Captain's process dies while the daemon stays up",
  { timeout: 90_000 },
  () => {
    test('in the middle of an answer: it starts again and nothing is lost', async () => {
      const w = await hello();
      const before = await run(w);
      await w.capJson`captain send ${'write a long story'}`;
      await until('the story started', async () => (await run(w))?.state === 'working');
      await w.capJson`captain send ${'is CI green?'}`;
      await until('it queued', () => Promise.resolve(inputs(w).includes('is CI green?')));

      crash(w);
      await until('Captain caught up', () => answered(w, 'Caught up.'));
      expect((await run(w))?.resumedFrom).toBe(before?.id);
      expect(notes(w)).toHaveLength(1);
      const [note = ''] = notes(w);
      expect(note).toMatch(/The person: write a long story[^]*The person: is CI green\?/);
      expect(note).not.toContain('hello');
      expect(await cards(w)).toEqual([]);
    });

    test('while idle: it stays closed and costs nothing until the next message', async () => {
      const w = await hello();
      crash(w);
      await until('no Captain', async () => {
        const r = await run(w);
        return r === null || r.state === 'exited';
      });
      await new Promise((r) => setTimeout(r, 1500));
      expect(w.agentLog().filter((e) => e.t === 'start')).toHaveLength(1);
      await w.capJson`captain send ${'a note please'}`;
      await until('the answer', () => answered(w, 'Noted.'));
      expect(notes(w)).toEqual([]);
    });

    test('stopped on purpose in the middle of an answer: it stays stopped', async () => {
      const w = await hello();
      await w.capJson`captain send ${'write a long story'}`;
      await until('the story started', async () => (await run(w))?.state === 'working');
      await w.cap`run stop ${(await run(w))?.id ?? ''} --yes --force`;
      await new Promise((r) => setTimeout(r, 1500));
      expect(w.agentLog().filter((e) => e.t === 'start')).toHaveLength(1);
    });

    test('a message that kills it every time: it gives up and a card names the message', async () => {
      const w = await hello();
      await w.capJson`captain send ${'poison'}`;
      await until('the card', async () => (await cards(w)).length > 0);
      const [card = ''] = await cards(w);
      expect(card).toContain('Captain stopped unexpectedly');
      expect(card).toContain('The person: poison');
      const starts = () => w.agentLog().filter((e) => e.t === 'start').length;
      const n = starts();
      expect(n).toBe(3);
      await new Promise((r) => setTimeout(r, 2500));
      expect(starts()).toBe(n);
      expect(await cards(w)).toHaveLength(1);
    });
  },
);
