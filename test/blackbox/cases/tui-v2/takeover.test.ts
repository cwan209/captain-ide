// Taking an agent's terminal over in the v2 mux (V2-RUST §4.3), the v2 form of the old TUI's
// "enter takes the terminal over, ^b o hands it back": the agent pane takes the run over when the
// person comes into it and hands it back when they leave it (focus moves away, or they detach).
// Only the Rust capi has the mux, so this runs with CAPTAIN_BLACKBOX_CLI=rust.
import type { Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import {
  CLI_IMPL,
  closeAllWorlds,
  IMPL,
  realDaemonAvailable,
  world,
  type World,
} from '../../harness.ts';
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
const UP = '\x1b[A';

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
      tui.write(`${PREFIX}${DOWN}`);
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

      // Up to the page in the same window hands it back (#250).
      tui.write(`${PREFIX}${UP}`);
      await until(async () => ((await takenOver(w, run.id)) ? undefined : true));
      // ⏎ on the page goes into the terminal, as the dogfood did it; up again hands it back.
      tui.write('\r');
      await until(async () => ((await takenOver(w, run.id)) ? true : undefined));
      tui.write('typed after enter\r');
      await until(() =>
        w.agentLog().some((e) => e.t === 'input' && String(e['text']).includes('typed after enter'))
          ? true
          : undefined,
      );
      tui.write(`${PREFIX}${UP}`);
      await until(async () => ((await takenOver(w, run.id)) ? undefined : true));
      tui.write(`${PREFIX}${DOWN}`);
      await until(async () => ((await takenOver(w, run.id)) ? true : undefined));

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

      // #302/#344 (Rust daemon only): the lines the person typed are on the task, and nothing
      // the daemon typed itself (the run's first prompt) is.
      if (IMPL !== 'rust') return;
      const h = await w.capJson<{ items: { text: string }[] }>`task history ${task.id}`;
      const said = h.items
        .map((i) => i.text)
        .filter((t) => t.includes('the person typed in the terminal of'));
      expect(said).toEqual([
        `note: the person typed in the terminal of worker ${run.id} (take-over): hello from the pane`,
        `note: the person typed in the terminal of worker ${run.id} (take-over): typed after enter`,
      ]);
    });

    // The TS daemon (frozen) delivers them anyway; blackbox-rust-cli runs this file against it.
    test.skipIf(IMPL !== 'rust')(
      "automatic messages wait while the person has the terminal; the person's own still go (§6.2)",
      async () => {
        const w = await world({ agents: { worker: 'answer', captain: 'captain-relay' } });
        servers.push(`${w.home}/mux/sock`);
        const { task } = await w.capJson<{ task: { id: string } }>`task new ${'Relay task'}`;
        const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
        await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
        const tui = ptyCapi(w, ['tui'], { cols: 140, rows: 36 });
        await tui.waitFor('Relay task');
        tui.write('\r');
        await tui.waitFor('Ready.');
        tui.write(`${PREFIX}${DOWN}`);
        await until(async () => ((await takenOver(w, run.id)) ? true : undefined));

        const got = (text: string): boolean =>
          w.agentLog().some((e) => e.t === 'input' && String(e['text']).includes(text));
        // Captain relays to the worker (as an agent, not the person): it is held.
        await w.capJson`captain send ${'relay it'}`;
        await until(async () => {
          const { items } = await w.capJson<{ items: { body: string }[] }>`captain history`;
          return items.some((m) => m.body.includes('Relayed.')) ? true : undefined;
        });
        // The person's own message still goes, and after it the relay has still not.
        const sent = await w.capJson<{
          outcome: string;
        }>`run send ${run.id} --text ${'mine, while I type'}`;
        expect(sent.outcome).toBe('delivered');
        await until(() => (got('mine, while I type') ? true : undefined));
        await new Promise((r) => setTimeout(r, 1000));
        expect(got('Captain says')).toBe(false);

        // Hand-back delivers what waited, through the inbox as before.
        tui.write(`${PREFIX}${UP}`);
        await until(async () => ((await takenOver(w, run.id)) ? undefined : true));
        await until(() => (got('Captain says') ? true : undefined));
        const relayed = w
          .agentLog()
          .find((e) => e.t === 'input' && String(e['text']).includes('Captain says'));
        expect(relayed?.['via']).toBe('socket');
        tui.write(`${PREFIX}d`);
        expect(await tui.exited).toBe(0);
      },
    );

    test('a run that asks for focus reports is still handed back when focus leaves (#250)', async () => {
      // Claude Code turns focus reports on itself: leaving the pane then sends the run a focus
      // report too, which must not read as typing and take the run straight back.
      const w = await world({ agents: { worker: 'focus-aware' } });
      servers.push(`${w.home}/mux/sock`);
      const { task } = await w.capJson<{ task: { id: string } }>`task new ${'Focus task'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
      const tui = ptyCapi(w, ['tui'], { cols: 140, rows: 36 });
      await tui.waitFor('Focus task');
      tui.write('\r');
      await tui.waitFor('Ready.');
      tui.write(`${PREFIX}${DOWN}`);
      await until(async () => ((await takenOver(w, run.id)) ? true : undefined));
      tui.write('hi\r');
      await until(() =>
        w.agentLog().some((e) => e.t === 'input' && String(e['text']).includes('hi'))
          ? true
          : undefined,
      );
      tui.write(`${PREFIX}${UP}`);
      await until(async () => ((await takenOver(w, run.id)) ? undefined : true));
      // And it stays handed back.
      await new Promise((r) => setTimeout(r, 1500));
      expect(await takenOver(w, run.id)).toBe(false);
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });

    test("a run starting under the agent pane is not taken over by the terminal's answers (#345)", async () => {
      // The pane follows the selected task, so it attaches to a run as it starts; the mux answers
      // the run's startup queries on the pane's input while the person is on the page.
      const w = await world({ agents: { worker: 'queries-terminal' } });
      servers.push(`${w.home}/mux/sock`);
      const { task } = await w.capJson<{ task: { id: string } }>`task new ${'Query task'}`;
      const tui = ptyCapi(w, ['tui'], { cols: 140, rows: 36 });
      await tui.waitFor('Query task');
      tui.write('\r');
      await tui.waitFor('m 操作');
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
      await tui.waitFor('Ready.');
      await new Promise((r) => setTimeout(r, 1500));
      expect(await takenOver(w, run.id)).toBe(false);
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
