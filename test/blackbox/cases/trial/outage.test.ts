// Exploratory HS112 (12/24): the usage limit or an outage of Claude's servers ended an eval's
// variants as failed, with what they had spent; an ordinary task's agent goes on by itself.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

interface View {
  state: string;
  variants: {
    outcome: string;
    durationSec: number | null;
    verify: { verdict: string | null; summary?: string | null };
  }[];
}

async function run(agents: Record<string, string>) {
  const w = await world({
    agents,
    env: { CAPTAIN_TEST_OUTAGE_MS: '6000', CAPTAIN_TEST_LIMIT_MS: '3000' },
  });
  writeFileSync(
    join(w.home, 'config.json'),
    JSON.stringify({ verify: { commands: ['test -f work.txt'] } }),
  );
  const { task } = await w.capJson<{ task: Task }>`task new One --brief go --acceptance ok`;
  const { trial } = await w.capJson<{
    trial: { id: string } | null;
  }>`trial start ${task.id} --variants ${'sonnet'} --budget ${'2'} --verifier ${'opus'}`;
  let view: View | undefined;
  await until(
    'the trial',
    async () => {
      view = await w.capJson<View>`trial show ${trial?.id ?? ''}`;
      return view.state === 'done';
    },
    60_000,
  );
  return { w, variant: view?.variants[0] };
}

describe.skipIf(!realDaemonAvailable())('an error that passes', { timeout: 90_000 }, () => {
  test("a variant's worker goes on after an outage; the wait is no part of its time", async () => {
    const { w, variant } = await run({ worker_sonnet: 'trial-outage', verifier: 'verify-pass' });
    expect(variant).toMatchObject({ outcome: 'finished', verify: { verdict: 'pass' } });
    expect(variant?.durationSec).toBeLessThan(5);
    expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
  });

  test('its verifier goes on after the usage limit, with one card meanwhile', async () => {
    const { w, variant } = await run({
      worker_sonnet: 'trial-work',
      verifier: 'verify-at-limit',
    });
    expect(variant).toMatchObject({ outcome: 'finished', verify: { verdict: 'pass' } });
    const { items } = await w.capJson<{ items: Ask[] }>`ask list`;
    expect(items.map((a) => [a.reason, a.state])).toEqual([['usage_limit', 'dismissed']]);
  });

  test('an error that comes back ends the variant at once', async () => {
    const { variant } = await run({ worker_sonnet: 'no-credit', verifier: 'verify-pass' });
    expect(variant?.outcome).toBe('failed');
  });
});
