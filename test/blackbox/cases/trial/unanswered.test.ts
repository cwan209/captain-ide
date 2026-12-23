// A question the person closes without an answer (不处理, 12/23): its agent had ended its turn to
// wait and waited for good, with no card left to answer, and the eval never ended.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';
import { verifyWith } from './done-trial.ts';

afterEach(closeAllWorlds);

async function until(what: string, ok: () => Promise<boolean>): Promise<void> {
  const end = Date.now() + 60_000;
  while (!(await ok())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a question closed without an answer',
  { timeout: 120_000 },
  () => {
    test('the version decides itself and the eval ends', async () => {
      const w = await world({ agents: { worker: 'trial-asks-idle', verifier: 'verify-pass' } });
      verifyWith(w, 'test -f work.txt');
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Add a greeting'} --brief ${'write work.txt'} --acceptance ${'work.txt exists'} --phase approved`;
      const { trial } = await w.capJson<{
        trial: { id: string };
      }>`trial start ${task.id} --variants ${'sonnet'} --budget ${'1'} --verifier ${'opus'}`;
      const asks = async () => (await w.capJson<{ items: Ask[] }>`ask list`).items;
      await until('the question and the end of its turn', async () => {
        const { items } = await w.capJson<{ items: Run[] }>`run list --task-id ${task.id}`;
        return (await asks()).length === 1 && items.some((r) => r.state === 'idle');
      });
      const [ask] = await asks();
      await w.capJson`ask dismiss ${ask?.id ?? ''}`;
      await until(
        'the eval to end',
        async () => (await w.capJson<{ state: string }>`trial show ${trial.id}`).state === 'done',
      );
      const shown = await w.capJson<{
        variants: { outcome: string; verify: { verdict: string } | null }[];
      }>`trial show ${trial.id}`;
      expect(shown.variants[0]).toMatchObject({
        outcome: 'finished',
        verify: { verdict: 'pass' },
      });
      expect(await asks()).toHaveLength(1);
      const told = w
        .agentLog()
        .filter((e) => e.t === 'input' && String(e['text']).includes('closed your question'));
      expect(told).toHaveLength(1);
    });
  },
);
