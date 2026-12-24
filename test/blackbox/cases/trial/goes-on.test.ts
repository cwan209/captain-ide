// Exploratory HS163 (12/24): a variant that asked beside its work (protocol 1.71) and was through
// read as waiting for the answer, so its eval ended only once somebody gave one.
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())(
  'an eval whose variant asks and goes on',
  { timeout: 90_000 },
  () => {
    test('ends without the answer, and takes the question with it', async () => {
      const w = await world({ agents: { worker: 'trial-goes-on', verifier: 'verify-pass' } });
      const { task } = await w.capJson<{ task: Task }>`task new One --brief go --acceptance ok`;
      const { trial } = await w.capJson<{
        trial: { id: string } | null;
      }>`trial start ${task.id} --variants ${'sonnet'} --budget ${'2'}`;
      const show = async () =>
        w.capJson<{
          state: string;
          variants: { outcome: string; verify: { verdict: string | null } }[];
        }>`trial show ${trial?.id ?? ''}`;
      await until('the trial', async () => (await show()).state === 'done', 45_000);
      expect((await show()).variants[0]).toMatchObject({
        outcome: 'finished',
        verify: { verdict: 'pass' },
      });
      const { items } = await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`;
      expect(items).toHaveLength(1);
      // Versions are compared as they were made: no answer changes one afterwards.
      expect(items[0]).toMatchObject({ goesOnWith: '8080', state: 'dismissed' });
    });
  },
);
