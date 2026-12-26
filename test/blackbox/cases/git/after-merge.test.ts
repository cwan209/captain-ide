// "Do it once I have merged this" (real Claude, 12/24): Captain knew the PR, asked to be told of the
// merge and made no task. Such a task waits for the merge, then starts by itself.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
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

/** Two PRs, one on top of the other, and a task that waits for the merge of the upper one. */
async function stacked() {
  const w = await world({
    github: { viewer: 'luke' },
    agents: { worker: 'commit-task', verifier: 'verify-pass' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1', CAPTAIN_SCHEDULER: '1' },
  });
  const make = async (title: string, ...more: string[]) => {
    const args = ['task', 'new', title, '--phase', 'approved', '--brief', 'go'];
    const out = await w.capArgv([...args, '--acceptance', 'ok', '--yes', '--json', ...more]);
    return (JSON.parse(out.stdout) as { data: { task: Task } }).data.task;
  };
  const root = await make('Root', '--pr-per-subtask');
  const [low, up] = [await make('Low', '--parent', root.id), await make('Up', '--parent', root.id)];
  const then = await make('Then');
  await w.capJson`task block ${low.id} ${up.id}`;
  await w.capJson`task block ${up.id} ${then.id} --until-merged`;
  await w.capJson`source add gh-mine --kind github-pr`;
  await w.capJson`run start ${low.id}`;
  for (const t of [low, up])
    await until(`the PR of ${t.title}`, async () => {
      const past = await w.capJson<{ items: { text: string }[] }>`task history ${t.id}`;
      return past.items.some((i) => i.text.includes('opened by Quoll, draft'));
    });
  const git = (...args: string[]) =>
    execFileSync('git', ['-C', w.remote, ...args], { encoding: 'utf8' }).trim();
  return { w, low, up, then, git };
}

describe.skipIf(!realDaemonAvailable())('work after a merge', { timeout: 120_000 }, () => {
  test('starts by itself once the PR is merged, not when the first task is done', async () => {
    const { w, then, look } = await waiting();
    await look('MERGED');
    await until('the second to be done', async () => (await node(w, then.id)).intent === 'done');
  });

  // Exploratory test 12/26: the merge was seen under the new name only, and the task had two PRs.
  test('starts once the PR is merged in a repository that was renamed meanwhile', async () => {
    const { w, first, then } = await waiting();
    const look = async (state: 'OPEN' | 'MERGED') => {
      const pr = { repo: 'acme/app', number: 1, headRef: branchOf(first), headSha: 'a1', state };
      w.github?.set([pr], { renamed: 'acme/new-app' });
      await w.capJson`source poll gh-mine`;
      const prs = await w.capJson<{
        items: { url: string; status: { state: string } | null }[];
      }>`task prs ${first.id}`;
      const shown = prs.items.map((p) => [p.url, p.status?.state]);
      expect(shown).toEqual([['https://github.com/acme/new-app/pull/1', state]]);
    };
    await look('OPEN');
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

  test('does not start when the PR is closed, and Quoll hears why', async () => {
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

  // The person had pushed the first task's commit to a PR of their own, so it got none (12/26): the
  // second then waited for good, and nobody was told.
  test('starts once the PR of the person that has the work is merged', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-once', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '0', CAPTAIN_AUTO_PR: '1', CAPTAIN_SCHEDULER: '1' },
    });
    await w.capJson`source add gh-mine --kind github-pr`;
    const make = async (title: string) =>
      (
        await w.capJson<{
          task: Task;
        }>`task new ${title} --phase approved --brief hi --acceptance ok --yes`
      ).task;
    const [first, then] = [await make('Login'), await make('Logout')];
    await w.capJson`task block ${first.id} ${then.id} --until-merged`;
    await w.capJson`run start ${first.id}`;
    const intent = async () => (await node(w, first.id)).intent;
    await until('the work', async () => (await intent()) === 'verify');
    const tip = ['-C', w.repo, 'rev-parse', branchOf(first)];
    const headSha = execFileSync('git', tip, { encoding: 'utf8' }).trim();
    execFileSync('git', ['-C', w.repo, 'push', '-q', 'origin', `${headSha}:refs/heads/fix-key`]);
    const look = async (state: 'OPEN' | 'MERGED') => {
      w.github?.set([{ repo: 'acme/app', number: 6, headRef: 'fix-key', headSha, state }]);
      await w.capJson`source poll gh-mine`;
    };
    await look('OPEN');
    await w.capJson`task verify ${first.id}`;
    await until('the first to be done', async () => (await intent()) === 'done');
    await new Promise((r) => setTimeout(r, 2000));
    expect((await node(w, then.id)).currentRunId).toBeNull();
    execFileSync('git', ['-C', w.remote, 'update-ref', 'refs/heads/main', headSha]);
    await look('MERGED');
    await until('the second to start', async () => (await node(w, then.id)).currentRunId !== null);
  });

  // Exploratory test 12/26: it got a second PR, or none, and the next one never started.
  test.each(['with a merge', 'squashed'])(
    'starts when the person merged the work %s while it was still being checked',
    async (way) => {
      const w = await world({
        github: { viewer: 'luke' },
        agents: { worker: 'commit-once', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_VERIFY: '0', CAPTAIN_AUTO_PR: '1', CAPTAIN_SCHEDULER: '1' },
      });
      await w.capJson`source add gh-mine --kind github-pr`;
      const make = async (title: string) =>
        (
          await w.capJson<{
            task: Task;
          }>`task new ${title} --phase approved --brief hi --acceptance ok --yes`
        ).task;
      const [first, then] = [await make('Login'), await make('Logout')];
      await w.capJson`task block ${first.id} ${then.id} --until-merged`;
      await w.capJson`run start ${first.id}`;
      await until('the work', async () => (await node(w, first.id)).intent === 'verify');
      const who = ['-c', 'user.name=me', '-c', 'user.email=me@example.com'];
      const git = (...args: string[]) =>
        execFileSync('git', ['-C', w.repo, ...who, ...args], { encoding: 'utf8' }).trim();
      const headSha = git('rev-parse', branchOf(first));
      const merged =
        way === 'squashed'
          ? git('commit-tree', `${headSha}^{tree}`, '-p', 'main', '-m', 'Say hi (#6)')
          : headSha;
      git('push', '-q', 'origin', `${headSha}:refs/heads/fix-key`, `${merged}:refs/heads/main`);
      const pr = { repo: 'acme/app', number: 6, headRef: 'fix-key', headSha };
      w.github?.set([{ ...pr, state: 'MERGED' }]);
      await w.capJson`task verify ${first.id}`;
      await until('the second to start', async () => {
        await w.capJson`source poll gh-mine`;
        return (await node(w, then.id)).currentRunId !== null;
      });
      git('merge-base', '--is-ancestor', merged, branchOf(then));
      const calls = w.github?.calls() ?? [];
      expect(calls.filter((a) => a[1] === 'create' && a.includes(branchOf(first)))).toEqual([]);
    },
  );

  // Taken up again after its merge, the first is done with only the old, merged PR on record until
  // the next one is there: the second was let go at once, without the new work (12/24).
  test('waits for the next PR of a task that went on after its merge', async () => {
    const { w, first, then } = await waiting();
    const git = (...args: string[]) =>
      execFileSync('git', ['-C', w.remote, ...args], { encoding: 'utf8' }).trim();
    const headRef = branchOf(first);
    const pr = (number: number, headSha: string) => ({
      repo: 'acme/app',
      number,
      headRef,
      headSha,
      state: 'MERGED' as const,
    });
    const tip = () => git('rev-parse', `refs/heads/${headRef}`);
    const old = tip();
    git('update-ref', 'refs/heads/main', old);
    const trees = execFileSync('git', ['-C', w.repo, 'worktree', 'list'], { encoding: 'utf8' });
    const tree =
      trees
        .split('\n')
        .find((l) => l.includes(`[${headRef}]`))
        ?.split(' ')[0] ?? '';
    const more = ['commit', '-q', '-m', 'one more'];
    const who = ['-c', 'user.name=me', '-c', 'user.email=me@example.com'];
    writeFileSync(join(tree, 'more.txt'), 'more');
    execFileSync('git', ['-C', tree, 'add', 'more.txt']);
    execFileSync('git', ['-C', tree, ...who, ...more]);
    // Opened again, it starts by itself.
    const now = (await w.capJson<{ task: Task }>`task get ${first.id}`).task;
    await w.capJson`task set ${first.id} --intent todo --expect-version ${now.version}`;
    w.github?.set([pr(1, old)]);
    await w.capJson`source poll gh-mine`;
    await until('the first to be done again', async () => {
      return (await node(w, first.id)).intent === 'done';
    });
    const noted = async () =>
      (await w.capJson<{ items: { text: string }[] }>`task history ${first.id}`).items.some((i) =>
        i.text.includes('/pull/2'),
      );
    await until('the second PR', noted);
    await new Promise((r) => setTimeout(r, 2000));
    expect((await node(w, then.id)).currentRunId).toBeNull();
    git('update-ref', 'refs/heads/main', tip());
    w.github?.set([pr(1, old), pr(2, tip())]);
    await w.capJson`source poll gh-mine`;
    await until('the second to start', async () => (await node(w, then.id)).currentRunId !== null);
  });

  // GitHub says "merged", but the work is in the branch of a PR that is still open (random test, 12/24).
  test('waits on when the PR was merged into the one below it, until that is merged too', async () => {
    const { w, low, up, then, git } = await stacked();
    const see = async (below: 'OPEN' | 'MERGED') => {
      const pr = (number: number, t: Task, baseRef: string) => ({
        repo: 'acme/app',
        number,
        headRef: branchOf(t),
        baseRef,
        headSha: git('rev-parse', branchOf(t)),
      });
      w.github?.set([
        { ...pr(1, low, 'main'), state: below },
        { ...pr(2, up, branchOf(low)), state: 'MERGED' },
      ]);
      await w.capJson`source poll gh-mine`;
    };
    await see('OPEN');
    await new Promise((r) => setTimeout(r, 4000));
    expect((await node(w, then.id)).currentRunId).toBeNull();
    await see('MERGED');
    await until('the waiting task to start', async () => {
      const now = await node(w, then.id);
      return now.currentRunId !== null || now.intent === 'done';
    });
  });

  // Merged into the lower branch after that one's own PR was merged: both PRs say "merged", and the
  // work is not on main. The task started without it, before the next PR was there (random test, 12/24).
  // With the network away at that moment it still did, and the news of the merge was lost: no next PR.
  test.each([
    ['', false],
    [', also while origin does not answer', true],
  ])('waits for the next PR when the lower one had been merged before%s', async (_, away) => {
    const { w, low, up, then, git } = await stacked();
    const mine = (...args: string[]) => execFileSync('git', ['-C', w.repo, 'config', ...args]);
    const nowhere = 'url.http://127.0.0.1:1/.insteadOf';
    const heads = [low, up].map((t) => git('rev-parse', branchOf(t)));
    const [lowHead = '', upHead = ''] = heads;
    const land = (head: string, onto: string) => {
      const who = ['-c', 'user.name=me', '-c', 'user.email=me@example.com'];
      const tree = git('rev-parse', `${head}^{tree}`);
      const made = git(...who, 'commit-tree', tree, '-p', onto, '-m', 'merged');
      git('update-ref', `refs/heads/${onto}`, made);
      return made;
    };
    const merged = { repo: 'acme/app', state: 'MERGED' as const };
    const one = { ...merged, number: 1, headRef: branchOf(low), baseRef: 'main', headSha: lowHead };
    const two = { ...merged, number: 2, headRef: branchOf(up), headSha: upHead };
    // The first look is only remembered; what changes after it is news.
    const open = { state: 'OPEN' as const };
    w.github?.set([
      { ...one, ...open },
      { ...two, ...open, baseRef: branchOf(low) },
    ]);
    await w.capJson`source poll gh-mine`;
    const lower = { ...one, mergeSha: land(lowHead, 'main') };
    const upper = { ...two, baseRef: branchOf(low), mergeSha: land(upHead, branchOf(low)) };
    w.github?.set([lower, upper]);
    if (away) mine(nowhere, w.remote);
    await w.capJson`source poll gh-mine`;
    const idle = async () => {
      const now = await node(w, then.id);
      expect([now.intent, now.currentRunId]).toEqual(['todo', null]);
    };
    if (away) {
      await new Promise((r) => setTimeout(r, 5000));
      await idle();
      mine('--unset', nowhere);
    }
    await until('the next PR', async () => {
      await idle();
      const past = await w.capJson<{ items: { text: string }[] }>`task history ${up.id}`;
      return past.items.some((i) => i.text.includes('/pull/3'));
    });
    await new Promise((r) => setTimeout(r, 3000));
    await idle();
    const head = git('rev-parse', branchOf(up));
    const third = { ...two, number: 3, headSha: head, baseRef: 'main' };
    w.github?.set([lower, upper, { ...third, mergeSha: land(head, 'main') }]);
    await w.capJson`source poll gh-mine`;
    await until('the waiting task to start', async () => {
      const last = await node(w, then.id);
      return last.currentRunId !== null || last.intent === 'done';
    });
  });
});
