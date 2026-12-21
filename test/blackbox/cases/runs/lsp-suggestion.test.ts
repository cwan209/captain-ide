// #684: Claude Code's "LSP plugin recommendation" opens mid-turn after an edit when a language
// server is installed but its plugin isn't. Left open it holds the prompt (messages wait) and a
// stray Enter installs a plugin into the person's account. The Rust daemon answers it "Not now"
// (Esc) while it is on screen, and never sends Esc otherwise (that would interrupt the turn).
// The TS daemon is frozen.
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'agent pop-ups',
  { timeout: 60_000 },
  () => {
    test('the LSP plugin suggestion is closed with Esc and the turn goes on', async () => {
      const w = await world({ agents: { worker: 'lsp-suggestion' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Edit main.rs'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      // Well under the dialog's own 30 s close: the daemon closed it, not the timeout.
      const got = await w.capJson<{ outcome: string }>`wait --any ${run.id}:idle --timeout 15s`;
      expect(got.outcome).toBe('met');
      const log = w.agentLog();
      expect(log.filter((e) => e.t === 'lsp_dialog')).toEqual([
        expect.objectContaining({ answer: 'esc' }),
      ]);
      // No Esc outside the dialog (it would have interrupted the turn).
      expect(log.filter((e) => e.t === 'keys' && e['text'] === 'esc')).toEqual([]);
    });
  },
);
