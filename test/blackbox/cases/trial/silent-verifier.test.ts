// Exploratory HS114 (12/24): an eval's verifier that ended its turn without a verdict left the
// variant without one, its worker paid for. An ordinary check starts a second verifier.
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

/** The variant once its trial has ended, and how many verifiers looked at it. */
async function judgedBy(verifier: string) {
  const w = await world({ agents: { worker_sonnet: 'trial-work', verifier } });
  const { task } = await w.capJson<{ task: Task }>`task new One --brief go --acceptance ok`;
  const { trial } = await w.capJson<{
    trial: { id: string } | null;
  }>`trial start ${task.id} --variants ${'sonnet'} --budget ${'2'} --verifier ${'opus'}`;
  const show = async () =>
    w.capJson<{
      state: string;
      variants: { outcome: string; verify: { verdict: string | null; summary: string } }[];
    }>`trial show ${trial?.id ?? ''}`;
  await until('the trial', async () => (await show()).state === 'done', 60_000);
  const { groups } = await w.capJson<{ groups: unknown[] }>`trial stats`;
  const { items } = await w.capJson<{ items: Run[] }>`run list --limit 50`;
  return {
    variant: (await show()).variants[0],
    groups,
    verifiers: items.filter((r) => r.role === 'verifier').length,
  };
}

describe.skipIf(!realDaemonAvailable())(
  'an eval whose verifier says nothing',
  { timeout: 90_000 },
  () => {
    test('has a second one look', async () => {
      const { variant, verifiers, groups } = await judgedBy('verify-silent-first');
      expect(variant).toMatchObject({ outcome: 'finished', verify: { verdict: 'pass' } });
      expect(verifiers).toBe(2);
      expect(groups).toHaveLength(1);
    });

    test('says so after the second, and starts no third', async () => {
      const { variant, verifiers, groups } = await judgedBy('verify-silent');
      expect(variant).toMatchObject({ outcome: 'finished', verify: { verdict: null } });
      expect(variant?.verify.summary).toContain('ended without a verdict');
      expect(verifiers).toBe(2);
      // Nobody judged it, so it says nothing about its model (HS117).
      expect(groups).toEqual([]);
    });
  },
);
