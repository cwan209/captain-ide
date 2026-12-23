// Versions of one eval are scored out of the same total (real eval, 12/23): the verifiers chose it
// themselves, and a task with three "done when" lines got 3/4 and 7/7.
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';
import { doneTrial } from './done-trial.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable() || IMPL === 'ts')(
  'the total of an eval',
  { timeout: 180_000 },
  () => {
    test('a verdict out of another total is refused, and the right one is taken', async () => {
      const w = await world({ agents: { worker: 'trial-work', verifier: 'verify-overcounts' } });
      const { id } = await doneTrial(w);
      const { variants } = await w.capJson<{
        variants: { verify: { passed: number | null; total: number | null } }[];
      }>`trial show ${id}`;
      expect(variants.map((v) => [v.verify.passed, v.verify.total])).toEqual([
        [1, 1],
        [1, 1],
      ]);
      const refusals = w
        .agentLog()
        .filter((e) => String(e['stdout']).includes('--total is 7, but it must be 1'));
      expect(refusals).toHaveLength(2);
    });
  },
);
