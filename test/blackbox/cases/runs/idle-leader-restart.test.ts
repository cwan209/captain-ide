// A daemon restart resumes a leader as a new run. The answer to a question it asked before was sent
// to the old, ended run and reached nobody: the leader waited for it for good.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const leaders = async (w: World): Promise<Run[]> =>
  (await w.capJson<{ items: Run[] }>`run list --limit 100`).items.filter(
    (r) => r.role === 'leader',
  );
const carriedOn = async (w: World, from: string): Promise<Run | undefined> =>
  (await leaders(w)).find((r) => r.resumedFrom === from);
const inputs = (w: World, text: string): number =>
  w.agentLog().filter((e) => e.t === 'input' && String(e['text']).includes(text)).length;

/** A tree whose leader has had its first turn and is idle, and its one subtask. */
async function ledTree(w: World, title: string): Promise<{ child: Task; leader: string }> {
  const { task: root } = await w.capJson<{ task: Task }>`task new ${title} --phase draft`;
  const { task: child } = await w.capJson<{
    task: Task;
  }>`task new ${`${title} part`} --parent ${root.id} --brief ${'b'} --acceptance ${'a'}`;
  await w.capJson`plan approve ${root.id} --expect-version 0`;
  let leader = '';
  await until('a leader', async () => {
    const { task } = await w.capJson<{
      task: Task & { leaderRunId: string | null };
    }>`task get ${root.id}`;
    leader = task.leaderRunId ?? '';
    return leader !== '';
  });
  await w.capJson`wait --any ${leader}:idle --timeout 30s`;
  return { child, leader };
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'leaders across a daemon restart',
  { timeout: 120_000 },
  () => {
    test("the answer to a leader's question reaches the run that carries it on", async () => {
      const w = await world({
        agents: { leader: 'leader-asks-first', worker: 'busy-long' },
        env: { CAPTAIN_SCHEDULER: '1' },
      });
      const { leader } = await ledTree(w, 'Cache');
      const ask = (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.find(
        (a) => a.runId === leader,
      );
      expect(ask).toBeDefined();
      await w.daemon.stop();
      await w.daemon.start();
      const next = await carriedOn(w, leader);
      await w.capJson`wait --any ${next?.id ?? ''}:idle --timeout 30s`;
      await w.capJson`ask answer ${ask?.id ?? ''} --text ${'Go with SQLite'}`;
      await until('the answer', () => Promise.resolve(inputs(w, 'Go with SQLite') === 1));
    });
  },
);
