// The app writes the person's words straight into Quoll's session (`run.send`), so what the daemon
// puts under a `captain.send` message never came along: after an upgrade Quoll answered five
// messages by its old instructions (a day with real Claude, 12/24). The prompt's hook brings it.
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const status = async (w: World) => (await w.capJson<{ run: Run | null }>`captain status`).run;

async function until<T>(what: string, fn: () => T | false | Promise<T | false>, ms = 30_000) {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== false) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const idle = (w: World, not = '') =>
  until('Quoll to be idle', async () => {
    const run = await status(w);
    return run?.state === 'idle' && run.id !== not ? run : false;
  });

describe.skipIf(!realDaemonAvailable())(
  'words the app writes to Quoll',
  { timeout: 120_000 },
  () => {
    test('get the new instructions and the task list once, beside them', async () => {
      const w = await world({
        agents: { captain: 'captain' },
        env: { CAPTAIN_CAPTAIN_TERMINAL: '1' },
      });
      await w.capJson`captain send ${'hello'}`;
      // Claude keeps a session only once its first turn has begun.
      await until('the first turn', () =>
        w.agentLog().some((e) => e.t === 'hook' && e['event'] === 'Stop'),
      );
      const before = await idle(w);
      const state = join(w.home, 'captain-prompt.json');
      const seen = JSON.parse(readFileSync(state, 'utf8')) as { session: string; hash: string };

      // As if this session started under an older daemon.
      await w.daemon.kill9();
      writeFileSync(state, `${JSON.stringify({ session: seen.session, hash: 'older' })}\n`);
      await w.daemon.start();
      const run = await idle(w, before.id);
      expect(run.sessionRef).toBe(seen.session);
      const beside = async (text: string) => {
        await w.capJson`run send ${run.id} --text ${text}`;
        const hook = await until(`the prompt ${text}`, () => {
          const found = w.agentLog().find((e) => {
            const payload = e['payload'] as { prompt?: string } | undefined;
            return e.t === 'hook' && payload?.prompt?.includes(text) === true;
          });
          return found ?? false;
        });
        await idle(w);
        return JSON.stringify(hook['stdout'] ?? '');
      };
      const first = await beside('still there?');
      expect(first).toContain('Your instructions changed since this session started');
      expect(first).toContain('instructions.md');
      const text = readFileSync(join(w.home, 'captain', 'instructions.md'), 'utf8');
      expect(text).toContain('You are Quoll');
      expect(JSON.parse(readFileSync(state, 'utf8'))).toEqual(seen);

      await w.capJson`task new ${'Fix the login'} --brief go`;
      const second = await beside('and now?');
      expect(second).not.toContain('Your instructions changed');
      expect(second).toContain('Fix the login');
      expect(await beside('and then?')).not.toContain('Fix the login');

      // `captain.send` puts the same notes under the message: not twice.
      await w.capJson`task new ${'Paint the shed'} --brief go`;
      await w.capJson`captain send ${'one more'}`;
      const third = await until('the prompt one more', () => {
        const found = w.agentLog().find((e) => {
          const payload = e['payload'] as { prompt?: string } | undefined;
          return e.t === 'hook' && payload?.prompt?.includes('one more') === true;
        });
        return found ?? false;
      });
      expect(JSON.stringify(third['payload'])).toContain('Paint the shed');
      expect(JSON.stringify(third['stdout'] ?? '')).not.toContain('Paint the shed');
    });
  },
);
