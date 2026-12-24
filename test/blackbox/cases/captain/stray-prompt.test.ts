// Claude Code starts turns of its own: a scheduled task kept in the workspace fired in Captain's
// session, and the chat showed its prompt as the person's own words (real use, 12/24). Such a prompt
// is nobody's here; the person's own typing in Captain's terminal still is theirs.
import { createConnection } from 'node:net';
import { join } from 'node:path';
import type { CaptainMessage, Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { pressKeys } from '../../keys.ts';

afterEach(closeAllWorlds);

const said = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items
    .filter((m) => m.kind === 'user_text')
    .map((m) => `${m.origin}: ${m.body}`);

async function until(what: string, fn: () => Promise<boolean>, ms = 30_000) {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

/** A prompt the daemon knows nothing about, as Claude's scheduler would start one. */
async function stray(w: World, runId: string, text: string): Promise<void> {
  const sock = createConnection(join(w.home, 'runs', runId, 'inbox.sock'));
  await new Promise((resolve, reject) => sock.once('connect', resolve).once('error', reject));
  const frame = { type: 'user', message: { role: 'user', content: text }, msg_id: 'stray' };
  await new Promise((resolve) =>
    sock.end(`${JSON.stringify(frame)}\n`, () => {
      resolve(undefined);
    }),
  );
}

describe.skipIf(!realDaemonAvailable())(
  'a prompt that nobody here wrote',
  { timeout: 120_000 },
  () => {
    test('is not shown as the person’s, what they type in the terminal is', async () => {
      const w = await world({
        agents: { captain: 'captain' },
        env: { CAPTAIN_CAPTAIN_TERMINAL: '1' },
      });
      await w.capJson`captain send ${'hello'}`;
      const { run } = await w.capJson<{ run: Run | null }>`captain status`;
      const id = run?.id ?? '';
      const idle = () => w.capJson`wait --any ${id}:idle --timeout 30s`;
      await until('the first message', async () => (await said(w)).includes('user: hello'));
      await idle();

      await stray(w, id, 'Scheduled check: clean up and push');
      await until('the stray prompt', async () =>
        (await said(w)).includes('system: Scheduled check: clean up and push'),
      );
      await idle();

      await pressKeys(w, id, 'fix the login\r');
      await until('the typed line', async () => (await said(w)).includes('user: fix the login'));
      expect((await said(w)).filter((m) => m.startsWith('user: '))).toEqual([
        'user: hello',
        'user: fix the login',
      ]);
    });
  },
);
