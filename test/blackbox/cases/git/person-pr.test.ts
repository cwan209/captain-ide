// Luke 12/24: the person merges a task's PR, or marks it ready for review, from Captain. With the
// person's `gh` login, through the daemon, and no agent may.
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const URL = 'https://github.com/acme/app/pull/1';

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const notes = async (w: World, id: string) =>
  (await w.capJson<{ items: { text: string }[] }>`task history ${id}`).items.map((i) => i.text);

const calls = (w: World, verb: string) => (w.github?.calls() ?? []).filter((a) => a[1] === verb);

/** A finished task with Captain's draft PR. */
async function shipped(w: World): Promise<Task> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'Add greeting'} --phase approved --brief hi --acceptance ok`;
  await w.capJson`run start ${task.id}`;
  await until('the PR', async () =>
    (await w.capJson<{ items: { url: string }[] }>`task prs ${task.id}`).items.some(
      (p) => p.url === URL,
    ),
  );
  return task;
}

describe.skipIf(!realDaemonAvailable())('the person and a PR', { timeout: 120_000 }, () => {
  test('ready for review, then merged the way the repository merges', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
    });
    const task = await shipped(w);

    // Nothing is merged without --yes, nor what GitHub refuses, nor what the person did not see.
    const unasked = await w.cap`task merge-pr ${task.id} ${URL}`;
    expect(unasked.code).not.toBe(0);
    expect(calls(w, 'merge')).toEqual([]);
    const draft = await w.cap`task merge-pr ${task.id} ${URL} --yes`;
    expect(draft.stderr + draft.stdout).toContain('GitHub refused');
    expect(draft.stderr + draft.stdout).toContain('still a draft');

    await w.capJson`task ready-pr ${task.id} ${URL}`;
    expect(calls(w, 'ready')).toEqual([['pr', 'ready', URL]]);
    const moved = await w.cap`task merge-pr ${task.id} ${URL} --head-sha 0123abc --yes`;
    expect(moved.stderr + moved.stdout).toContain('Head branch was modified');

    const done = await w.capJson<{
      merged: boolean;
      how: string;
    }>`task merge-pr ${task.id} ${URL} --yes`;
    expect(done).toMatchObject({ merged: true, how: 'squash' });
    expect(calls(w, 'merge').at(-1)).toEqual(['pr', 'merge', URL, '--squash']);
    const said = await notes(w, task.id);
    expect(said.some((t) => t.includes('Marked ready for review by the person'))).toBe(true);
    expect(said.some((t) => t.includes('Merged by the person in Captain'))).toBe(true);
  });

  test("only the task's own PRs", async () => {
    const w = await world({ github: { viewer: 'luke' }, agents: {} });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Other'} --phase approved`;
    const r = await w.cap`task merge-pr ${task.id} ${URL} --yes`;
    expect(r.code).not.toBe(0);
    expect(r.stderr + r.stdout).toContain('is not a PR of this task');
    expect(w.github?.calls() ?? []).toEqual([]);
  });
});
