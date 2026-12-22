// A planned daemon stop (SIGTERM: `capi daemon restart`, an upgrade, launchd stopping it) must be at
// least as safe as a crash (§7.5): runs it ends are resumed on their sessions (#246), and a
// verification it cuts short is finished after the restart, not left in verify for good (#245).
// TS v1 is frozen with the same gap, so these run against the Rust daemon only.
import type { Ask, Run, Task } from '@captain/protocol';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

const runs = async (w: World): Promise<Run[]> =>
  (await w.capJson<{ items: Run[] }>`run list --limit 100`).items;
const getTask = async (w: World, id: string): Promise<Task> =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;

interface VerdictRow {
  stage: string;
  result: string;
  verifierRunId: string | null;
}
const verdicts = async (w: World, id: string): Promise<VerdictRow[]> =>
  (await w.capJson<{ items: VerdictRow[] }>`verdict list ${id}`).items;

async function stopAll(w: World): Promise<void> {
  for (const r of await runs(w)) {
    if (!['exited', 'killed', 'interrupted'].includes(r.state)) {
      await w.cap`run stop ${r.id} --yes --force`;
    }
  }
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'runs: a graceful daemon stop (SIGTERM)',
  { timeout: 120_000 },
  () => {
    test('an idle run is resumed on its session; nothing to ask', async () => {
      const w = await world({ agents: { worker: 'answer' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Keep going'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;

      await w.daemon.stop();
      await w.daemon.start();

      const all = await runs(w);
      expect(all.find((r) => r.id === run.id)?.state).toBe('interrupted');
      const next = all.find((r) => r.resumedFrom === run.id);
      expect(next).toMatchObject({ cwd: run.cwd, sessionRef: run.sessionRef, taskId: task.id });
      await w.capJson`wait --any ${next?.id ?? ''}:idle --timeout 30s`;
      expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('a working run is resumed too, with an interrupted ask', async () => {
      const w = await world({ agents: { worker: 'slow-task' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Mid-step'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:working --timeout 30s`;

      await w.daemon.stop();
      await w.daemon.start();

      const all = await runs(w);
      expect(all.find((r) => r.id === run.id)?.state).toBe('interrupted');
      const next = all.find((r) => r.resumedFrom === run.id);
      expect(next).toBeDefined();
      const asks = (await w.capJson<{ items: Ask[] }>`ask list`).items;
      expect(asks).toMatchObject([{ kind: 'interrupted', runId: run.id }]);
      await w.capJson`wait --any ${next?.id ?? ''}:idle --timeout 60s`;
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'verify: a daemon stop during verification',
  { timeout: 120_000 },
  () => {
    function autoVerify(verifier: string) {
      return world({
        agents: { worker: 'complete-task', verifier },
        env: { CAPTAIN_AUTO_VERIFY: '1' },
      });
    }
    async function handOver(w: World): Promise<Task> {
      writeFileSync(
        join(w.home, 'config.json'),
        JSON.stringify({ verify: { commands: ['true'] } }),
      );
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Add login page'} --brief ${'do it'} --acceptance ${'it works'}`;
      await w.capJson`run start ${task.id}`;
      return task;
    }

    test('a stop right after the verifier records PASS still finishes the task', async () => {
      const w = await autoVerify('verify-pass-linger');
      const task = await handOver(w);
      await until('a verifier PASS', async () =>
        (await verdicts(w, task.id)).some((v) => v.stage === 'verifier' && v.result === 'pass'),
      );

      await w.daemon.stop();
      await w.daemon.start();

      await until('the task to be done', async () => (await getTask(w, task.id)).intent === 'done');
      // The PASS it already had counts: no verifier is started again.
      const verifiers = (await runs(w)).filter((r) => r.role === 'verifier');
      expect(verifiers.filter((r) => r.resumedFrom === null)).toHaveLength(1);
      expect(verifiers.filter((r) => r.resumedFrom !== null)).toEqual([]);
      // The worker had handed over: resumed or not, it is not left running on a done task.
      await until('its worker to end', async () =>
        (await runs(w)).every((r) => r.role !== 'worker' || r.endedAt !== null),
      );
      expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
      await stopAll(w);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('a stop while the verifier is still judging verifies again after the restart', async () => {
      const w = await autoVerify('verify-slow');
      const task = await handOver(w);
      await until('a verifier at work', async () =>
        (await runs(w)).some((r) => r.role === 'verifier' && r.state === 'working'),
      );

      await w.daemon.stop();
      await w.daemon.start();

      await until('the task to be done', async () => (await getTask(w, task.id)).intent === 'done');
      const passes = (await verdicts(w, task.id)).filter((v) => v.stage === 'verifier');
      expect(passes).toHaveLength(1);
      expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
      await stopAll(w);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
