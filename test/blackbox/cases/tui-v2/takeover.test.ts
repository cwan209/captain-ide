// Taking an agent's terminal over in the v2 mux (V2-RUST §4.3), the v2 form of the old TUI's
// "enter takes the terminal over, ^b o hands it back": the agent pane takes the run over when the
// person comes into it and hands it back when they leave it (focus moves away, or they detach).
// Only the Rust capi has the mux, so this runs with CAPTAIN_BLACKBOX_CLI=rust.
import { execFileSync } from 'node:child_process';
import type { Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';

const servers: string[] = [];

afterEach(async () => {
  for (const sock of servers.splice(0)) {
    try {
      execFileSync('pkill', ['-f', '--', `--mux-server ${sock}`]);
    } catch {
      // already gone
    }
  }
  await closeAllWorlds();
});

async function until<T>(fn: () => Promise<T | undefined> | T | undefined, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 200));
  }
}

const PREFIX = '\x02';
const RIGHT = '\x1b[C';

const takenOver = async (w: World, id: string): Promise<boolean> =>
  (await w.capJson<{ run: Run }>`run get ${id}`).run.takenOver;

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 agent terminal take-over',
  { timeout: 90_000 },
  () => {
    test('coming into the agent pane takes the run over, typing reaches it, leaving hands it back', async () => {
      const w = await world({ agents: { worker: 'answer' } });
      servers.push(`${w.home}/mux/sock`);
      const { task } = await w.capJson<{ task: { id: string } }>`task new ${'Echo task'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;

      const tui = ptyCapi(w, ['tui'], { cols: 140, rows: 36 });
      await tui.waitFor('Echo task');
      // Nobody is in the agent's terminal yet.
      expect(await takenOver(w, run.id)).toBe(false);
      tui.write('\r');
      await tui.waitFor('Ready.');
      // The agent pane is focused in the task window: focus in takes the run over.
      tui.write(`${PREFIX}${RIGHT}`);
      await until(async () => ((await takenOver(w, run.id)) ? true : undefined));

      tui.write('hello from the pane\r');
      await until(() =>
        w
          .agentLog()
          .some((e) => e.t === 'input' && String(e['text']).includes('hello from the pane'))
          ? true
          : undefined,
      );
      // The fake agent does not echo; its answer shows in the pane.
      await tui.waitFor('ok');

      // Back to Home: the agent pane loses focus and hands the run back.
      tui.write(`${PREFIX}0`);
      await until(async () => ((await takenOver(w, run.id)) ? undefined : true));

      // Into it again, then detach: nobody is looking, so it is handed back too.
      tui.write(`${PREFIX}1`);
      await until(async () => ((await takenOver(w, run.id)) ? true : undefined));
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
      await until(async () => ((await takenOver(w, run.id)) ? undefined : true));
      // The agent carries on through all of it.
      expect((await w.capJson<{ run: Run }>`run get ${run.id}`).run.endedAt).toBeNull();
    });
  },
);
