// `capi run attach <run>`: the run's terminal in this one. It shows the agent's screen, typing
// reaches the agent, and Ctrl+] detaches while the agent keeps running.
// Also `capi tui`, the terminal UI that was removed: it says so, and where to go.
import type { Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

const DETACH = '\x1d'; // Ctrl+]

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'capi run attach',
  { timeout: 90_000 },
  () => {
    test('shows the run, types into it, and Ctrl+] leaves it running', async () => {
      const w = await world({ agents: { worker: 'answer' } });
      const { task } = await w.capJson<{ task: { id: string } }>`task new ${'Say hello'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
      await w.capJson`run takeover ${run.id} --on`;

      const term = ptyCapi(w, ['run', 'attach', run.id], { cols: 100, rows: 30 });
      await term.waitFor('Ready.');
      term.write('hello from attach\r');
      await expect
        .poll(
          () =>
            w
              .agentLog()
              .some((e) => e.t === 'input' && String(e['text']).includes('hello from attach')),
          { timeout: 20_000 },
        )
        .toBe(true);

      term.write(DETACH);
      expect(await term.exited).toBe(0);
      expect(term.raw()).toContain('the agent keeps running');
      const after = (await w.capJson<{ run: Run }>`run get ${run.id}`).run;
      expect(['idle', 'working']).toContain(after.state);
    });

    test('ends by itself when the run stops', async () => {
      const w = await world({ agents: { worker: 'answer' } });
      const { task } = await w.capJson<{ task: { id: string } }>`task new ${'Say hello'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 60s`;

      const term = ptyCapi(w, ['run', 'attach', run.id], { cols: 100, rows: 30 });
      await term.waitFor('Ready.');
      await w.capJson`run stop ${run.id} --yes`;
      expect(await term.exited).toBe(0);
      expect(term.raw()).toContain('ended');
    });
  },
);

describe.skipIf(CLI_IMPL !== 'rust')('capi tui', () => {
  test('says it was removed and what to use instead', async () => {
    const w = await world();
    const r = await w.cap`tui`;
    expect(r.code).toBe(2);
    expect(r.stderr).toContain('capi tui was removed');
    expect(r.stderr).toContain('Captain.app');
  });
});
