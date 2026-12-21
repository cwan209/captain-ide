// 12/21: news reaches Captain per event and a kind nobody sends is lost (a deleted tree stayed
// live work in its head). The person's message carries the open top-level tasks whenever that
// list changed since Captain last saw it.
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const HEAD = '[system] The task list as it is now';

/** What Captain was given for the person's message that starts with `text`. */
async function sent(w: World, text: string): Promise<string> {
  await w.capJson`captain send ${text}`;
  const end = Date.now() + 30_000;
  for (;;) {
    const got = w
      .agentLog()
      .filter((e) => e.t === 'input')
      .map((e) => String(e['text']))
      .find((t) => t.startsWith(text));
    if (got !== undefined) return got;
    if (Date.now() > end) throw new Error(`timed out waiting for "${text}"`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  "the task list in front of the person's message",
  { timeout: 90_000 },
  () => {
    test('sent once per change; a deleted task drops out', async () => {
      const w = await world({ agents: { captain: 'captain' } });
      expect(await sent(w, 'hello')).toContain(`${HEAD} (open top-level tasks;`);

      const { task } = await w.capJson<{ task: Task }>`task new ${'KV cache'}`;
      expect(await sent(w, 'what is open?')).toContain('"KV cache": ready');
      expect(await sent(w, 'and now?')).not.toContain(HEAD);

      await w.capJson`task delete ${task.id} --yes`;
      const after = await sent(w, 'after the delete?');
      expect(after).toContain(HEAD);
      expect(after).not.toContain('KV cache');

      // A restart resumes the same session, which already has this list: four lines more under
      // a one-line message made Claude Code take it as a paste (Mac mini 12/21).
      await w.daemon.kill9();
      await w.daemon.start();
      expect(await sent(w, 'after a restart?')).not.toContain(HEAD);
    });
  },
);
