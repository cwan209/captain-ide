// #105 / §14.4 auto-escalation: when the run told about a PR event shows no sign of work (no commit,
// nothing it wrote on the task) within CAPTAIN_ESCALATE_S, the nearest leader takes it over;
// without a leader the person is asked.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const FAST = {
  CAPTAIN_COALESCE_S: '0.2',
  CAPTAIN_WAKE_MIN_INTERVAL_S: '0.2',
  CAPTAIN_ESCALATE_S: '1',
};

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

async function failCi(w: World, taskId: string, n: number): Promise<void> {
  const gh = w.github;
  if (gh === null) throw new Error('no fake GitHub');
  await w.capJson`source add gh-mine --kind github-pr`;
  gh.set([]);
  await w.capJson`source poll gh-mine`; // baseline: the PR below is new, so it attaches
  const pr = { repo: 'acme/app', number: n, headRef: `captain/${taskId}`, checks: 'PENDING' };
  gh.set([pr]);
  await w.capJson`source poll gh-mine`;
  gh.set([{ ...pr, checks: 'FAILURE' }]);
  await w.capJson`source poll gh-mine`;
}

describe.skipIf(!realDaemonAvailable())('PR event escalation', { timeout: 90_000 }, () => {
  test('a silent worker hands the event to its leader', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      env: FAST,
      agents: { leader: 'idle', worker: 'idle' },
    });
    const { task: parent } = await w.capJson<{ task: Task }>`task new ${'Ship search'}`;
    const { task: child } = await w.capJson<{
      task: Task;
    }>`task new ${'Search API'} --parent ${parent.id}`;
    const { run: leader } = await w.capJson<{ run: Run }>`run start ${parent.id} --role leader`;
    const { run: worker } = await w.capJson<{ run: Run }>`run start ${child.id}`;
    await w.capJson`wait --any ${worker.id}:working,idle --timeout 30s`;

    await failCi(w, child.id, 11);
    await until('the worker to hear CI failed', async () =>
      Promise.resolve(inputs(w, worker.id).some((t) => t.includes('CI failed'))),
    );
    await until('the leader to take it over', async () =>
      Promise.resolve(inputs(w, leader.id).some((t) => t.includes('you are handling it now'))),
    );
    // The handover names the task, so the leader can tell it is in its subtree.
    expect(inputs(w, leader.id).find((t) => t.includes('you are handling it now'))).toContain(
      'Search API',
    );
  });

  test('a worker that asked for help is handling it: no escalation', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      env: FAST,
      agents: { worker: 'asks-on-news' },
    });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Feature'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
    await failCi(w, task.id, 13);
    await until('the worker to ask', async () => {
      const asks = (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
      return asks.some((a) => a.body.includes('may I fetch main'));
    });
    // Well past CAPTAIN_ESCALATE_S.
    await new Promise((r) => setTimeout(r, 3_000));
    const asks = (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
    expect(asks.filter((a) => a.body.includes('no leader can take it over'))).toEqual([]);
  });

  test('a worker whose only fix is a merge commit is handling it: no escalation', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      env: FAST,
      agents: { leader: 'idle', worker: 'merges-on-news' },
    });
    const { task: parent } = await w.capJson<{ task: Task }>`task new ${'Ship search'}`;
    const { task: child } = await w.capJson<{
      task: Task;
    }>`task new ${'Search API'} --parent ${parent.id}`;
    const { run: leader } = await w.capJson<{ run: Run }>`run start ${parent.id} --role leader`;
    const { run: worker } = await w.capJson<{ run: Run }>`run start ${child.id}`;
    await w.capJson`wait --any ${worker.id}:idle --timeout 30s`;
    await failCi(w, child.id, 14);
    await until('the worker to hear CI failed', async () =>
      Promise.resolve(inputs(w, worker.id).some((t) => t.includes('CI failed'))),
    );
    // Well past CAPTAIN_ESCALATE_S.
    await new Promise((r) => setTimeout(r, 3_000));
    expect(inputs(w, leader.id).some((t) => t.includes('you are handling it now'))).toBe(false);
  });

  test('without a leader the person is asked', async () => {
    const w = await world({ github: { viewer: 'luke' }, env: FAST, agents: { worker: 'idle' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Feature'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:working,idle --timeout 30s`;

    await failCi(w, task.id, 12);
    await until('the person to be asked', async () => {
      const asks = (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
      return asks.some((a) => a.body.includes('no leader can take it over'));
    });
    expect(inputs(w, run.id).some((t) => t.includes('CI failed'))).toBe(true);

    // Merged: the escalation retires with the PR's other asks.
    w.github?.set([
      {
        repo: 'acme/app',
        number: 12,
        headRef: `captain/${task.id}`,
        checks: 'SUCCESS',
        state: 'MERGED',
      },
    ]);
    await w.capJson`source poll gh-mine`;
    await until('the escalation to retire', async () => {
      const asks = (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
      return !asks.some((a) => a.body.includes('no leader can take it over'));
    });
  });

  test('told before a daemon restart and silent after it: the person is asked', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      env: { ...FAST, CAPTAIN_ESCALATE_S: '6' },
      agents: { worker: 'answers-each' },
    });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Feature'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:working,idle --timeout 30s`;
    await failCi(w, task.id, 15);
    await until('the worker to hear CI failed', async () =>
      Promise.resolve(inputs(w, run.id).some((t) => t.includes('CI failed'))),
    );
    await w.daemon.stop();
    await w.daemon.start();
    const escalated = async () =>
      (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.filter((a) =>
        a.body.includes('no leader can take it over'),
      );
    expect(await escalated()).toEqual([]);
    await until('the person to be asked', async () => (await escalated()).length === 1);
  });

  test('a deleted task does not keep the others from being escalated', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      env: { ...FAST, CAPTAIN_ESCALATE_S: '5' },
      agents: { worker: 'idle' },
    });
    const gh = w.github;
    if (gh === null) throw new Error('no fake GitHub');
    const start = async (title: string) => {
      const { task } = await w.capJson<{ task: Task }>`task new ${title}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:working,idle --timeout 30s`;
      return { task, run };
    };
    const all = [await start('One'), await start('Two'), await start('Three')];
    await w.capJson`source add gh-mine --kind github-pr`;
    gh.set([]);
    await w.capJson`source poll gh-mine`;
    gh.set(
      all.map(({ task }, i) => ({
        repo: 'acme/app',
        number: 20 + i,
        headRef: `captain/${task.id}`,
        checks: 'FAILURE',
      })),
    );
    await w.capJson`source poll gh-mine`;
    for (const { run } of all) {
      await until('the worker to hear CI failed', async () =>
        Promise.resolve(inputs(w, run.id).some((t) => t.includes('CI failed'))),
      );
    }
    const [gone, ...left] = all;
    if (gone === undefined) throw new Error('no task');
    await w.cap`run stop ${gone.run.id} --yes`;
    await w.capJson`wait --any ${gone.run.id}:exited,killed --timeout 30s`;
    await w.cap`task delete ${gone.task.id} --yes`;
    for (const { task } of left) {
      await until(`${task.title} to be put to the person`, async () => {
        const asks = (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
        return asks.some((a) => a.taskId === task.id && a.body.includes('no leader can take'));
      });
    }
  });

  test("a task watching every PR does not silence the person's own cards", async () => {
    const w = await world({ github: { viewer: 'luke' }, env: FAST, agents: { worker: 'idle' } });
    const gh = w.github;
    if (gh === null) throw new Error('no fake GitHub');
    await w.capJson`source add gh-mine --kind github-pr`;
    const failed = { kind: { in: ['pr.ci_failed'] } };
    await w.cap`watch add --source gh-mine --match ${failed} --actions ${[{ do: 'ask_user' }]}`;
    const { task } = await w.capJson<{ task: Task }>`task new ${'Note CI failures'}`;
    await w.cap`watch add --task-id ${task.id} --match ${failed} --actions ${[{ do: 'notify' }]}`;
    const pr = { repo: 'acme/app', number: 31, checks: 'PENDING' };
    gh.set([pr]);
    await w.capJson`source poll gh-mine`;
    gh.set([{ ...pr, checks: 'FAILURE' }]);
    await w.capJson`source poll gh-mine`;
    await until('the card', async () =>
      (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.some((a) =>
        a.body.includes('PR acme/app#31: CI failed'),
      ),
    );
  });
});
