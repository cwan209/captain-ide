// Finished runs are read-only replays (TECH_DESIGN §5.3, DECISIONS §4): the agent pane beside the
// task page shows a node's last ended run, its final screen under a header that says it is a
// replay, steps through its keyframes with ←/→, never types into it, and goes live again by itself
// when a new run starts.
// Only the Rust capi has the mux, so this runs with CAPTAIN_BLACKBOX_CLI=rust.
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';
import { stopMuxServer } from '../../mux.ts';

const servers: string[] = [];

afterEach(async () => {
  for (const sock of servers.splice(0)) {
    try {
      stopMuxServer(sock);
    } catch {
      // already gone
    }
  }
  await closeAllWorlds();
});

const PREFIX = '\x02';
const LEFT = '\x1b[D';
const RIGHT = '\x1b[C';

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 agent pane replays an ended run',
  { timeout: 120_000 },
  () => {
    test('shows the last screen read-only, steps keyframes, and goes live on a new run', async () => {
      const w = await world({
        agents: { worker: 'keyframes' },
        env: { CAPTAIN_KEYFRAME_EVERY_MIN: '0.005' },
      });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Build the thing'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
      await w.cap`run stop ${run.id} --yes`;
      await w.capJson`wait --any ${run.id}:exited,killed --timeout 30s`;
      const { keyframes } = await w.capJson<{ keyframes: unknown[] }>`run keyframes ${run.id}`;
      expect(keyframes.length).toBeGreaterThan(1);

      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], { cols: 150, rows: 36 });
      await tui.waitFor('Build the thing');
      tui.write('\r');
      const n = String(keyframes.length);
      await tui.waitFor(
        (s) =>
          s.includes('回放（只读）') && s.includes(`关键帧 ${n}/${n}`) && s.includes('phase-three'),
      );
      expect(tui.screen()).toContain('现在没有 agent 在跑');

      // Into the agent pane; back to the first keyframe, then forward to the last again.
      const inputs = () => w.agentLog().filter((e) => e.t === 'input').length;
      const before = inputs();
      tui.write(`${PREFIX}\x1b[B`);
      await new Promise((r) => setTimeout(r, 500));
      for (let i = 1; i < keyframes.length; i++) tui.write(LEFT);
      await tui.waitFor(
        (s) => s.includes(`关键帧 1/${n}`) && s.includes('phase-one') && !s.includes('phase-three'),
      );
      for (let i = 1; i < keyframes.length; i++) tui.write(RIGHT);
      await tui.waitFor((s) => s.includes(`关键帧 ${n}/${n}`) && s.includes('phase-three'));
      // Arrows never reach the ended run (nor anything else).
      expect(inputs()).toBe(before);

      // A new run: the pane leaves the replay for its live terminal.
      const { run: again } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${again.id}:idle --timeout 60s`;
      await tui.waitFor((s) => !s.includes('回放（只读）') && s.includes('phase-three'), 30_000);

      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
