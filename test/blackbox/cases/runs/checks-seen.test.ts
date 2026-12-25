// A verifier that cannot tell whether the worker's "tests pass" is true runs them all again. The
// daemon saw them pass on the same files, and says so (Luke 12/24).
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('checks the daemon saw', () => {
  test('tests run before the commit stand in the task’s history', { timeout: 90_000 }, async () => {
    const w = await world({
      agents: { worker: 'tests-then-commits', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Tested'} --phase approved --brief ${'b'} --acceptance ${'tests pass'}`;
    await w.capJson<{ run: Run }>`run start ${task.id}`;
    const history = async () =>
      (await w.capJson<{ items: { text: string }[] }>`task history ${task.id}`).items
        .map((i) => i.text)
        .join('\n');
    await until('the check', async () => (await history()).includes('saw these checks end'));
    expect(await history()).toMatch(/`make test`: passed \(exit code 0\), \d+ s/);
  });

  test('so do tests run in one line with the edit before them', { timeout: 90_000 }, async () => {
    const w = await world({
      agents: { worker: 'edits-and-tests', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Edited'} --phase approved --brief ${'b'} --acceptance ${'tests pass'}`;
    await w.capJson<{ run: Run }>`run start ${task.id}`;
    const history = async () =>
      (await w.capJson<{ items: { text: string }[] }>`task history ${task.id}`).items
        .map((i) => i.text)
        .join('\n');
    await until('the check', async () => (await history()).includes('saw these checks end'));
    expect(await history()).toMatch(/`make test`: passed \(exit code 0\), \d+ s/);
  });

  test('tests that passed on other files prove nothing', { timeout: 90_000 }, async () => {
    const w = await world({
      agents: { worker: 'tests-a-copy', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Broken'} --phase approved --brief ${'b'} --acceptance ${'tests pass'}`;
    await w.capJson<{ run: Run }>`run start ${task.id}`;
    const items = async () =>
      (await w.capJson<{ items: { text: string }[] }>`task history ${task.id}`).items;
    const verdicts = async () =>
      (await w.capJson<{ items: unknown[] }>`verdict list ${task.id}`).items.length;
    await until('the verdict', async () => (await verdicts()) > 0, 60_000);
    // The commands did run, and passed.
    const ran = w.agentLog().filter((e) => JSON.stringify(e).includes('PostToolUse"'));
    expect(ran.length).toBeGreaterThanOrEqual(2);
    expect((await items()).filter((i) => i.text.includes('saw these checks end'))).toEqual([]);
  });

  test('a subtask is finished by them, without a verifier', { timeout: 90_000 }, async () => {
    const w = await world({
      agents: { worker: 'tests-then-commits', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new ${'Whole'} --phase approved --brief ${'b'} --acceptance ${'it works'}`;
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Small'} --parent ${root.id} --phase approved --brief ${'b'} --acceptance ${'tests pass'}`;
    await w.capJson<{ run: Run }>`run start ${task.id}`;
    const intent = async () =>
      (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent === 'done';
    await until('the subtask to be done', intent);
    const { items: runs } = await w.capJson<{ items: Run[] }>`run list --task-id ${task.id}`;
    expect(runs.map((r) => r.role)).toEqual(['worker']);
    const { items } = await w.capJson<{
      items: { summary: string }[];
    }>`verdict list ${task.id}`;
    expect(items.map((v) => v.summary)).toEqual(['tests passed: `make test`']);
  });
});
