// The person's message sent while Captain is starting is queued until Claude's session is up.
// Claude draws its input prompt seconds after SessionStart; the daemon used to give up on the
// prompt after 1.5 s and hand the words to the inbox, which Claude frames as "Another Claude
// session sent a message" (Mac mini 12/21). They must arrive typed, as the person's own.
// Rust daemon only.
import type { Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until<T>(
  what: string,
  fn: () => T | false | Promise<T | false>,
  ms = 30_000,
): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== false) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

const input = (w: World, text: string) =>
  w.agentLog().find((e) => e.t === 'input' && String(e['text']).includes(text));

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a message sent while Captain starts',
  { timeout: 120_000 },
  () => {
    test('reaches Claude typed, as the person, after a daemon restart', async () => {
      const w = await world({ agents: { captain: 'captain-slow-prompt' } });
      const first = await w.capJson<{ runId: string }>`captain send ${'hello'}`;
      await until('first answer', async () => {
        const s = await w.capJson<{ run: Run | null }>`captain status`;
        return s.run?.state === 'idle' || false;
      });
      expect(input(w, 'hello')?.['via']).toBe('prompt');

      await w.daemon.kill9();
      await w.daemon.start();
      // Captain resumes by itself; the message goes while its run is still coming up.
      await until('captain resuming', async () => {
        const s = await w.capJson<{ run: Run | null }>`captain status`;
        return (s.run !== null && s.run.id !== first.runId) || false;
      });
      const sent = await w.capJson<{ outcome: string }>`captain send ${'sent while starting'}`;
      expect(sent.outcome).toBe('queued');
      const got = await until('the message', () => input(w, 'sent while starting') ?? false);
      expect(got['via']).toBe('paste');
    });
  },
);
