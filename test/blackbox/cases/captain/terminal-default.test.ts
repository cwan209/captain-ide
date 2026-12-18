// v2 (docs/proposals/V2-RUST.md §5): Captain runs as interactive Claude in a pty from the start.
// Messages reach its terminal through the inbox, its answers still land in the dock history, and a
// checkpoint rotates it with /exit and a fresh session primed from the checkpoint. Rust daemon only:
// the TS daemon keeps the headless dock (CAPTAIN_CAPTAIN_TERMINAL is off in test mode unless =1).
import type { CaptainMessage, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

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

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'captain in a terminal by default',
  { timeout: 120_000 },
  () => {
    test('starts in a pty, hears agents through the inbox, rotates with /exit', async () => {
      const w = await world({
        agents: { captain: 'captain', worker: 'complete-task' },
        env: { CAPTAIN_CAPTAIN_TERMINAL: '1' },
      });
      const sent = await w.capJson<{ runId: string; outcome: string }>`captain send ${'hello'}`;
      expect(sent.outcome).not.toBe('asked_user');
      await until(
        async () =>
          (await rows(w)).includes(
            'user/assistant_text: Hello, I am Captain. Nothing is running yet.',
          ),
        'first answer',
      );
      const status = await w.capJson<Status>`captain status`;
      expect(status.mode).toBe('terminal');
      expect(status.run?.id).toBe(sent.runId);
      // The daemon may still write to it: nobody took it over.
      expect(status.run?.takenOver).toBe(false);
      const screen = await w.capJson<{ text: string }>`run screen ${sent.runId}`;
      expect(screen.text).toContain('Hello, I am Captain.');

      // An agent's news goes into the terminal, tagged, and its answer comes back to the dock.
      const { task } = await w.capJson<{ task: Task }>`task new ${'Add login'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
      await until(
        async () =>
          (await rows(w)).some((r) =>
            /^agent\/user_text: Task \S+ "Add login" .*is now verify/.test(r),
          ),
        'agent news in the dock',
      );
      await until(
        async () =>
          (await rows(w)).some(
            (r) =>
              r.startsWith('agent/assistant_text: Captain: [agent] Task') && r.includes('verify'),
          ),
        'agent news answered',
      );
      await w.capJson`wait --any ${sent.runId}:idle --timeout 30s`;

      // The person checkpoints while Captain is idle: /exit now, a fresh primed session follows.
      const cp = await w.capJson<{
        rotation: string;
      }>`captain checkpoint --note ${'Luke wants small PRs.'}`;
      expect(cp.rotation).toBe('done');
      const fresh = await until(async () => {
        const s = await w.capJson<Status>`captain status`;
        return s.run !== null && s.run.id !== sent.runId ? s : false;
      }, 'fresh Captain session');
      expect(fresh.mode).toBe('terminal');
      expect(fresh.run?.resumedFrom).toBeNull();
      const old = await w.capJson<{ run: Run }>`run get ${sent.runId}`;
      expect(['exited', 'killed']).toContain(old.run.state);
      const inputs = () =>
        w
          .agentLog()
          .filter((e) => e.t === 'input')
          .map((e) => String(e['text']));
      expect(inputs()).toContain('/exit');
      // The fresh session's first prompt is the checkpoint, then the daemon's nudge to go on.
      const primed = (t: string) =>
        t.includes('continuing from Captain checkpoint') && t.includes('Luke wants small PRs.');
      await until(() => Promise.resolve(inputs().some(primed)), 'primed fresh session');
      await until(
        async () =>
          (await rows(w)).includes(
            'system/assistant_text: Hello, I am Captain. Nothing is running yet.',
          ),
        'fresh session answer',
      );
      expect(await rows(w)).toEqual(
        expect.arrayContaining([
          expect.stringMatching(/^system\/event: Fresh session from the checkpoint/),
        ]),
      );
    });
  },
);
