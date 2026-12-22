// §12 reply style check at the black-box layer: a Captain reply in English (rule: Chinese) puts one
// note under the person's next message, a second English reply inside the cooldown puts none, and one
// after it does. The check never gets a turn of its own: asked for only "ok" in the same turn as a
// queued question, Claude answered "ok" and the question was lost (Mac mini 12/22). Runs with
// CAPTAIN_BLACKBOX_REAL=1, Rust daemon only (the TS one is frozen and still sends a turn).
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { CaptainMessage } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const ZH_ANSWER = '你好，我看过任务树了，现在没有正在运行的任务，也没有要你回答的问题。';
const EN_ANSWER =
  'Sure. I looked at the task tree: nothing is running yet, and there are no open questions for you.';
const NOTE = '[system] Reply style, from this answer on:';

const rows = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history --limit 200`).items.map(
    (m) => `${m.origin}/${m.kind}: ${m.body}`,
  );
const count = async (w: World, row: string) => (await rows(w)).filter((r) => r === row).length;
const inputs = (w: World) =>
  w
    .agentLog()
    .filter((e) => e.t === 'input')
    .map((e) => String(e['text']));
const noted = (w: World) => inputs(w).filter((t) => t.includes('Reply style'));

/** Test mode keeps the check off unless config.json turns it on; read at each turn. */
async function start(): Promise<World> {
  const w = await world({ agents: { captain: 'captain-replystyle' } });
  writeFileSync(
    join(w.home, 'config.json'),
    JSON.stringify({ replyStyle: { enabled: true, language: 'zh', cooldownMin: 10 } }),
  );
  return w;
}

/** The check runs after the turn ended; nothing outside shows when it is done. */
const checked = () => new Promise((r) => setTimeout(r, 1000));

async function until<T>(fn: () => Promise<T | false>, what: string, ms = 20_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== false) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

/** Send, and wait until the answer has appeared `n` times in the dock. */
async function exchange(w: World, text: string, answer: string, n: number): Promise<void> {
  await w.capJson`captain send ${text}`;
  await until(async () => (await count(w, `user/assistant_text: ${answer}`)) >= n, answer);
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'captain reply style',
  { timeout: 90_000 },
  () => {
    test('English reply → a note under the next message, cooldown, no turn of its own, no ask', async () => {
      const w = await start();
      await exchange(w, '你好', ZH_ANSWER, 1);
      // The language the check holds Captain to is in its system prompt from the start (#194): the
      // first replies are not left to drift into English until a note arrives.
      const { run } = await w.capJson<{ run: { id: string } | null }>`captain status`;
      const started = w.agentLog().find((e) => e.t === 'start' && e['runId'] === run?.id);
      const args = (started?.['args'] ?? []) as string[];
      expect(args[args.indexOf('--append-system-prompt') + 1]).toContain(
        'The person reads you in Chinese (中文)',
      );

      await exchange(w, 'english please', EN_ANSWER, 1);
      await checked();
      expect(noted(w)).toEqual([]);

      // The next message carries it, and is answered. Its own reply is inside the cooldown.
      await exchange(w, 'english please', EN_ANSWER, 2);
      expect(noted(w)).toHaveLength(1);
      expect(noted(w)[0]).toMatch(/^english please\n/);
      expect(noted(w)[0]).toContain(NOTE);
      expect(noted(w)[0]).toContain('Write to the person in Chinese');
      await checked();
      await exchange(w, '你好', ZH_ANSWER, 2);
      expect(noted(w)).toHaveLength(1);

      await w.clock.advance('11m');
      await exchange(w, 'english please', EN_ANSWER, 3);
      await checked();
      await exchange(w, '你好', ZH_ANSWER, 3);
      expect(noted(w)).toHaveLength(2);

      // The person sees their own words only, and gets no question about it.
      expect((await rows(w)).filter((r) => r.includes('Reply style'))).toEqual([]);
      const open = await w.capJson<{ items: unknown[] }>`ask list --state open`;
      expect(open.items).toEqual([]);
    });

    test('a question queued while a reply that breaks the rules ends is answered', async () => {
      const w = await start();
      await exchange(w, '你好', ZH_ANSWER, 1);
      await w.capJson`captain send ${'english please, slowly'}`;
      await until(
        () => Promise.resolve(inputs(w).some((t) => t.includes('slowly'))),
        'Captain working on the first message',
      );
      await w.capJson`captain send ${'what is six times seven'}`;
      await until(
        async () => (await count(w, 'user/assistant_text: 答案是 42。')) === 1,
        'the answer',
      );
      expect(await count(w, `user/assistant_text: ${EN_ANSWER}`)).toBe(1);
      await checked();
      // Nothing asked Captain for a bare ok, before the question or after it.
      expect(inputs(w).filter((t) => t.includes('Reply style check'))).toEqual([]);
      expect((await rows(w)).filter((r) => r.endsWith('assistant_text: ok'))).toEqual([]);

      await exchange(w, '你好', ZH_ANSWER, 2);
      expect(noted(w)).toHaveLength(1);
      expect(noted(w)[0]).toMatch(/^你好\n/);
    });
  },
);
