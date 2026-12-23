// #105 (Luke 12/17: "open it automatically"): a top-level task whose tree passed verification is
// pushed to origin as captain/<task> and opened as a draft PR; its Links show the PR.
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const notes = async (w: World, id: string) =>
  (await w.capJson<{ items: { text: string }[] }>`task history ${id}`).items.map((i) => i.text);

async function finish(w: World): Promise<Task> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'Add greeting'} --phase approved --brief ${'say hi'} --acceptance ${'hi.txt exists'}`;
  await w.capJson<{ run: Run }>`run start ${task.id}`;
  await until('the task to pass verification', async () =>
    Promise.resolve((await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent === 'done'),
  );
  return task;
}

describe.skipIf(!realDaemonAvailable())('finished tree → draft PR', { timeout: 120_000 }, () => {
  test('pushes the branch and opens one draft PR, shown on the task', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
    });
    const task = await finish(w);
    const branch = `captain/${task.id}`;
    await until('the PR to be noted', async () =>
      (await notes(w, task.id)).some((t) => t.includes('opened by Captain, draft')),
    );
    const remote = execFileSync('git', ['ls-remote', '--heads', w.remote, branch], {
      encoding: 'utf8',
    });
    expect(remote).toContain(branch);
    const creates = (w.github?.calls() ?? []).filter((a) => a[0] === 'pr' && a[1] === 'create');
    expect(creates).toHaveLength(1);
    expect(creates[0]).toEqual(
      expect.arrayContaining(['--draft', '--head', branch, '--base', 'main']),
    );
    // The PR says what the commit says, not what the task told the worker (real use, 12/23).
    expect(creates[0]).toContain(`work on ${task.id}`);
    expect(creates[0]).not.toContain('Add greeting');
    expect(creates[0]?.at(-2)).toMatch(/^## What changed\n/);
  });

  // Exploratory MR4 (12/23): Captain's own git runs no hooks, on purpose, and nobody was told.
  test.skipIf(IMPL !== 'rust')('says once that the pre-push hook did not run', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
    });
    const ran = join(w.home, 'hook-ran');
    const hooks = join(w.repo, '.git', 'hooks');
    mkdirSync(hooks, { recursive: true });
    writeFileSync(join(hooks, 'pre-push'), `#!/bin/sh\ntouch '${ran}'\n`, { mode: 0o755 });
    const task = await finish(w);
    await until('the PR to be noted', async () =>
      (await notes(w, task.id)).some((t) => t.includes('opened by Captain, draft')),
    );
    expect(existsSync(ran)).toBe(false);
    const said = (await notes(w, task.id)).filter((t) => t.includes('pre-push hook did not run'));
    expect(said).toHaveLength(1);
    const create = (w.github?.calls() ?? []).find((a) => a[0] === 'pr' && a[1] === 'create');
    expect(create?.join('\n')).toContain("without the repository's `pre-push` hook");
    expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
  });

  test('an origin on this disk that gh cannot open a PR for: pushed and noted, nobody asked', async () => {
    // No fake gh: whichever gh is on PATH (or none) cannot open a PR for a bare repo on disk.
    const w = await world({
      agents: { worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
    });
    const task = await finish(w);
    await until('the push to be noted', async () =>
      (await notes(w, task.id)).some((t) => t.includes('a local repository: no PR to open')),
    );
    const asks = (await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`).items;
    expect(asks.filter((a) => a.body.includes('could not open a PR'))).toEqual([]);
  });

  test('a failed push asks the person instead', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
    });
    execFileSync('git', ['remote', 'set-url', 'origin', '/nonexistent/remote.git'], {
      cwd: w.repo,
    });
    const task = await finish(w);
    await until('the person to be asked', async () => {
      const asks = (await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`).items;
      return asks.some((a) => a.body.includes('Could not push'));
    });
    expect((w.github?.calls() ?? []).some((a) => a[1] === 'create')).toBe(false);
  });
});
