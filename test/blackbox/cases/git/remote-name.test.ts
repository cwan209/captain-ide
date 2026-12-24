// Exploratory MR43 (12/23): in a clone whose remote is not called origin, finished work landed on the
// local default branch where the person expected a PR.
import { execFileSync } from 'node:child_process';
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { branchOf, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const git = (cwd: string, ...args: string[]) =>
  execFileSync('git', ['-C', cwd, ...args], { encoding: 'utf8', stdio: 'pipe' }).trim();

const creates = (w: World) =>
  (w.github?.calls() ?? []).filter((a) => a[0] === 'pr' && a[1] === 'create');

async function until(what: string, fn: () => Promise<boolean>): Promise<void> {
  const end = Date.now() + 60_000;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

async function started(remotes: (w: World) => void) {
  const w = await world({
    github: { viewer: 'luke' },
    agents: { worker: 'commit-task', verifier: 'verify-pass' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
  });
  remotes(w);
  const main = git(w.repo, 'rev-parse', 'main');
  const { task } = await w.capJson<{
    task: Task;
  }>`task new Greeting --phase approved --brief hi --acceptance ok`;
  await w.capJson`run start ${task.id}`;
  return { w, main, branch: branchOf(task) };
}

describe.skipIf(!realDaemonAvailable())('a remote of another name', { timeout: 120_000 }, () => {
  test('the only one is used: a PR, and main stays where it was', async () => {
    const { w, main, branch } = await started((x) => {
      git(x.repo, 'remote', 'rename', 'origin', 'github');
    });
    await until('the PR', () => Promise.resolve(creates(w).length === 1));
    expect(creates(w)[0]).toEqual(expect.arrayContaining(['--head', branch, '--base', 'main']));
    expect(git(w.remote, 'rev-parse', branch)).toBe(git(w.repo, 'rev-parse', branch));
    expect(git(w.repo, 'rev-parse', 'main')).toBe(main);
    expect(git(w.repo, 'for-each-ref', 'refs/remotes/origin')).toBe('');
  });

  test('one of several: the person is asked, and the answer is used', async () => {
    const { w, main, branch } = await started((x) => {
      git(x.repo, 'remote', 'rename', 'origin', 'mine');
      git(x.repo, 'remote', 'add', 'theirs', x.remote);
    });
    const open = async () => (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
    await until('the card', async () => (await open()).length === 1);
    const [card] = await open();
    expect(card?.body).toContain('several remotes (mine, theirs)');
    expect(card?.body).toContain('config remote.pushDefault <name>');
    expect(creates(w)).toHaveLength(0);
    expect(git(w.repo, 'rev-parse', 'main')).toBe(main);

    git(w.repo, 'config', 'remote.pushDefault', 'mine');
    await w.capJson`ask answer ${card?.id ?? ''} --text ${card?.options?.[0] ?? ''}`;
    await until('the PR', () => Promise.resolve(creates(w).length === 1));
    expect(git(w.remote, 'rev-parse', branch)).toBe(git(w.repo, 'rev-parse', branch));
    expect(git(w.repo, 'for-each-ref', 'refs/remotes/theirs')).toBe('');
  });
});
