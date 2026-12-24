// PR news that got lost (exploratory test 12/22): a followed PR whose repository is gone hid the
// news about every other one, and a review that is only comments on the code was no news at all, and
// news polled just before a restart never reached the worker.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { branchOf, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const ASKED = ['pr.ci_failed', 'pr.commented'];

const poll = async (w: World): Promise<string[]> =>
  (
    await w.capJson<{ changes: { kind: string; itemKey: string }[] }>`source poll gh-mine`
  ).changes.map((c) => `${c.itemKey} ${c.kind}`);

const cards = async (w: World): Promise<string[]> =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.map((a) => a.body);

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/** What every agent was told, oldest first. */
const inputs = (w: World): string[] =>
  w
    .agentLog()
    .filter((e) => e.t === 'input' && typeof e['text'] === 'string')
    .map((e) => String(e['text']));

/** A daemon that polls the fake GitHub and asks the person about their PRs. */
async function watching(env: Record<string, string> = {}) {
  const w = await world({ github: { viewer: 'luke' }, env, agents: { worker: 'idle' } });
  if (w.github === null) throw new Error('no fake GitHub');
  await w.capJson`source add gh-mine --kind github-pr`;
  await w.cap`watch add --source gh-mine --match ${{ kind: { in: ASKED } }} --actions ${[{ do: 'ask_user' }]}`;
  return { w, gh: w.github };
}

describe.skipIf(!realDaemonAvailable())('PR events are not lost', { timeout: 90_000 }, () => {
  test('one followed PR whose repository is gone does not hide the others', async () => {
    const { w, gh } = await watching();
    const app = { repo: 'acme/app', number: 7, checks: 'PENDING' };
    const old = { repo: 'acme/old', number: 3, checks: 'PENDING' };
    gh.set([app, old]);
    await poll(w);
    gh.set([app, old], { gone: ['acme/old'] });
    await poll(w);
    gh.set([{ ...app, checks: 'FAILURE' }, old], { gone: ['acme/old'] });
    expect(await poll(w)).toEqual(['acme/app#7 pr.ci_failed']);
    expect(await cards(w)).toEqual([expect.stringContaining('PR acme/app#7: CI failed')]);
  });

  test('CI that fails again on the same commit after passing is reported again', async () => {
    const { w, gh } = await watching();
    const pr = { repo: 'acme/app', number: 7, headSha: 'aaaaaaa1' };
    const ci = async (checks: string, headSha = pr.headSha) => {
      gh.set([{ ...pr, headSha, checks }]);
      return poll(w);
    };
    await ci('PENDING');
    expect(await ci('FAILURE')).toEqual(['acme/app#7 pr.ci_failed']);
    // A re-run that fails too is the same news.
    expect(await ci('PENDING')).toEqual([]);
    expect(await ci('FAILURE')).toEqual([]);
    expect(await ci('SUCCESS')).toEqual(['acme/app#7 pr.ci_passed']);
    expect(await cards(w)).toEqual([]);
    expect(await ci('FAILURE')).toEqual(['acme/app#7 pr.ci_failed']);
    expect(await cards(w)).toHaveLength(1);
    // The second pass closes the second card.
    expect(await ci('SUCCESS')).toEqual(['acme/app#7 pr.ci_passed']);
    expect(await cards(w)).toEqual([]);
    // Another commit, then a force-push back to the first one.
    expect(await ci('FAILURE', 'bbbbbbb2')).toEqual(['acme/app#7 pr.ci_failed']);
    expect(await ci('FAILURE')).toEqual(['acme/app#7 pr.ci_failed']);
    expect(await ci('FAILURE')).toEqual([]);
  });

  test('a review that is only comments on the code is reported, with their text', async () => {
    const { w, gh } = await watching();
    const pr = { repo: 'acme/app', number: 7 };
    gh.set([pr]);
    await poll(w);
    const review = { author: 'bob', association: 'MEMBER', body: '', review: 'COMMENTED' };
    const inline = [{ path: 'src/a.ts', line: 12, body: 'This leaks the handle.' }];
    gh.set([{ ...pr, comments: [{ ...review, id: 1, inline }] }]);
    expect(await poll(w)).toEqual(['acme/app#7 pr.commented']);
    const [card = ''] = await cards(w);
    expect(card).toContain('new review by @bob');
    expect(card).toContain('src/a.ts:12: This leaks the handle.');
    // GitHub makes a review of every answer in a thread too: the login's own (an agent answering
    // with it) are no news, and neither is a review nobody has submitted yet.
    const own = { ...review, author: 'luke' };
    const reply = [{ path: 'src/a.ts', line: 12, body: 'Fixed.', reply: true }];
    gh.set([
      {
        ...pr,
        comments: [
          { ...review, id: 1, inline },
          { ...own, id: 2, inline: reply },
          { ...own, id: 3, inline, review: 'PENDING' },
        ],
      },
    ]);
    expect(await poll(w)).toEqual([]);
  });

  test('following one more PR does not turn its old comments into cards', async () => {
    const { w, gh } = await watching();
    const ago = (hours: number) => new Date(Date.now() - hours * 3_600_000).toISOString();
    const said = { author: 'bob', association: 'MEMBER' };
    const comments = [
      { ...said, id: 1, body: 'Why this way?', at: ago(48) },
      { ...said, id: 2, body: 'Looks odd.', review: 'COMMENTED', at: ago(24) },
    ];
    const lib = { repo: 'other/lib', number: 9, author: 'bob', checks: 'FAILURE', comments };
    gh.set([lib]);
    await poll(w);
    await w.capJson`source set gh-mine --config ${{ prs: ['other/lib#9'] }}`;
    // Its state now is worth knowing, what was said days ago is not.
    expect(await poll(w)).toEqual(['other/lib#9 pr.opened', 'other/lib#9 pr.ci_failed']);
    expect(await cards(w)).toHaveLength(1);
    gh.set([{ ...lib, comments: [...comments, { ...said, id: 3, body: 'Ping.', at: ago(0) }] }]);
    expect(await poll(w)).toEqual(['other/lib#9 pr.commented']);
    expect(await cards(w)).toHaveLength(2);
  });

  test.for(['SIGTERM', 'SIGKILL'] as const)(
    'news polled just before a %s reaches the worker after the restart, once',
    async (how) => {
      const { w, gh } = await watching({ CAPTAIN_COALESCE_S: '4' });
      gh.set([]);
      await poll(w);
      const { task } = await w.capJson<{ task: Task }>`task new ${'Feature'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:working,idle --timeout 30s`;
      gh.set([{ repo: 'acme/app', number: 7, headRef: branchOf(task), checks: 'FAILURE' }]);
      expect(await poll(w)).toContain('acme/app#7 pr.ci_failed');
      if (how === 'SIGKILL') await w.daemon.kill9();
      else await w.daemon.stop();
      const told = () => inputs(w).filter((t) => t.includes('CI failed')).length;
      expect(told()).toBe(0);
      await w.daemon.start();
      const until = Date.now() + 30_000;
      while (told() === 0 && Date.now() < until) await sleep(200);
      expect(told()).toBe(1);
      // Neither another poll nor another restart says it again.
      await poll(w);
      if (how === 'SIGKILL') await w.daemon.kill9();
      else await w.daemon.stop();
      await w.daemon.start();
      await sleep(6000);
      expect(told()).toBe(1);
      expect((await cards(w)).filter((b) => b.includes('CI failed'))).toEqual([]);
    },
  );
});
