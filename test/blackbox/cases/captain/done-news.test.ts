// Real use 12/23: half of Captain's "done" messages ended on "its checks still run", and when they
// had passed nobody said so. The news waits for the checks, and only then.
import { execFileSync } from 'node:child_process';
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { CaptainMessage, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import type { FakePr } from '../../../fake-gh/state.ts';
import { branchOf, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { node, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

/** A task whose PR is open, in a repository with or without checks. */
async function delivered(checks: boolean, checkoutBehind = false) {
  const w = await world({
    github: { viewer: 'luke' },
    agents: { captain: 'captain', worker: 'commit-task', verifier: 'verify-pass' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
  });
  const gh = w.github;
  if (gh === null) throw new Error('no fake GitHub');
  if (checks) {
    mkdirSync(join(w.repo, '.github/workflows'), { recursive: true });
    writeFileSync(join(w.repo, '.github/workflows/ci.yml'), 'on: push\n');
    const git = (...args: string[]) => execFileSync('git', ['-C', w.repo, ...args]);
    git('add', '.github');
    git('-c', 'user.name=x', '-c', 'user.email=x@example.com', 'commit', '-qm', 'Add CI');
    git('push', '-q', 'origin', 'HEAD:main');
    if (checkoutBehind) git('reset', '-q', '--hard', 'HEAD~1');
  }
  await w.capJson`captain send ${'hello'}`;
  await w.capJson`source add gh-mine --kind github-pr`;
  gh.set([]);
  await w.capJson`source poll gh-mine`;
  const { task } = await w.capJson<{
    task: Task;
  }>`task new Greeting --phase approved --brief hi --acceptance ok`;
  const commit = (ref: string) =>
    execFileSync('git', ['-C', w.repo, 'rev-parse', ref], { encoding: 'utf8' }).trim();
  const look = async (
    checks: string,
    at: 'pushed' | 'before' = 'pushed',
    state: 'OPEN' | 'MERGED' = 'OPEN',
    comments: FakePr['comments'] = [],
  ) => {
    const headRef = branchOf(task);
    const headSha = commit(at === 'pushed' ? headRef : 'main');
    gh.set([{ repo: 'acme/app', number: 1, headRef, headSha, checks, state, comments }]);
    await w.capJson`source poll gh-mine`;
  };
  await w.capJson`run start ${task.id}`;
  await until('the PR', () =>
    Promise.resolve(gh.calls().some((a) => a[0] === 'pr' && a[1] === 'create')),
  );
  await until('the task to be done', async () => (await node(w, task.id)).intent === 'done');
  await look('PENDING');
  const news = async () =>
    (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items
      .filter((m) => m.origin === 'agent' && m.kind === 'user_text')
      .map((m) => m.body)
      .filter((b) => b.includes('"Greeting"') && b.includes('is now done'));
  return { w, look, news };
}

describe.skipIf(!realDaemonAvailable())(
  'the news that a task is done',
  { timeout: 120_000 },
  () => {
    test('comes together with the result of the checks', async () => {
      const { look, news } = await delivered(true);
      expect(await news()).toEqual([]);
      await look('SUCCESS');
      await until('the news', async () => (await news()).length > 0);
      expect((await news())[0]).toContain('The checks of its PR passed: https://github.com/');
    });

    // Real Claude, 12/25: a colleague's three comments were worked in, nobody answered them on GitHub,
    // and the person was not told.
    test('says that comments on the PR have no answer, until there is one', async () => {
      const kim = { id: 1, author: 'kim', association: 'MEMBER', at: '2026-12-25T12:00:00Z' };
      const review = { ...kim, body: 'What about an old cursor?', review: 'COMMENTED' };
      const asked = await delivered(true);
      await asked.look('SUCCESS', 'pushed', 'OPEN', [review]);
      await until('the news', async () => (await asked.news()).length > 0);
      expect((await asked.news())[0]).toContain('1 comment by @kim on https://github.com/');

      const own = { id: 2, author: 'luke', body: 'It gives 422 now.', at: '2026-12-25T13:00:00Z' };
      const answered = await delivered(true);
      await answered.look('SUCCESS', 'pushed', 'OPEN', [review, own]);
      await until('the news', async () => (await answered.news()).length > 0);
      expect((await answered.news())[0]).not.toContain('no answer on GitHub');
    });

    test('does not take the result of an older commit for it', async () => {
      const { look, news } = await delivered(true);
      await look('SUCCESS', 'before');
      // Longer than the news takes to come.
      await new Promise((r) => setTimeout(r, 7000));
      expect(await news()).toEqual([]);
      await look('SUCCESS');
      await until('the news', async () => (await news()).length > 0);
      expect((await news())[0]).toContain('The checks of its PR passed');
    });

    test('waits for the next PR when an older one of the task was merged', async () => {
      const { look, news } = await delivered(true);
      await look('SUCCESS', 'before', 'MERGED');
      await new Promise((r) => setTimeout(r, 7000));
      expect(await news()).toEqual([]);
    });

    test('comes after a while without one, and once more when they have passed', async () => {
      const { w, look, news } = await delivered(true);
      await w.clock.advance('11m');
      await until('the news', async () => (await news()).length === 1);
      expect((await news())[0]).toContain('still run');
      await look('SUCCESS');
      await until('the rest', async () => (await news()).length === 2);
      expect((await news()).some((b) => b.includes('have passed; you told'))).toBe(true);
    });

    test("waits also when the person's checkout has no workflow yet", async () => {
      const { look, news } = await delivered(true, true);
      expect(await news()).toEqual([]);
      await look('SUCCESS');
      await until('the news', async () => (await news()).length > 0);
      expect((await news())[0]).toContain('The checks of its PR passed');
    });

    test('does not wait in a repository without checks', async () => {
      const { news } = await delivered(false);
      await until('the news', async () => (await news()).length === 1);
      expect((await news())[0]).not.toContain('checks');
    });
  },
);
