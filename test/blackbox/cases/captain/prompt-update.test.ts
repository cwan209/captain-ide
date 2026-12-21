// A resumed Claude session keeps the system prompt it started with (`--append-system-prompt` on
// `--resume` is ignored; Mac mini 12/21). So after an upgrade changes Captain's instructions, the
// resumed session is handed the current text once, with its next input; a fresh session never is.
// Rust daemon only: the frozen TS daemon has no such hand-over.
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const NOTE = '[system] Your instructions changed since this session started';
const RULES = 'The chat panel renders Markdown';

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
    await new Promise((r) => setTimeout(r, 250));
  }
}

const inputsOf = (w: World, runId: string): string[] => {
  const pid = w.agentLog().find((e) => e.t === 'start' && e['runId'] === runId)?.pid;
  return w
    .agentLog()
    .filter((e) => e.t === 'input' && e.pid === pid)
    .map((e) => String(e['text']));
};

const captainRun = (w: World, not: string) =>
  until('captain resumed', async () => {
    const s = await w.capJson<{ run: Run | null }>`captain status`;
    return s.run !== null && s.run.id !== not && s.run.state === 'idle' ? s.run : false;
  });

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'captain instructions after an upgrade',
  { timeout: 120_000 },
  () => {
    test('a resumed session gets the current instructions once; a fresh one never', async () => {
      const w = await world({ agents: { captain: 'captain' } });
      const sent = await w.capJson<{ runId: string }>`captain send ${'hello'}`;
      await until('first input', () => inputsOf(w, sent.runId).length >= 1 || false);
      // Claude keeps a session only once its first turn is under way: killed between the input and
      // that, the resume finds no conversation. Wait for the turn to end.
      await until('first turn done', async () => {
        const st = await w.capJson<{ run: Run | null }>`captain status`;
        return st.run?.state === 'idle';
      });
      // A fresh session starts with the current instructions.
      expect(inputsOf(w, sent.runId).some((t) => t.includes(NOTE))).toBe(false);
      const state = join(w.home, 'captain-prompt.json');
      const seen = JSON.parse(readFileSync(state, 'utf8')) as { session: string; hash: string };
      expect(seen.session).toBeTruthy();

      // As if this session started under an older daemon.
      await w.daemon.kill9();
      writeFileSync(state, `${JSON.stringify({ session: seen.session, hash: 'older' })}\n`);
      await w.daemon.start();
      const resumed = await captainRun(w, sent.runId);
      expect(resumed.sessionRef).toBe(seen.session);
      await w.capJson`captain send ${'still there?'}`;
      const typed = await until('input after resume', () => {
        const t = inputsOf(w, resumed.id).find((x) => x.includes('still there?'));
        return t ?? false;
      });
      expect(typed).toContain(NOTE);
      expect(typed).toContain(RULES);
      expect(JSON.parse(readFileSync(state, 'utf8'))).toEqual(seen);

      // Handed over once: the next resume of the same session gets nothing more.
      await w.daemon.kill9();
      await w.daemon.start();
      const again = await captainRun(w, resumed.id);
      await w.capJson`captain send ${'and now?'}`;
      const next = await until('input after second resume', () => {
        const t = inputsOf(w, again.id).find((x) => x.includes('and now?'));
        return t ?? false;
      });
      expect(next).not.toContain(NOTE);
    });
  },
);
