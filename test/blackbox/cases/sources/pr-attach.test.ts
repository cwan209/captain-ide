// #105: a PR attaches to its task by its head branch (captain/<task>) or because the task's agent
// opened it, and not because the agent mentioned it; then the task's agents hear about it, the person's global "my PRs" ask does not
// duplicate it, merged moves the task to verify, and news for an ended run resumes it.
import type { Ask, ResultOf, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const FAST = { CAPTAIN_COALESCE_S: '0.2', CAPTAIN_WAKE_MIN_INTERVAL_S: '0.2' };

async function until(what: string, fn: () => Promise<boolean>, ms = 20_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const notes = async (w: World, id: string) =>
  (await w.capJson<{ items: { text: string }[] }>`task history ${id}`).items.map((i) => i.text);
/** The one PR of a task as its page shows it. */
const taskPr = async (w: World, id: string) => {
  const { items } = await w.capJson<ResultOf<'task.prs'>>`task prs ${id}`;
  expect(items).toHaveLength(1);
  return items[0];
};
const openAsks = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.filter(
    (a) => a.kind === 'event',
  );
/** What a run's agent process was told (log entries carry the pid; its start entry the run). */
const inputs = (w: World, runId: string) => {
  const log = w.agentLog();
  const pids = new Set(
    log.filter((e) => e.t === 'start' && e['runId'] === runId).map((e) => e.pid),
  );
  return log.filter((e) => e.t === 'input' && pids.has(e.pid)).map((e) => String(e['text']));
};

describe.skipIf(!realDaemonAvailable())('PR auto-attach', { timeout: 90_000 }, () => {
  test('by branch: subscribed, handled by the task, merged → verify; global ask not doubled', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      env: { ...FAST, CAPTAIN_AUTO_VERIFY: '1' },
      agents: { worker: 'idle', verifier: 'verify-pass' },
    });
    const gh = w.github;
    if (gh === null) throw new Error('no fake GitHub');
    await w.capJson`source add gh-mine --kind github-pr`;
    await w.cap`watch add --source gh-mine --match ${{ kind: { in: ['pr.ci_failed'] } }} --actions ${[{ do: 'ask_user' }]}`;
    gh.set([]);
    await w.capJson`source poll gh-mine`;

    const { task } = await w.capJson<{ task: Task }>`task new ${'Feature'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const pr = { repo: 'acme/app', number: 7, headRef: `captain/${task.id}`, checks: 'PENDING' };
    gh.set([pr]);
    await w.capJson`source poll gh-mine`;
    await until('the PR to attach', async () =>
      (await notes(w, task.id)).some((t) => t.includes('acme/app/pull/7')),
    );
    const watches = await w.capJson<{
      items: { taskId: string | null }[];
    }>`watch list --task-id ${task.id}`;
    expect(watches.items).toHaveLength(1);

    gh.set([{ ...pr, checks: 'FAILURE' }]);
    await w.capJson`source poll gh-mine`;
    await until('the worker to hear CI failed', async () =>
      Promise.resolve(inputs(w, run.id).some((t) => t.includes('CI failed'))),
    );
    const failing = await taskPr(w, task.id);
    expect(failing?.status?.checks).toBe('FAILURE');
    expect(failing?.doing).toMatchObject({ about: 'ci', runId: run.id });
    expect(['told', 'working']).toContain(failing?.doing.state);
    // The task handles it; the person's global "my PRs" subscription stays quiet about it.
    expect((await openAsks(w)).filter((a) => a.body.includes('CI failed'))).toEqual([]);

    gh.set([{ ...pr, checks: 'SUCCESS', state: 'MERGED' }]);
    await w.capJson`source poll gh-mine`;
    // Merged → verify, and a verifier checks it like any hand-over (12/17: none started).
    await until('the merged task to be verified and done', async () =>
      Promise.resolve(
        (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent === 'done',
      ),
    );
    // GitHub no longer lists it among the open ones; the task still says it merged.
    gh.set([]);
    await w.capJson`source poll gh-mine`;
    await w.capJson`source poll gh-mine`;
    expect((await taskPr(w, task.id))?.status?.state).toBe('MERGED');
    const report = await checkInvariants(w);
    expect(report.violations).toEqual([]);
  });

  test('a PR first seen already in trouble attaches before its news is matched', async () => {
    const w = await world({ github: { viewer: 'luke' }, env: FAST, agents: { worker: 'idle' } });
    const gh = w.github;
    if (gh === null) throw new Error('no fake GitHub');
    await w.capJson`source add gh-mine --kind github-pr`;
    await w.cap`watch add --source gh-mine --match ${{ kind: { in: ['pr.conflict', 'pr.ci_failed'] } }} --actions ${[{ do: 'ask_user' }]}`;
    gh.set([]);
    await w.capJson`source poll gh-mine`;
    const { task } = await w.capJson<{ task: Task }>`task new ${'Feature'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:working,idle --timeout 30s`;
    gh.set([
      {
        repo: 'acme/app',
        number: 8,
        headRef: `captain/${task.id}`,
        checks: 'FAILURE',
        mergeable: 'CONFLICTING',
      },
    ]);
    await w.capJson`source poll gh-mine`;
    await until('the worker to hear about it', async () =>
      Promise.resolve(inputs(w, run.id).some((t) => /CI failed|conflict/i.test(t))),
    );
    expect(await openAsks(w)).toEqual([]);
  });

  test('opened by the agent; news for an ended run resumes its session', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      env: FAST,
      agents: { worker: 'opens-pr' },
    });
    const gh = w.github;
    if (gh === null) throw new Error('no fake GitHub');
    await w.capJson`source add gh-mine --kind github-pr`;
    const pr = { repo: 'acme/app', number: 9, checks: 'PENDING' };
    gh.set([pr]);
    await w.capJson`source poll gh-mine`;

    const { task } = await w.capJson<{ task: Task }>`task new ${'Other feature'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await until('the PR to attach', async () =>
      (await notes(w, task.id)).some((t) => t.includes('opened by its agent')),
    );
    await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
    await w.cap`run stop ${run.id} --yes`;
    await w.capJson`wait --any ${run.id}:exited,killed --timeout 30s`;

    gh.set([{ ...pr, checks: 'FAILURE' }]);
    await w.capJson`source poll gh-mine`;
    await until('a resumed run to get the news', async () => {
      const runs = (await w.capJson<{ items: Run[] }>`run list --task-id ${task.id}`).items;
      const resumed = runs.find((r) => r.resumedFrom === run.id);
      return resumed !== undefined && inputs(w, resumed.id).some((t) => t.includes('CI failed'));
    });
  });

  test.for(['CLOSED', 'MERGED'] as const)(
    "somebody else's PR the agent mentions leaves its task alone when it is %s",
    async (state) => {
      const w = await world({
        github: { viewer: 'luke' },
        env: FAST,
        agents: { worker: 'names-pr' },
      });
      const gh = w.github;
      if (gh === null) throw new Error('no fake GitHub');
      await w.capJson`source add gh-mine --kind github-pr`;
      const pr = { repo: 'acme/app', number: 9 };
      gh.set([pr]);
      await w.capJson`source poll gh-mine`;
      const { task } = await w.capJson<{ task: Task }>`task new ${'Other feature'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
      const intent = async () => (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent;
      const before = await intent();
      gh.set([{ ...pr, state }]);
      const { changes } = await w.capJson<{ changes: unknown[] }>`source poll gh-mine`;
      expect(changes).toHaveLength(1);
      await new Promise((r) => setTimeout(r, 1000));
      expect(await intent()).toBe(before);
      expect(await openAsks(w)).toEqual([]);
      expect((await notes(w, task.id)).filter((t) => t.includes('PR attached'))).toEqual([]);
    },
  );
});
