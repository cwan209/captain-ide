// "Do it once I have merged this" (real Claude, 12/24): Captain knew the PR, asked to be told of the
// merge and made no task. Such a task waits for the merge, then starts by itself.
import type { CaptainMessage, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { branchOf, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { node, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

/** A finished task with an open PR, and an approved one that waits for its merge. */
async function waiting() {
  const w = await world({
    github: { viewer: 'luke' },
    agents: { captain: 'captain', worker: 'commit-task', verifier: 'verify-pass' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1', CAPTAIN_SCHEDULER: '1' },
  });
  const gh = w.github;
  if (gh === null) throw new Error('no fake GitHub');
  await w.capJson`captain send ${'hello'}`;
  await w.capJson`source add gh-mine --kind github-pr`;
  gh.set([]);
  await w.capJson`source poll gh-mine`;
  const make = async (title: string) =>
    (
      await w.capJson<{
        task: Task;
      }>`task new ${title} --phase approved --brief hi --acceptance ok --yes`
    ).task;
  const first = await make('Login');
  const then = await make('Logout');
  const { dep } = await w.capJson<{
    dep: { untilMerged?: boolean };
  }>`task block ${first.id} ${then.id} --until-merged`;
  expect(dep.untilMerged).toBe(true);
  await w.capJson`run start ${first.id}`;
  await until('the PR', () =>
    Promise.resolve(gh.calls().some((a) => a[0] === 'pr' && a[1] === 'create')),
  );
  await until('the first to be done', async () => (await node(w, first.id)).intent === 'done');
  const look = async (state: 'OPEN' | 'MERGED' | 'CLOSED') => {
    gh.set([{ repo: 'acme/app', number: 1, headRef: branchOf(first), headSha: 'a1', state }]);
    await w.capJson`source poll gh-mine`;
  };
  await look('OPEN');
  // Longer than the scheduler takes to start what is ready.
  await new Promise((r) => setTimeout(r, 2000));
  expect((await node(w, then.id)).currentRunId).toBeNull();
  return { w, first, then, look };
}

describe.skipIf(!realDaemonAvailable())('work after a merge', { timeout: 120_000 }, () => {
  test('starts by itself once the PR is merged, not when the first task is done', async () => {
    const { w, then, look } = await waiting();
    await look('MERGED');
    await until('the second to be done', async () => (await node(w, then.id)).intent === 'done');
  });

  test('still waits after a restart, and starts then', async () => {
    const { w, then, look } = await waiting();
    await w.daemon.stop();
    await w.daemon.start();
    await new Promise((r) => setTimeout(r, 2000));
    expect((await node(w, then.id)).currentRunId).toBeNull();
    await look('MERGED');
    await until('the second to start', async () => (await node(w, then.id)).currentRunId !== null);
  });

  test('does not start when the PR is closed, and Captain hears why', async () => {
    const { w, then, look } = await waiting();
    await look('CLOSED');
    const told = async () =>
      (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items.filter(
        (m) =>
          m.origin === 'agent' &&
          m.kind === 'user_text' &&
          m.body.includes('its PR was closed without a merge'),
      );
    await until('the news', async () => (await told()).length > 0);
    await look('CLOSED');
    await new Promise((r) => setTimeout(r, 2000));
    expect(await told()).toHaveLength(1);
    expect((await node(w, then.id)).currentRunId).toBeNull();
  });
});
