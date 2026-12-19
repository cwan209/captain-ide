// The daemon dies while `capi tui` is open (V2-RUST §4: the mux outlives the daemon, panes are bound
// to a place, not a run). The client stays up, the agent pane follows the run the daemon resumed,
// and typing there reaches the resumed process; Captain's pane comes back to Captain.
// Only the Rust capi has the mux, so this runs with CAPTAIN_BLACKBOX_CLI=rust.
import type { Run, Task, TaskNode } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { stopMuxServer } from '../../mux.ts';
import { ptyCapi } from '../../pty.ts';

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

/** Whether the process that runs `runId` got a line containing `text`. */
const typedInto = (w: World, runId: string, text: string): boolean => {
  const log = w.agentLog();
  const pid = log.find((e) => e.t === 'start' && e['runId'] === runId)?.pid;
  return log.some((e) => e.t === 'input' && e.pid === pid && String(e['text']).includes(text));
};

const DOWN_NOTICES = ['连不上', '重连中', '终端断了'];

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 mux across a daemon crash',
  { timeout: 150_000 },
  () => {
    test('kill -9 with the TUI open: it stays, the agent pane follows the resumed run, keys reach it', async () => {
      const w = await world({ agents: { captain: 'captain', worker: 'answer' } });
      servers.push(`${w.home}/mux/sock`);
      await w.capJson`captain send ${'hello'}`;
      const { task } = await w.capJson<{ task: Task }>`task new ${'Echo task'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;

      const tui = ptyCapi(w, ['tui'], { cols: 140, rows: 36 });
      let exited = false;
      void tui.exited.then(() => {
        exited = true;
      });
      await tui.waitFor('Echo task');
      tui.write('\r');
      await tui.waitFor('Ready.');
      tui.write(`${PREFIX}${DOWN}`);
      // Focus in takes the run over; keys reach an agent only then.
      await until(async () =>
        (await w.capJson<{ run: Run }>`run get ${run.id}`).run.takenOver ? true : undefined,
      );
      tui.write('before the crash\r');
      await until(() => (typedInto(w, run.id, 'before the crash') ? true : undefined));

      const captainBefore = (await w.capJson<{ run: Run | null }>`captain status`).run;
      await w.daemon.kill9();
      await w.daemon.start();

      // The daemon resumes the worker on its session as a new run, and Captain too.
      const resumed = await until(async () => {
        const t = (await w.capJson<{ task: TaskNode }>`task get ${task.id}`).task;
        if (t.currentRunId === null || t.currentRunId === run.id) return undefined;
        const r = (await w.capJson<{ run: Run }>`run get ${t.currentRunId}`).run;
        return r.state === 'idle' ? r : undefined;
      }, 60_000);
      expect(resumed.resumedFrom).toBe(run.id);
      const captainAfter = await until(async () => {
        const s = (await w.capJson<{ run: Run | null }>`captain status`).run;
        return s !== null && s.id !== captainBefore?.id && s.state === 'idle' ? s : undefined;
      }, 60_000);
      // A resume, not a fresh session (on the TS daemon the pane's switch may sit in between).
      expect(captainAfter.resumedFrom).not.toBeNull();
      expect(exited).toBe(false);

      // The agent pane, still focused, is on the resumed run: keys reach the new process.
      await tui.waitFor((s) => !DOWN_NOTICES.some((n) => s.includes(n)), 30_000);
      await until(async () => {
        tui.write('after the crash\r');
        await new Promise((r) => setTimeout(r, 1_000));
        return typedInto(w, resumed.id, 'after the crash') ? true : undefined;
      }, 30_000);

      // Home: Captain's pane shows Captain again, not a lost connection.
      tui.write(`${PREFIX}0`);
      await tui.waitFor('Hello, I am Captain');
      await tui.waitFor((s) => !DOWN_NOTICES.some((n) => s.includes(n)), 30_000);

      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
