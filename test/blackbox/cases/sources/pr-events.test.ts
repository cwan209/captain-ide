// PR news that got lost (exploratory test 12/22): a followed PR whose repository is gone hid the
// news about every other one, and a review that is only comments on the code was no news at all.
import type { Ask } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const ASKED = ['pr.ci_failed', 'pr.commented'];

const poll = async (w: World): Promise<string[]> =>
  (
    await w.capJson<{ changes: { kind: string; itemKey: string }[] }>`source poll gh-mine`
  ).changes.map((c) => `${c.itemKey} ${c.kind}`);

const cards = async (w: World): Promise<string[]> =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.map((a) => a.body);

/** A daemon that polls the fake GitHub and asks the person about their PRs. */
async function watching() {
  const w = await world({ github: { viewer: 'luke' } });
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
});
