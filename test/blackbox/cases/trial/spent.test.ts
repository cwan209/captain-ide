// Exploratory P26 and P28 (12/22): what evals spent in the last 24 hours is the brake on starting
// more. A variant cut by a restart counted as free, since Claude says what a turn cost only when it
// ends, and deleting the task gave its trial's money back. Rust only: the TS daemon is frozen.
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const today = async (w: World) =>
  (await w.capJson<{ spentTodayUsd: number }>`trial presets`).spentTodayUsd;

interface Shown {
  state: string;
  spentUsd: number;
  variants: { run: string; costUsd: number | null }[];
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'what evals spent today',
  { timeout: 120_000 },
  () => {
    test('counts a variant cut by a restart, and the trial of a deleted task', async () => {
      const w = await world({ agents: { worker: 'report-work' } });
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Build it'} --brief ${'run the build'} --phase approved`;
      const { trial } = await w.capJson<{
        trial: { id: string };
      }>`trial start ${task.id} --variants sonnet --budget 1`;
      const show = () => w.capJson<Shown>`trial show ${trial.id}`;
      // Some replies in, and no bill yet.
      await until('the variant to have spent tokens', async () => {
        const r = await w.capJson<{
          runs: { segments: { tokens: unknown }[] }[];
        }>`task report ${task.id}`;
        return (r.runs[0]?.segments ?? []).filter((s) => s.tokens !== null).length >= 2;
      });
      expect((await show()).variants[0]?.costUsd).toBeNull();
      await w.daemon.kill9();
      await w.daemon.start();
      await until('the trial to end', async () => (await show()).state === 'done');

      const shown = await show();
      const cost = shown.variants[0]?.costUsd ?? 0;
      expect(cost).toBeGreaterThan(0);
      expect(shown.spentUsd).toBeGreaterThan(0);
      // The part before the cut was never billed: an estimate, counted with what came after it.
      const { items } = await w.capJson<{ items: Run[] }>`run list --task-id ${task.id}`;
      const cut = items.find((r) => r.state === 'interrupted');
      expect(cut?.costIsEstimate).toBe(true);
      expect(cut?.costUsd).toBeGreaterThan(0);
      expect(cost).toBeGreaterThanOrEqual(cut?.costUsd ?? Infinity);
      const spent = await today(w);
      expect(spent).toBe(shown.spentUsd);

      await w.capJson`task delete ${task.id} --yes`;
      expect(await today(w)).toBe(spent);
    });
  },
);
