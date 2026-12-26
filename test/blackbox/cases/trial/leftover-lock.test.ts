// A power cut in the middle of a variant's commit leaves git's lock. What the variant changed last
// could not be committed, its check passed all the same, and the pick delivered less than it saw.
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())(
  'an eval whose last changes cannot be committed',
  { timeout: 90_000 },
  () => {
    test('says so, and does not pass', async () => {
      const w = await world({ agents: { worker: 'trial-locked', verifier: 'verify-pass' } });
      const { task } = await w.capJson<{ task: Task }>`task new One --brief go --acceptance ok`;
      const { trial } = await w.capJson<{
        trial: { id: string } | null;
      }>`trial start ${task.id} --variants sonnet --budget 2`;
      const show = async () =>
        w.capJson<{
          state: string;
          variants: { verify: { verdict: string | null; summary?: string | null } }[];
        }>`trial show ${trial?.id ?? ''}`;
      await until('the trial', async () => (await show()).state === 'done', 45_000);
      const verify = (await show()).variants[0]?.verify;
      expect(verify?.verdict).toBe('fail');
      expect(JSON.stringify(verify)).toContain('last changes could not be committed');
      expect(JSON.stringify(verify)).toContain('HEAD.lock');
    });
  },
);
