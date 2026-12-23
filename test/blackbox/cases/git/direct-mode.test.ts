// Exploratory 12/23: with `git.integration: "direct"`, a finished subtask stayed on a local branch
// nobody pushed: the whole tree showed done, without a PR, a card or a note. Changing the setting
// halfway left out only the later subtasks, and the PR's text listed them all the same.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const task = async (w: World, id: string) => (await w.capJson<{ task: Task }>`task get ${id}`).task;

/** Runs two subtasks to done, then the whole; `between` happens after the first one. */
async function delivered(w: World, between: () => void): Promise<{ root: Task; subs: Task[] }> {
  const { task: root } = await w.capJson<{
    task: Task;
  }>`task new Root --phase approved --brief go --acceptance ok`;
  const subs: Task[] = [];
  for (const title of ['A', 'B']) {
    const { task: sub } = await w.capJson<{
      task: Task;
    }>`task new ${title} --parent ${root.id} --phase approved --brief go --acceptance ok`;
    subs.push(sub);
    await w.cap`run start ${sub.id}`;
    await until(`${title} to be done`, async () => (await task(w, sub.id)).intent === 'done');
    between();
  }
  if ((await task(w, root.id)).intent !== 'done') await w.cap`task verify ${root.id}`;
  await until('the whole to be done', async () => (await task(w, root.id)).intent === 'done');
  return { root, subs };
}

const heads = (w: World) =>
  (w.github?.calls() ?? [])
    .filter((x) => x[0] === 'pr' && x[1] === 'create')
    .map((x) => x[x.indexOf('--head') + 1] ?? '')
    .sort();

const start = () =>
  world({
    github: { viewer: 'luke' },
    agents: { worker: 'commit-task', verifier: 'verify-pass' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
  });

const set = (w: World, integration: string) => {
  writeFileSync(join(w.home, 'config.json'), JSON.stringify({ git: { integration } }));
};

describe.skipIf(!realDaemonAvailable())('git.integration direct', { timeout: 180_000 }, () => {
  test('every subtask gets a PR of its own', async () => {
    const w = await start();
    set(w, 'direct');
    const { subs } = await delivered(w, () => undefined);
    const own = subs.map((t) => `captain/${t.id}`).sort();
    await until('both PRs', () => Promise.resolve(heads(w).length >= 2));
    expect(heads(w)).toEqual(own);
  });

  test('chosen halfway, it leaves the running tree whole', async () => {
    const w = await start();
    const { root, subs } = await delivered(w, () => {
      set(w, 'direct');
    });
    await until('the PR', () => Promise.resolve(heads(w).length >= 1));
    expect(heads(w)).toEqual([`captain/${root.id}`]);
    const files = execFileSync(
      'git',
      ['-C', w.remote, 'ls-tree', '--name-only', `captain/${root.id}`],
      { encoding: 'utf8' },
    );
    for (const t of subs) expect(files).toContain(`${t.id}.txt`);
  });
});
