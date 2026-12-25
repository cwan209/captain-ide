// Desktop acceptance 12/20 (line H): every relayed message lands in Captain's terminal wrapped in
// Claude's long "Another Claude session sent a message…" notice. A run the person stopped
// themselves was such news, though nothing in it is for Captain: it is not sent any more.
import type { CaptainMessage, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const rows = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items.map(
    (m) => `${m.origin}/${m.kind}: ${m.body}`,
  );

async function until<T>(fn: () => Promise<T | false>, what: string, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== false) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

describe.skipIf(!realDaemonAvailable())('news Quoll does not need', { timeout: 90_000 }, () => {
  test('a run the person stopped is not news for Quoll', async () => {
    const w = await world({ agents: { captain: 'captain', worker: 'idle' } });
    await w.capJson`captain send ${'hello'}`;
    await until(
      async () => (await rows(w)).some((r) => r.startsWith('user/assistant_text')),
      'first answer',
    );
    const { task } = await w.capJson<{ task: Task }>`task new ${'Look around'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await until(async () => {
      const { run: r } = await w.capJson<{ run: Run }>`run get ${run.id}`;
      return ['starting', 'working', 'idle'].includes(r.state) ? r.state : false;
    }, 'worker running');
    await w.capJson`run stop ${run.id} --yes`;
    await w.capJson`wait --any ${run.id}:killed,exited --timeout 30s`;
    // The app says by this who stopped it.
    const { run: ended } = await w.capJson<{ run: Run }>`run get ${run.id}`;
    expect(ended.lastSignal).toBe('person:stop');

    // A message after it: once Captain has answered, any news about the stop came before.
    await w.capJson`captain send ${'status?'}`;
    await until(
      async () => (await rows(w)).filter((r) => r.startsWith('user/assistant_text')).length >= 2,
      'second answer',
    );
    expect((await rows(w)).filter((r) => r.includes(' ended: '))).toEqual([]);
  });
});
