// The agent pane beside the task page shows the selected node's terminal (V2-RUST §4.3, T3): a
// single click or an arrow onto a subtask switches it, no double click needed (Mac mini 12/19);
// a node with nothing running, or whose run was stopped, shows its main task's lead instead of a
// blank pane.
// Only the Rust capi has the mux, so this runs with CAPTAIN_BLACKBOX_CLI=rust.
import { execFileSync } from 'node:child_process';
import type { Task } from '@captain/protocol';

type Live = Task & { currentRunId: string | null; leaderRunId: string | null };
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { ptyCapi, type PtyCapi } from '../../pty.ts';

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
const DOWN = '\x1b[B';
const SIZE = { cols: 150, rows: 36 };
const shows = (tui: PtyCapi, text: string, not: string) =>
  // Only the agent pane prints these: the page never does.
  tui.waitFor((s) => s.includes(text) && !s.includes(not));

/** Click a tree row by its title (SGR mouse, 1-based). */
function click(tui: PtyCapi, title: string): void {
  const { x, y } = tui.at(title);
  const pos = `${String(x + 1)};${String(y + 1)}`;
  tui.write(`\x1b[<0;${pos}M\x1b[<0;${pos}m`);
}

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 agent pane follows the selected node',
  { timeout: 120_000 },
  () => {
    test('a click or an arrow onto a subtask shows its run; one without a run shows the lead', async () => {
      const w = await world({
        agents: { leader: 'says-lead', worker: 'says-worker' },
        env: { CAPTAIN_SCHEDULER: '1' },
      });
      const { task: root } = await w.capJson<{
        task: Task;
      }>`task new ${'Ship blog'} --phase draft --brief ${'b'} --acceptance ${'a'}`;
      const { task: first } = await w.capJson<{
        task: Task;
      }>`task new ${'Write post'} --parent ${root.id} --brief ${'b'} --acceptance ${'a'}`;
      const { task: second } = await w.capJson<{
        task: Task;
      }>`task new ${'Pick domain'} --parent ${root.id} --brief ${'b'} --acceptance ${'a'}`;
      // The second waits on the first, so it has no run while the first works.
      await w.capJson`task block ${first.id} ${second.id}`;
      await w.capJson`plan approve ${root.id} --expect-version 0`;
      const runs = await until(async () => {
        const r = (await w.capJson<{ task: Live }>`task get ${root.id}`).task;
        const f = (await w.capJson<{ task: Live }>`task get ${first.id}`).task;
        return r.leaderRunId && f.currentRunId
          ? { lead: r.leaderRunId, worker: f.currentRunId }
          : undefined;
      });
      await w.capJson`wait --any ${runs.lead}:idle --timeout 30s`;
      await w.capJson`wait --any ${runs.worker}:idle --timeout 30s`;
      expect(
        (await w.capJson<{ task: Live }>`task get ${second.id}`).task.currentRunId,
      ).toBeFalsy();

      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], SIZE);
      await tui.waitFor('Ship blog');
      tui.write('\r');
      await tui.waitFor((s) => s.includes(' 树 ') && s.includes('Pick domain'));
      // The root is selected: its lead's terminal.
      await shows(tui, 'Lead terminal here.', 'Worker terminal here.');

      // One click on the working subtask: its worker's terminal.
      click(tui, 'Write post');
      await shows(tui, 'Worker terminal here.', 'Lead terminal here.');

      // An arrow onto the waiting subtask: nothing runs there, so the lead's terminal again.
      tui.write(DOWN);
      await until(() =>
        tui
          .screen()
          .split('\n')
          .find((l) => l.includes('▸'))
          ?.includes('Pick domain')
          ? true
          : undefined,
      );
      await shows(tui, 'Lead terminal here.', 'Worker terminal here.');

      // And back up with the arrow.
      tui.write('\x1b[A');
      await shows(tui, 'Worker terminal here.', 'Lead terminal here.');

      // Stopping the shown run (Mac mini 12/19): the pane leaves its dead terminal for the lead,
      // never retrying the gone socket.
      await w.capJson`run stop ${runs.worker} --yes`;
      await w.capJson`wait --any ${runs.worker}:exited,killed --timeout 30s`;
      await shows(tui, 'Lead terminal here.', 'Worker terminal here.');
      expect(tui.screen()).not.toContain('连不上终端');
      await new Promise((r) => setTimeout(r, 2500));
      expect(tui.screen()).not.toContain('连不上终端');

      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });

    test('typing to a task with no agent starts one, with the words as its first message', async () => {
      const w = await world({ agents: { worker: 'answer' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Tidy README'}`;
      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], SIZE);
      await tui.waitFor('Tidy README');
      tui.write('\r');
      await tui.waitFor((s) => s.includes(' 树 ') && s.includes('没有 agent 在跑'));
      await tui.waitFor('给它起一个 agent');
      // Into the agent pane, and say what to do.
      tui.write(`${PREFIX}\x1b[C`);
      await new Promise((r) => setTimeout(r, 500));
      tui.write('fix the typos');
      await tui.waitFor('> fix the typos');
      tui.write('\r');
      const run = await until(async () => {
        const t = (await w.capJson<{ task: Live }>`task get ${task.id}`).task;
        return t.currentRunId ?? undefined;
      });
      await until(() =>
        w.agentLog().some((e) => e.t === 'input' && String(e['text']).includes('fix the typos'))
          ? true
          : undefined,
      );
      // The pane now shows that agent's terminal.
      await tui.waitFor('Ready.');
      expect(run).toMatch(/^r_/);
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
