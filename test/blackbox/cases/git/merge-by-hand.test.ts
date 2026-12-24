// Exploratory MR53 (12/23, real Claude): the person was resolving a merge by hand in the tree's
// worktree while its last subtask finished. Two cards told of it, and the second did not name the
// unfinished merge: it proposed to reopen the subtask, which could not help.
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { branchIn, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { node, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

// Every worker changes it too.
const FILE = 'shared.txt';

/** A tree whose last subtask finished while a merge someone resolved by hand waits for its commit. */
async function halfWay() {
  const w = await world({
    agents: { worker: 'commit-shared', verifier: 'verify-pass', leader: 'idle' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_SCHEDULER: '0' },
  });
  const make = async (title: string, ...more: string[]) => {
    const args = ['--phase', 'approved', '--brief', 'b', '--acceptance', 'a', ...more];
    const { envelope } = await w.capArgv(['task', 'new', title, ...args, '--json']);
    return (envelope as { data: { task: Task } }).data.task.id;
  };
  const root = await make('Tree', '--repo', w.repo);
  const first = await make('First', '--parent', root);
  const last = await make('Last', '--parent', root);
  const finish = async (id: string) => {
    await w.capJson`run start ${id}`;
    await until('it to be done', async () => (await node(w, id)).intent === 'done', 60_000);
  };
  const cwd = `${w.home}/worktrees/${root}`;
  const git = (...args: string[]) =>
    execFileSync('git', ['-c', 'user.name=t', '-c', 'user.email=t@example.com', ...args], {
      cwd,
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'ignore'],
    });
  const commit = (text: string) => {
    writeFileSync(`${cwd}/${FILE}`, text);
    git('add', FILE);
    git('commit', '-qm', text);
  };
  await finish(first);
  await until('the first merge', () =>
    Promise.resolve(git('branch', '--merged', 'HEAD').includes(branchIn(w.repo, first))),
  );
  git('checkout', '-qb', 'other');
  commit('theirs');
  git('checkout', '-q', branchIn(w.repo, root));
  commit('ours');
  expect(() => git('merge', 'other')).toThrow();
  writeFileSync(`${cwd}/${FILE}`, 'both');
  git('add', FILE);
  await finish(last);
  const cards = async () =>
    (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.filter(
      (a) => a.taskId === root,
    );
  await until('the card', async () => (await cards()).length > 0);
  return { w, root, last, cwd, git, cards };
}

describe.skipIf(!realDaemonAvailable())(
  'a merge someone resolves by hand in a tree',
  { timeout: 180_000 },
  () => {
    test('is told on one card, and stays as it is', async () => {
      const { w, root, cwd, git, cards } = await halfWay();
      await w.capJson`task verify ${root}`;
      const open = await cards();
      expect(open.map((a) => a.reason)).toEqual(['merge_failed']);
      expect(open[0]?.body).toContain('which drops what you solved so far');
      expect(readFileSync(`${cwd}/${FILE}`, 'utf8')).toBe('both');
      expect(git('rev-parse', '-q', '--verify', 'MERGE_HEAD')).not.toBe('');
    });

    test('once it is finished, its card closes though the next merge conflicts', async () => {
      const { w, root, last, git, cards } = await halfWay();
      git('commit', '-q', '--no-edit');
      await w.capJson`task verify ${root}`;
      expect(git('branch', '--merged', 'HEAD')).not.toContain(last);
      expect((await cards()).filter((a) => a.reason === 'merge_failed')).toEqual([]);
    });
  },
);
