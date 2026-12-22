// PR news that got lost (exploratory test 12/22): a followed PR whose repository is gone hid the
// news about every other one.
import type { Ask } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const ASKED = ['pr.ci_failed'];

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
});
