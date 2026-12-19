// #266 (v2 dogfood): what shipping a finished tree did (pushed, PR opened, nothing to open) was only
// a note in `capi task history`. The task page now says it under the root's title.
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

async function finish(w: World): Promise<Task> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'发布问候'} --phase approved --brief ${'say hi'} --acceptance ${'hi.txt exists'}`;
  await w.capJson<{ run: Run }>`run start ${task.id}`;
  await until('the task to pass verification', async () =>
    Promise.resolve((await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent === 'done'),
  );
  return task;
}

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'task page ship outcome',
  { timeout: 120_000 },
  () => {
    test('a draft PR opened for the finished tree shows under its title', async () => {
      const w = await world({
        github: { viewer: 'luke' },
        agents: { worker: 'commit-task', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
      });
      const task = await finish(w);
      const p = ptyCapi(w, ['panel', 'task', task.id], { cols: 140, rows: 40 });
      await p.waitFor('发布 已开草稿 PR：', 60_000);
      // The PR's URL is on the page whole, so the terminal can open it (audit 12/19: T1 links).
      await p.waitFor((s) => /PR https:\/\/github\.com\/\S+\/pull\/\d+/.test(s));
    });

    test("a node's evidence entries are listed under it", async () => {
      const w = await world({});
      const { task } = await w.capJson<{ task: Task }>`task new ${'带证据的任务'}`;
      await w.capJson`task log ${task.id} --kind evidence --text ${'cargo test 42 passed'}`;
      const p = ptyCapi(w, ['panel', 'task', task.id], { cols: 140, rows: 40 });
      await p.waitFor('证据 cargo test 42 passed');
    });

    test('a local origin: pushed, no PR, said so', async () => {
      const w = await world({
        agents: { worker: 'commit-task', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
      });
      const task = await finish(w);
      const p = ptyCapi(w, ['panel', 'task', task.id], { cols: 140, rows: 40 });
      await p.waitFor('本地仓库，不开 PR', 60_000);
    });
  },
);
