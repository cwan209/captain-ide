// Luke 12/24, as it happened: a check takes long, the person asks the worker whether it is done,
// the daemon restarts in between, and the tasks after it wait. None of that may cost the check or
// leave the tree standing.
import { mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { approve, child, live, node, until, workers } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

function open(w: World, gate: string): void {
  const gates = join(dirname(w.home), 'gates');
  mkdirSync(gates, { recursive: true });
  writeFileSync(join(gates, gate), '');
}

const checks = async (w: World, id: string) =>
  (await w.capJson<{ items: Run[] }>`run list --limit 200`).items.filter(
    (r) => r.taskId === id && r.role === 'verifier',
  );

/** Asks the task's worker a question and waits until it has answered. */
async function ask(w: World, id: string): Promise<void> {
  const asked = () =>
    w.agentLog().filter((e) => e.t === 'hook' && e['event'] === 'UserPromptSubmit').length;
  const before = asked();
  await until('a worker to ask', async () => (await workers(w, id)).some(live), 60_000);
  const worker = (await workers(w, id)).find(live);
  await w.capJson`run send ${worker?.id ?? ''} --text ${'done?'}`;
  await until('the question to arrive', () => Promise.resolve(asked() > before));
  await w.capJson`wait --any ${worker?.id ?? ''}:idle --timeout 60s`;
}

describe.skipIf(!realDaemonAvailable())('a slow check', () => {
  test(
    'outlives a question and a restart, and what waits for it starts',
    { timeout: 180_000 },
    async () => {
      const w = await world({
        agents: { worker: 'answers-in-check', leader: 'idle', verifier: 'verify-gated' },
        env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_SCHEDULER: '1' },
      });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Root'} --phase draft`;
      const first = await child(w, root.id, 'First');
      const next = await child(w, root.id, 'Next');
      await w.capJson`task block ${first.id} ${next.id}`;
      await approve(w, root);
      open(w, `answer-${first.id}`);

      const checking = async () => (await checks(w, first.id)).some((r) => r.state === 'working');
      await until('the check', checking, 60_000);
      await ask(w, first.id);
      expect((await node(w, first.id)).intent).toBe('verify');
      expect(await checks(w, first.id)).toHaveLength(1);

      await w.daemon.stop();
      await w.daemon.start();
      await until('the check to go on', checking, 60_000);
      await ask(w, first.id);
      expect((await node(w, first.id)).intent).toBe('verify');
      expect((await checks(w, first.id)).filter(live)).toHaveLength(1);
      expect(await workers(w, next.id)).toEqual([]);

      open(w, `verify-${first.id}`);
      await until('it to be done', async () => (await node(w, first.id)).intent === 'done', 60_000);
      await until('the next one', async () => (await workers(w, next.id)).length > 0, 60_000);
      const { items } = await w.capJson<{ items: Ask[] }>`ask list --state open`;
      expect(items).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    },
  );
});
