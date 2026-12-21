// §12 reply style check at the black-box layer: a Captain reply in English (rule: Chinese) gets one
// non-blocking reminder through the dock, the turn answering it is not checked, a second English
// reply inside the cooldown gets none, and one after it does. Runs with CAPTAIN_BLACKBOX_REAL=1.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { CaptainMessage } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const ZH_ANSWER = '你好，我看过任务树了，现在没有正在运行的任务，也没有要你回答的问题。';
const EN_ANSWER =
  'Sure. I looked at the task tree: nothing is running yet, and there are no open questions for you.';
const ACK = 'Understood, I will follow these rules from now on.';

const rows = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history --limit 200`).items.map(
    (m) => `${m.origin}/${m.kind}: ${m.body}`,
  );
const reminders = async (w: World) =>
  (await rows(w)).filter((r) => r.startsWith('system/user_text: Reply style check'));
const count = async (w: World, row: string) => (await rows(w)).filter((r) => r === row).length;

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

describe.skipIf(!realDaemonAvailable())('captain reply style', { timeout: 90_000 }, () => {
  test('English reply → one reminder in the dock, no loop, cooldown, no Needs-you ask', async () => {
    const w = await world({ agents: { captain: 'captain-replystyle' } });
    // Test mode keeps the check off unless config.json turns it on; read at each turn.
    writeFileSync(
      join(w.home, 'config.json'),
      JSON.stringify({ replyStyle: { enabled: true, language: 'zh', cooldownMin: 10 } }),
    );

    await exchange(w, '你好', ZH_ANSWER, 1);
    // The language the check holds Captain to is in its system prompt from the start (#194): the
    // first replies are not left to drift into English until a reminder arrives.
    const { run } = await w.capJson<{ run: { id: string } | null }>`captain status`;
    const start = w.agentLog().find((e) => e.t === 'start' && e['runId'] === run?.id);
    const args = (start?.['args'] ?? []) as string[];
    expect(args[args.indexOf('--append-system-prompt') + 1]).toContain(
      'The person reads you in Chinese (中文)',
    );
    // Give a wrongly sent reminder time to show up before saying there is none.
    await new Promise((r) => setTimeout(r, 1000));
    expect(await reminders(w)).toEqual([]);

    await exchange(w, 'english please', EN_ANSWER, 1);
    const [reminder] = await until(async () => {
      const r = await reminders(w);
      return r.length > 0 ? r : false;
    }, 'reminder row');
    expect(reminder).toContain('Write to the person in Chinese');
    expect(reminder).toContain('Do not resend or rewrite that reply');
    // Captain got it as a system message and acknowledged it (in English: that turn is not checked).
    await until(async () => (await count(w, `system/assistant_text: ${ACK}`)) === 1, 'ack');
    const inputs = w
      .agentLog()
      .filter((e) => e.t === 'input')
      .map((e) => String(e['text']));
    expect(inputs.filter((t) => t.includes('[system] Reply style check'))).toHaveLength(1);

    // Inside the cooldown: an English reply is only logged.
    await exchange(w, 'english please', EN_ANSWER, 2);
    await new Promise((r) => setTimeout(r, 1000));
    expect(await reminders(w)).toHaveLength(1);

    // After it: reminded again.
    await w.clock.advance('11m');
    await exchange(w, 'english please', EN_ANSWER, 3);
    await until(async () => ((await reminders(w)).length === 2 ? true : false), 'second reminder');
    await until(async () => (await count(w, `system/assistant_text: ${ACK}`)) === 2, 'second ack');
    await new Promise((r) => setTimeout(r, 1000));
    expect(await reminders(w)).toHaveLength(2);

    // A reminder, never a question for the person.
    const open = await w.capJson<{ items: unknown[] }>`ask list --state open`;
    expect(open.items).toEqual([]);
  });
});
