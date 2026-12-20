// Desktop line Q: Claude Code reports working / blocked / done over OSC 7501. The Rust daemon puts
// it on the run as agentStatus (protocol 1.27) so clients see it at once. The TS daemon is frozen
// and never reads it.
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 20_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const runOf = async (w: World, id: string) => (await w.capJson<{ run: Run }>`run get ${id}`).run;

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'agent program status',
  { timeout: 60_000 },
  () => {
    test('the run carries what the agent says, and why it is blocked', async () => {
      const w = await world({ agents: { worker: 'program-status' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Pick one'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await until(
        'blocked on a question',
        async () => (await runOf(w, run.id)).agentStatus === 'blocked',
      );
      expect((await runOf(w, run.id)).agentStatusKind).toBe('question');

      await w.capJson`run send ${run.id} --text ${'the first'}`;
      await until('idle again', async () => (await runOf(w, run.id)).agentStatus === 'idle');
      expect((await runOf(w, run.id)).agentStatusKind).toBeUndefined();
    });
  },
);
