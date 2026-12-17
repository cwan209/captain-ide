// #173: a leader that asks the person something only in its terminal still reaches Needs you; the
// person's answer goes back to the leader, and a plain status turn files nothing.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 20_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const inputs = (w: World, runId: string) => {
  const log = w.agentLog();
  const pids = new Set(
    log.filter((e) => e.t === 'start' && e['runId'] === runId).map((e) => e.pid),
  );
  return log.filter((e) => e.t === 'input' && pids.has(e.pid)).map((e) => String(e['text']));
};

describe.skipIf(!realDaemonAvailable())('leader questions', { timeout: 60_000 }, () => {
  test('a question left in the terminal lands in Needs you, and the answer reaches the leader', async () => {
    const w = await world({ agents: { leader: 'leader-waits' } });
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'发布 greet'}`;
    await w.capJson`task new ${'参数解析'} --parent ${root.id}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${root.id} --role leader`;
    const questions = async () =>
      (await w.capJson<{ items: Ask[] }>`ask list --task-id ${root.id}`).items.filter(
        (a) => a.kind === 'question',
      );
    await until('the question in Needs you', async () => (await questions()).length === 1);
    const [ask] = await questions();
    expect(ask).toMatchObject({ routeTo: 'user', runId: run.id, state: 'open' });
    expect(ask?.body).toContain('需要你确认');

    await w.capJson`ask answer ${ask?.id ?? ''} --text ${'加子任务，go on'}`;
    await until('the leader to hear the answer', async () =>
      Promise.resolve(inputs(w, run.id).some((t) => t.includes('加子任务'))),
    );
    await w.capJson`wait --any ${run.id}:idle --timeout 20s`;
    // The status turn after it files nothing new.
    await new Promise((r) => setTimeout(r, 1_000));
    expect((await questions()).map((a) => a.state)).toEqual(['answered']);
  });
});
