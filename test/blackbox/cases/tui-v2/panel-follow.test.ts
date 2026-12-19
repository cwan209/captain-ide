// Panes bound to a place, not a run (V2-RUST §4.3): `capi panel agent <task>` shows whichever run
// works on the task and moves on to the next one by itself; `capi run attach` relays one run.
// Only the Rust capi has panels, so this runs with CAPTAIN_BLACKBOX_CLI=rust.
import type { Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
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

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'capi panel agent',
  { timeout: 90_000 },
  () => {
    test('waits for a run, shows it, types into it, and follows a rerun', async () => {
      const w = await world({ agents: { worker: 'answer' } });
      const { task } = await w.capJson<{ task: { id: string } }>`task new ${'Say hello'}`;

      const pane = ptyCapi(w, ['panel', 'agent', task.id], { cols: 100, rows: 30 });
      await pane.waitFor('现在没有 agent 在跑');

      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
      await pane.waitFor((s) => !s.includes('现在没有 agent 在跑'));
      const first = pane.screen();

      // The first key takes the run over (the TS daemon types only into taken-over runs); the fake
      // agent does not echo, so the input shows in its log.
      pane.write('hello from the pane\r');
      await until(() =>
        w
          .agentLog()
          .some((e) => e.t === 'input' && String(e['text']).includes('hello from the pane'))
          ? true
          : undefined,
      );
      expect((await w.capJson<{ run: Run }>`run get ${run.id}`).run.takenOver).toBe(true);

      await w.capJson`run stop ${run.id} --yes`;
      await pane.waitFor((s) => s.includes('现在没有 agent'));
      // The task still names its ended run; attaching to it is refused, which used to show as
      // "连不上终端：cannot configure the socket" on macOS for as long as the task stayed done.
      await new Promise((r) => setTimeout(r, 3000));
      expect(pane.screen()).not.toContain('连不上');
      const { run: again } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      expect(again.id).not.toBe(run.id);
      await w.capJson`wait --any ${again.id}:idle --timeout 60s`;
      await pane.waitFor((s) => !s.includes('会话结束') && !s.includes('现在没有 agent'));
      expect(first).toContain('Ready.');
      pane.kill();
    });

    test('captain: switches the TS Captain to its terminal, typing reaches it', async () => {
      // The dock → terminal switch only exists with the old dock; v2 Captain starts in a terminal.
      const w = await world({
        agents: { captain: 'captain' },
        env: { CAPTAIN_CAPTAIN_TERMINAL: '0' },
      });
      await w.capJson`captain send ${'hello'}`;
      await until(async () => {
        const s = await w.capJson<{ run: Run | null }>`captain status`;
        return s.run?.state === 'idle' ? true : undefined;
      });
      const pane = ptyCapi(w, ['panel', 'captain'], { cols: 100, rows: 30 });
      const term = await until(async () => {
        const s = await w.capJson<{ run: Run | null; mode: string }>`captain status`;
        return s.mode === 'terminal' && s.run?.state === 'idle' ? s.run : undefined;
      }, 60_000);
      // The TS daemon takes Captain's terminal over; the Rust one takes the person's keys
      // directly, so agents' messages aren't held while the cursor sits there.
      expect(term.takenOver).toBe(IMPL === 'ts');
      await pane.waitFor((s) => s.trim().length > 0 && !s.includes('连不上'));
      pane.write('typed into captain\r');
      await until(() =>
        w
          .agentLog()
          .some((e) => e.t === 'input' && String(e['text']).includes('typed into captain'))
          ? true
          : undefined,
      );
      pane.kill();
    });

    test('captain: the pane comes back after the daemon restarts, and typing reaches Captain', async () => {
      const w = await world({ agents: { captain: 'captain' } });
      const pane = ptyCapi(w, ['panel', 'captain'], { cols: 100, rows: 30 });
      const first = await until(async () => {
        const s = await w.capJson<{ run: Run | null; mode: string }>`captain status`;
        return s.mode === 'terminal' && s.run?.state === 'idle' ? s.run : undefined;
      }, 60_000);
      await pane.waitFor((s) => s.trim().length > 0 && !s.includes('连不上'));

      // A restart closes every attach without an `ended` frame; the pane used to keep relaying
      // keys into the dead socket, silently, until the mux server was killed.
      await w.daemon.stop();
      await pane.waitFor((s) => s.includes('captaind') || s.includes('连不上'));
      await w.daemon.start();
      const second = await until(async () => {
        const s = await w.capJson<{ run: Run | null; mode: string }>`captain status`;
        return s.mode === 'terminal' && s.run?.state === 'idle' && s.run.id !== first.id
          ? s.run
          : undefined;
      }, 60_000);
      await pane.waitFor((s) => !s.includes('captaind') && !s.includes('连不上'));
      pane.write('typed after restart\r');
      await until(() =>
        w
          .agentLog()
          .some((e) => e.t === 'input' && String(e['text']).includes('typed after restart'))
          ? true
          : undefined,
      );
      expect(second.id).not.toBe(first.id);
      pane.kill();
    });

    test('captain: typing reaches Captain after a daemon crash (SIGKILL)', async () => {
      const w = await world({
        agents: { captain: 'captain' },
        // As shipped: Captain lives in its terminal from the start, so recovery resumes it there.
        env: { CAPTAIN_CAPTAIN_TERMINAL: '1' },
      });
      // A message makes the session resumable, so the restarted daemon resumes it by itself.
      await w.capJson`captain send ${'hello'}`;
      const pane = ptyCapi(w, ['panel', 'captain'], { cols: 100, rows: 30 });
      const first = await until(async () => {
        const s = await w.capJson<{ run: Run | null; mode: string }>`captain status`;
        return s.mode === 'terminal' && s.run?.state === 'idle' ? s.run : undefined;
      }, 60_000);
      await pane.waitFor((s) => s.trim().length > 0 && !s.includes('连不上'));

      // The crash-recovery resume came up without take-over, so the daemon dropped every key
      // typed into the pane (#244, Mac mini retest).
      await w.daemon.kill9();
      await pane.waitFor((s) => s.includes('captaind') || s.includes('连不上'));
      await w.daemon.start();
      const second = await until(async () => {
        const s = await w.capJson<{ run: Run | null; mode: string }>`captain status`;
        return s.mode === 'terminal' && s.run?.state === 'idle' && s.run.id !== first.id
          ? s.run
          : undefined;
      }, 60_000);
      await pane.waitFor((s) => !s.includes('captaind') && !s.includes('连不上'));
      pane.write('typed after crash\r');
      await until(() =>
        w.agentLog().some((e) => e.t === 'input' && String(e['text']).includes('typed after crash'))
          ? true
          : undefined,
      );
      // Resumed by the restarted daemon itself, not started fresh by the pane.
      expect(second.resumedFrom).not.toBeNull();
      expect(second.id).not.toBe(first.id);
      pane.kill();
    });
  },
);
