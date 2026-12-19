// The mouse wheel over an agent pane scrolls the agent's transcript (Luke 12/20: in Claude Code it
// moved the input history instead, and Claude said "scroll wheel is sending arrow keys"). The
// attach in the pane had put it on the alternate screen, where a terminal turns the wheel into
// arrow keys for a program that did not ask for the mouse, as Claude Code's classic renderer does.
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

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 agent pane mouse wheel',
  { timeout: 120_000 },
  () => {
    test('scrolls back through the transcript and sends the agent no arrow keys', async () => {
      const w = await world({ agents: { worker: 'long-output' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Print a lot'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 60s`;

      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], { cols: 150, rows: 36 });
      await tui.waitFor('Print a lot');
      tui.write('\r');
      await tui.waitFor((s) => s.includes('row-60') && !s.includes('row-05'));

      const { x, y } = tui.at('row-60');
      const pos = `${String(x + 1)};${String(y + 1)}`;
      for (let i = 0; i < 30; i++) tui.write(`\x1b[<64;${pos}M`);
      await tui.waitFor((s) => s.includes('row-05') && !s.includes('row-60'));

      // Whatever reached the agent shows up once Enter ends the line: no arrow keys.
      tui.write(`${PREFIX}\x1b[B`);
      await new Promise((r) => setTimeout(r, 500));
      tui.write('ping\r');
      await tui.waitFor('row-60');
      const inputs = () =>
        w
          .agentLog()
          .filter((e) => e.t === 'input')
          .map((e) => String(e['text']));
      for (let i = 0; i < 50 && !inputs().some((t) => t.includes('ping')); i++)
        await new Promise((r) => setTimeout(r, 200));
      expect(inputs()).toContain('ping');

      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
