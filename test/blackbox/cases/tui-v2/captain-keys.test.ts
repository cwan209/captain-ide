// The Captain pane takes the person's keys whoever started Captain (V2-RUST §4.3): the daemon
// starts it on the first `captain send` and after a restart, and its
// pane must still type into it. No take-over: that would hold agents' messages while the cursor
// sits there. Instead a message waits only while the person has a line half typed, and lands
// after their Enter, not inside their words. Rust daemon only (the TS daemon is frozen).
import type { Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import {
  CLI_IMPL,
  IMPL,
  closeAllWorlds,
  realDaemonAvailable,
  world,
  type World,
} from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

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
}

/** Captain's run once it is in its terminal and idle. */
const terminal = (w: World) =>
  until(async () => {
    const s = await w.capJson<Status>`captain status`;
    return s.mode === 'terminal' && s.run?.state === 'idle' ? s.run : undefined;
  }, 60_000);

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust' || IMPL !== 'rust')(
  'v2 Captain pane keys',
  { timeout: 90_000 },
  () => {
    // #244: after a graceful (SIGTERM) restart the pane took no keys, in production's mode where
    // Captain is a terminal from the start and nobody ever takes it over.
    test.each(['SIGTERM', 'SIGKILL'] as const)(
      'a Captain the daemon started still takes what is typed in its pane (%s restart)',
      async (signal) => {
        const w = await world({
          agents: { captain: 'captain' },
          env: { CAPTAIN_CAPTAIN_TERMINAL: '1' },
        });
        await w.capJson`captain send ${'hello'}`;
        const pane = ptyCapi(w, ['panel', 'captain'], { cols: 100, rows: 30 });
        const first = await terminal(w);
        await pane.waitFor('Hello, I am Captain');
        // A restart: recovery starts the next Captain itself, in the terminal, and the pane
        // reattaches to a run nobody took over.
        await (signal === 'SIGTERM' ? w.daemon.stop() : w.daemon.kill9());
        await pane.waitFor((s) => s.includes('captaind') || s.includes('连不上'));
        await w.daemon.start();
        const run = await until(async () => {
          const s = await w.capJson<Status>`captain status`;
          return s.mode === 'terminal' && s.run?.state === 'idle' && s.run.id !== first.id
            ? s.run
            : undefined;
        }, 60_000);
        await pane.waitFor((s) => !s.includes('captaind') && !s.includes('连不上'));
        await new Promise((r) => setTimeout(r, 1000));
        pane.write('typed into captain\r');
        await until(() =>
          w
            .agentLog()
            .some((e) => e.t === 'input' && String(e['text']).includes('typed into captain'))
            ? true
            : undefined,
        );
        // Not by taking it over: agents' messages must not wait on the person's cursor.
        expect((await w.capJson<{ run: Run }>`run get ${run.id}`).run.takenOver).toBe(false);
        // The restart's log names Captain: the reconcile report and the resume (S 12/19: a reader
        // checking that Captain survived saw only the lead in the report).
        const log = w.daemon.output().split('\n');
        expect(log.some((l) => l.includes('reconciled') && l.includes(first.id))).toBe(true);
        expect(log.some((l) => l.includes('captain resumed') && l.includes(run.id))).toBe(true);
        pane.kill();
      },
    );

    test('a message that arrives while a line is half typed lands after Enter', async () => {
      const w = await world({ agents: { captain: 'captain' } });
      await w.capJson`captain send ${'hello'}`;
      const pane = ptyCapi(w, ['panel', 'captain'], { cols: 100, rows: 30 });
      const run = await terminal(w);
      await pane.waitFor('Hello, I am Captain');
      pane.write('half typed');
      await new Promise((r) => setTimeout(r, 300));
      // Sent while the line is half typed: it must wait.
      const sent = w.capJson`run send ${run.id} --text ${'from elsewhere'}`;
      await new Promise((r) => setTimeout(r, 1500));
      const inputs = () =>
        w
          .agentLog()
          .filter((e) => e.t === 'input')
          .map((e) => String(e['text']));
      expect(inputs().some((t) => t.includes('from elsewhere'))).toBe(false);
      pane.write(' line\r');
      await sent;
      const all = await until(() => {
        const i = inputs();
        return i.some((t) => t.includes('from elsewhere')) ? i : undefined;
      });
      const mine = all.findIndex((t) => t.includes('half typed line'));
      const theirs = all.findIndex((t) => t.includes('from elsewhere'));
      expect(mine).toBeGreaterThanOrEqual(0);
      expect(mine).toBeLessThan(theirs);
      expect(all[mine]).not.toContain('from elsewhere');
      pane.kill();
    });

    test('asking for the dock leaves the terminal Captain alone', async () => {
      // Production's mode: Captain is a terminal from the start (test mode defaults to the dock).
      const w = await world({
        agents: { captain: 'captain' },
        env: { CAPTAIN_CAPTAIN_TERMINAL: '1' },
      });
      await w.capJson`captain send ${'hello'}`;
      const run = await terminal(w);
      // A client that still asks for the dock (the web did) used to kill the pane's session and
      // resume it headless. In terminal mode there is no dock: nothing changes.
      const r = await w.capJson<Status>`captain terminal --no-on`;
      expect(r.mode).toBe('terminal');
      expect(r.run?.id).toBe(run.id);
      await new Promise((res) => setTimeout(res, 1000));
      const s = await w.capJson<Status>`captain status`;
      expect(s.mode).toBe('terminal');
      expect(s.run?.id).toBe(run.id);
      expect(s.run?.endedAt).toBeNull();
    });
  },
);
