// Captain in the v2 mux (V2-RUST §4.3, the v2 form of the old tui-captain-term case): its pane is
// the real Claude Code terminal from the start, with no chat dock and no ^b t switch. Its model
// and last checkpoint, which the old chat header showed, read on the sidebar's status line.
// Only the Rust capi has the mux, so this runs with CAPTAIN_BLACKBOX_CLI=rust.
import { execFileSync } from 'node:child_process';
import type { Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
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

interface Status {
  run: Run | null;
  mode: string;
  pendingTurns: number;
  lastCheckpointAt: string | null;
}

const PREFIX = '\x02';
const RIGHT = '\x1b[C';
const LEFT = '\x1b[D';

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 Captain terminal',
  { timeout: 120_000 },
  () => {
    test('Captain is a real terminal, typing reaches it; the sidebar shows its model and last checkpoint', async () => {
      const w = await world({ agents: { captain: 'captain' } });
      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], { cols: 140, rows: 36 });
      await tui.waitFor('m 操作');
      // Captain runs in its pane's terminal, not headless.
      const run = await until(async () => {
        const s = await w.capJson<Status>`captain status`;
        return s.mode === 'terminal' && s.run?.state === 'idle' ? s.run : undefined;
      });
      // Its model on the sidebar's status line, and no checkpoint yet.
      const line = await tui.waitFor(`captain 💤 · ${run.model}`);
      expect(line).not.toContain('checkpoint');

      // Into Captain's pane: keys reach the same session.
      tui.write(`${PREFIX}${RIGHT}`);
      await new Promise((r) => setTimeout(r, 500));
      tui.write('typed into captain\r');
      await until(() =>
        w
          .agentLog()
          .some((e) => e.t === 'input' && String(e['text']).includes('typed into captain'))
          ? true
          : undefined,
      );
      const same = (await w.capJson<Status>`captain status`).run;
      expect(same?.sessionRef).toBe(run.sessionRef);
      tui.write(`${PREFIX}${LEFT}`);

      // A checkpoint shows on the status line as it happens.
      await w.capJson`captain checkpoint --note ${'nothing pending'} --rotate false`;
      // The sidebar is narrow: the line may wrap after the model.
      await tui.waitFor(
        (s) => s.includes(`captain 💤 · ${run.model}`) && s.includes('checkpoint 刚刚'),
      );

      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
