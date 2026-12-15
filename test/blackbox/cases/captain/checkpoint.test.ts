// #27 checkpoint/prime: Captain writes a checkpoint, its session ends after the turn, and a fresh
// session (not a resume) starts from `capi captain prime`. Runs with CAPTAIN_BLACKBOX_REAL=1.
import type { Ask, CaptainMessage, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

interface Status {
  run: Run | null;
  mode: string;
  lastCheckpointAt: string | null;
}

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

describe.skipIf(!realDaemonAvailable())('captain checkpoint', { timeout: 90_000 }, () => {
  test('checkpoint → session ends after the turn → fresh session primed from it', async () => {
    const w = await world({ agents: { captain: 'captain-checkpoint' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Auth refactor'}`;
    const asked = await w.capJson<{
      ask: Ask;
    }>`ask create --body ${'Token TTL: 1h or 24h?'} --task-id ${task.id}`;
    await w.capJson`ask answer ${asked.ask.id} --text ${'24h'}`;
    expect((await w.capJson<Status>`captain status`).lastCheckpointAt).toBeNull();
    expect(await w.capJson<{ text: string }>`captain prime`).toMatchObject({ text: '' });

    const first = await w.capJson<{ runId: string }>`captain send ${'please checkpoint now'}`;
    const fresh = await until(async () => {
      const s = await w.capJson<Status>`captain status`;
      return s.run !== null && s.run.id !== first.runId && s.run.state === 'idle' ? s : false;
    }, 'fresh Captain session');
    // A new session, not a resume of the one that checkpointed.
    expect(fresh.run?.resumedFrom).toBeNull();
    expect(fresh.lastCheckpointAt).not.toBeNull();

    const prime = await w.capJson<{ text: string; checkpointId: string }>`captain prime`;
    expect(prime.text).toContain('Luke wants small PRs');
    expect(prime.text).toContain('Auth refactor');
    expect(prime.text).toContain('Token TTL: 1h or 24h? → 24h');
    // The fresh session was told the checkpoint first.
    const inputs = w
      .agentLog()
      .filter((e) => e.t === 'input')
      .map((e) => String(e['text']));
    expect(inputs.some((t) => t.includes('continuing from Captain checkpoint'))).toBe(true);
    await until(
      async () =>
        (await rows(w)).some((r) => r.includes('Fresh session: picked up the checkpoint.')),
      'fresh session answer',
    );
    expect(await rows(w)).toEqual(
      expect.arrayContaining([
        'user/assistant_text: Checkpoint written.',
        expect.stringMatching(/^system\/event: Fresh session from the checkpoint/),
      ]),
    );
  });
});
