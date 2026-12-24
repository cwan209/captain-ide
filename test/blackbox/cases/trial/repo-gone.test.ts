// Exploratory HS113 (12/24): the repository was moved away while an eval ran. The variant "changed
// nothing", or it was "running" for good and held its task.
import { execFileSync } from 'node:child_process';
import { mkdirSync, renameSync } from 'node:fs';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())(
  'an eval without its repository',
  { timeout: 60_000 },
  () => {
    test('ends, and says that nothing was checked', async () => {
      const w = await world({ agents: { worker_sonnet: 'trial-late', verifier: 'verify-pass' } });
      const { task } = await w.capJson<{ task: Task }>`task new One --brief go --acceptance ok`;
      const { trial } = await w.capJson<{
        trial: { id: string } | null;
      }>`trial start ${task.id} --variants ${'sonnet'} --budget ${'2'} --verifier ${'opus'}`;
      const branch = `captain/${task.id}-try-1`;
      const committed = () =>
        execFileSync('git', ['-C', w.repo, 'ls-tree', '--name-only', branch]).includes('work.txt');
      await until('the commit', () => Promise.resolve(committed()));
      renameSync(w.repo, `${w.repo}-moved`);
      mkdirSync(w.repo); // capi runs there
      const show = async () =>
        w.capJson<{
          state: string;
          variants: { outcome: string; verify: { verdict: string | null; summary: string } }[];
        }>`trial show ${trial?.id ?? ''}`;
      await until('the trial', async () => (await show()).state === 'done', 30_000);
      const [variant] = (await show()).variants;
      expect(variant?.verify.verdict).toBeNull();
      expect(variant?.verify.summary).toBe(
        `Nothing was checked: the repository ${w.repo} was moved away or deleted`,
      );
    });
  },
);
