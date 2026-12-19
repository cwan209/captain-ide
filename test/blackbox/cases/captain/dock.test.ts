// #24 acceptance at the black-box layer: Captain as a long-lived headless run, an origin-tagged
// dock, `capi captain say` from Captain itself, and the dock surviving a daemon kill -9.
import type { CaptainMessage, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

interface Status {
  run: Run | null;
  mode: string;
  pendingTurns: number;
}

const rows = async (w: World) =>
  (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items.map(
    (m) => `${m.origin}/${m.kind}: ${m.body}`,
  );

async function until<T>(fn: () => Promise<T | false>, what: string, ms = 20_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== false) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

describe.skipIf(!realDaemonAvailable())('captain dock', () => {
  test('first message starts Captain; it says something through the CLI; kill -9 → resumed, history intact', async () => {
    // The headless dock: v2 Captain is a terminal (terminal-default.test.ts), so this pins the old
    // mode until its recovery and `captain say` checks are rewritten for the terminal
    // (test/blackbox/V2-REVIEW.md).
    const w = await world({
      agents: { captain: 'captain', worker: 'complete-task' },
      env: { CAPTAIN_CAPTAIN_TERMINAL: '0' },
    });
    expect((await w.capJson<Status>`captain status`).mode).toBe('off');

    const sent = await w.capJson<{ runId: string; outcome: string }>`captain send ${'hello'}`;
    expect(sent.outcome).toBe('delivered');
    await until(
      async () =>
        (await rows(w)).includes(
          'user/assistant_text: Hello, I am Captain. Nothing is running yet.',
        ),
      'first answer',
    );
    const first = await rows(w);
    expect(first).toEqual(
      expect.arrayContaining([
        'user/user_text: hello',
        'user/tool_call: Bash: capi task tree --json >/dev/null && echo tree ok',
        'captain_say/assistant_text: I am up and watching the task tree.',
      ]),
    );
    const status = await w.capJson<Status>`captain status`;
    expect(status.run?.role).toBe('captain');
    expect(status.mode).toBe('headless');

    // A worker finishing is an agent turn: tagged, answered, folded in the UI.
    const { task } = await w.capJson<{ task: Task }>`task new ${'Add login'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
    await until(
      async () =>
        (await rows(w)).some(
          (r) =>
            r.startsWith('agent/assistant_text: Captain: [agent] Task') && r.includes('verify'),
        ),
      'agent turn answered',
    );
    // The person made that task by hand: Captain is told so, not left to guess it is foreign (#194).
    expect(await rows(w)).toContainEqual(
      expect.stringMatching(
        /^agent\/user_text: Task \S+ "Add login" \(created by the person, by hand\) is now verify/,
      ),
    );

    // Only Captain may say; the person gets a clear refusal.
    const refused = await w.cap`captain say ${'pretending'} --json`;
    expect(refused.code).not.toBe(0);

    await w.daemon.kill9();
    await w.daemon.start();
    const resumed = await until(async () => {
      const s = await w.capJson<Status>`captain status`;
      return s.run !== null && s.run.id !== sent.runId && s.run.state === 'idle' ? s.run : false;
    }, 'captain resumed');
    expect(resumed.resumedFrom).toBe(sent.runId);
    expect(resumed.sessionRef).toBe(status.run?.sessionRef);
    const after = await rows(w);
    expect(after.slice(0, first.length)).toEqual(first);
    expect(after.at(-1)).toBe('system/event: Resumed after the daemon restarted');
    // Exactly one Captain came back: generic run recovery leaves Captain's run to the dock.
    const captains = (await w.capJson<{ items: Run[] }>`run list --limit 100`).items.filter(
      (r) => r.role === 'captain' && r.resumedFrom === sent.runId,
    );
    expect(captains.map((r) => r.id)).toEqual([resumed.id]);
    // Captain came back on its own, so nothing about it waits in Needs you.
    const open = await w.capJson<{ items: { runId: string | null }[] }>`ask list --state open`;
    expect(open.items.filter((a) => a.runId === sent.runId)).toEqual([]);

    await w.capJson`captain send ${'still there?'}`;
    await until(
      async () =>
        (await rows(w)).some((r) => r.startsWith('user/assistant_text: Hello, I am Captain')),
      'answer after resume',
    );
    // The raw view reads the run log; the result line lands just after the Stop hook.
    await until(async () => {
      const raw = await w.capJson<{
        events: { data: { type?: string } }[];
      }>`captain raw --limit 50`;
      return raw.events.some((e) => e.data.type === 'result');
    }, 'raw result event');
    expect((await checkInvariants(w)).violations).toEqual([]);
  });
});
