// Real Claude, 12/24: while the person merged stacked PRs one by one, twelve messages came in twelve
// minutes. The PRs that wait now stand in one list, and a new one takes the place of the last.
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { CaptainMessage, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { branchOf, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('the list of PRs in the chat', { timeout: 90_000 }, () => {
  test('names the list it replaces, and the same list again is no message', async () => {
    const w = await world({ agents: { captain: 'captain-pr-list' } });
    await w.capJson`captain send ${'hello'}`;
    const history = async () =>
      (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items;
    await expect
      .poll(async () => (await history()).some((m) => m.body === 'Up.'), { timeout: 30_000 })
      .toBe(true);
    const items = await history();
    const said = items.filter((m) => m.origin === 'captain_say' && m.kind === 'assistant_text');
    expect(said.map((m) => m.body)).toEqual([
      '1. PR 7, 2. PR 8 after it',
      'Something else.',
      '1. PR 8',
    ]);
    const [first, , second] = said.map((m) => m.id);
    expect(items.filter((m) => m.body.startsWith('pr-list ')).map((m) => m.body)).toEqual([
      `pr-list ${String(first)} -`,
      `pr-list ${String(second)} ${String(first)}`,
    ]);
  });

  // Real Claude, 12/25: three merged PRs stood in the list as ready to merge for eight minutes.
  test.each([
    ['', false],
    [', also after a restart right then', true],
  ])(
    'Quoll hears that one of its PRs is merged, and how the others stand%s',
    async (_, restart) => {
      const w = await world({
        github: { viewer: 'luke' },
        agents: { captain: 'captain-pr-list-hash' },
      });
      const pr = async (number: number) => {
        const { task } = await w.capJson<{ task: Task }>`task new ${`T${String(number)}`}`;
        const url = `https://github.com/acme/app/pull/${String(number)}`;
        await w.capJson`artifact add ${url} --task-id ${task.id} --kind pr`;
        const headRef = branchOf(task);
        return { repo: 'acme/app', number, headRef, mergeable: 'CONFLICTING' as const };
      };
      const [seven, eight, nine] = [await pr(7), await pr(8), await pr(9)];
      await pr(10);
      await w.capJson`source add gh-mine --kind github-pr`;
      const seen = async (state: 'OPEN' | 'MERGED') => {
        w.github?.set([
          { ...seven, state },
          { ...eight, state: 'OPEN' },
          { ...nine, state },
        ]);
        await w.capJson`source poll gh-mine`;
      };
      await seen('OPEN');
      await w.capJson`captain send ${'hello'}`;
      const history = async () =>
        (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items;
      await expect
        .poll(async () => (await history()).some((m) => m.body === 'Up.'), { timeout: 30_000 })
        .toBe(true);
      await seen('MERGED');
      if (restart) {
        // The note is on disk some milliseconds after the poll answers; killed before, it is lost.
        await expect.poll(() => existsSync(join(w.home, 'captain-ended-prs.json'))).toBe(true);
        await w.daemon.kill9();
        await w.daemon.start();
      }
      const told = async () =>
        (await history()).filter((m) => m.kind === 'user_text' && m.body.includes('list of PRs'));
      await expect.poll(async () => (await told()).length, { timeout: 40_000 }).toBe(1);
      const body = (await told())[0]?.body ?? '';
      expect(body).toContain('since your list of PRs: acme/app#7.');
      expect(body).toContain('- acme/app#8: has conflicts');
      // GitHub never showed this one: it was left out, and "none of the others" was said to be open.
      expect(body).toContain('- acme/app#10: not read yet');
      expect(body).not.toContain('#9');
      expect(body).not.toContain('write nothing at all');
    },
  );

  // Real Claude, 12/25: a list went on waiting for a reviewer who had approved, and their "Thanks" was
  // a red card.
  test('Quoll hears that a PR of its list was approved, and in which words', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { captain: 'captain-pr-list-hash' },
    });
    const { task } = await w.capJson<{ task: Task }>`task new T7`;
    const url = 'https://github.com/acme/app/pull/7';
    await w.capJson`artifact add ${url} --task-id ${task.id} --kind pr`;
    const pr = { repo: 'acme/app', number: 7, headRef: branchOf(task) };
    w.github?.set([pr]);
    await w.capJson`source add gh-mine --kind github-pr`;
    await w.capJson`source poll gh-mine`;
    await w.capJson`captain send ${'hello'}`;
    const history = async () =>
      (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items;
    await expect
      .poll(async () => (await history()).some((m) => m.body === 'Up.'), { timeout: 30_000 })
      .toBe(true);
    const words = { id: 1, author: 'kim', association: 'MEMBER', body: 'Thanks, all settled.' };
    w.github?.set([{ ...pr, comments: [{ ...words, review: 'APPROVED' }] }]);
    await w.capJson`source poll gh-mine`;
    const told = async () =>
      (await history()).find((m) => m.kind === 'user_text' && m.body.includes('list of PRs'))
        ?.body ?? '';
    await expect.poll(told, { timeout: 40_000 }).toContain('- acme/app#7: by @kim, saying:');
    expect(await told()).toContain('Thanks, all settled.');
    expect(await told()).not.toContain('Merged or closed on GitHub');
    // Real Claude, 12/26: the list came again for an approval of what they had just put off.
    expect(await told()).toContain('write nothing at all');
  });

  // Real Claude, 12/25: "#5 can be merged once its checks pass", and nobody said when they had.
  test('Quoll hears that the checks passed on the PR the person waits for', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { captain: 'captain-pr-list-hash' },
    });
    const pr = async (number: number) => {
      const { task } = await w.capJson<{ task: Task }>`task new ${`T${String(number)}`}`;
      const url = `https://github.com/acme/app/pull/${String(number)}`;
      await w.capJson`artifact add ${url} --task-id ${task.id} --kind pr`;
      return { repo: 'acme/app', number, headRef: branchOf(task) };
    };
    const [seven, eight, nine] = [await pr(7), await pr(8), await pr(9)];
    await w.capJson`source add gh-mine --kind github-pr`;
    type Checks = 'PENDING' | 'SUCCESS';
    const seen = async (first: Checks, second: Checks, third: Checks) => {
      w.github?.set([
        { ...seven, checks: first },
        { ...eight, checks: second },
        { ...nine, checks: third },
      ]);
      await w.capJson`source poll gh-mine`;
    };
    await seen('PENDING', 'PENDING', 'PENDING');
    await w.capJson`captain send ${'hello'}`;
    const history = async () =>
      (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items;
    await expect
      .poll(async () => (await history()).some((m) => m.body === 'Up.'), { timeout: 30_000 })
      .toBe(true);
    const told = async () =>
      (await history()).filter((m) => m.kind === 'user_text' && m.body.includes('list of PRs'));
    await seen('SUCCESS', 'PENDING', 'PENDING');
    await expect.poll(async () => (await told()).length, { timeout: 40_000 }).toBe(1);
    expect((await told())[0]?.body).toContain('The checks of acme/app#7 have passed');
    // Now there is one to merge: the next one that passes is no news, unless the person asked.
    await seen('SUCCESS', 'SUCCESS', 'PENDING');
    await new Promise((r) => setTimeout(r, 25_000));
    expect(await told()).toHaveLength(1);
    await w.capJson`captain send ${'#9 检查通过后告诉我'}`;
    await seen('SUCCESS', 'SUCCESS', 'SUCCESS');
    const asked = async () =>
      // The fake Quoll repeats what it reads, right after.
      (await history()).filter(
        (m) => m.kind === 'user_text' && m.body.includes('and the person waits for that'),
      );
    await expect.poll(async () => (await asked()).length, { timeout: 40_000 }).toBe(1);
    expect((await asked())[0]?.body).toContain('The checks of acme/app#9 have passed');
    expect((await asked())[0]?.body).toContain('#9 检查通过后告诉我');
  });

  // Exploratory test, 12/25: only checks that passed were told, so the person went on waiting.
  test('who waits for the checks of a PR also hears that they failed, or that it is merged', async () => {
    const w = await world({ github: { viewer: 'luke' }, agents: { captain: 'captain' } });
    const pr = async (number: number) => {
      const { task } = await w.capJson<{ task: Task }>`task new ${`T${String(number)}`}`;
      const url = `https://github.com/acme/app/pull/${String(number)}`;
      await w.capJson`artifact add ${url} --task-id ${task.id} --kind pr`;
      return { repo: 'acme/app', number, headRef: branchOf(task) };
    };
    const [seven, eight] = [await pr(7), await pr(8)];
    await w.capJson`source add gh-mine --kind github-pr`;
    const seen = async (first: object, second: object) => {
      w.github?.set([
        { ...seven, ...first },
        { ...eight, ...second },
      ]);
      await w.capJson`source poll gh-mine`;
    };
    const news = async () =>
      (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items
        .filter((m) => m.kind === 'user_text' && m.body.includes('and the person waits for that'))
        .map((m) => m.body);
    const heard = async (what: string) =>
      expect
        .poll(async () => (await news()).filter((b) => b.includes(what)).length, {
          timeout: 40_000,
        })
        .toBe(1);
    await seen({ checks: 'PENDING' }, { checks: 'PENDING' });
    await w.capJson`captain send ${'#7 检查通过后告诉我'}`;
    await w.capJson`captain send ${'#8 检查通过后告诉我'}`;
    await seen({ checks: 'FAILURE' }, { state: 'MERGED' });
    await heard('The checks of acme/app#7 have failed');
    await heard('acme/app#8 is merged');
    // Mended: that is what they asked for.
    await seen({ checks: 'SUCCESS', headSha: 'b'.repeat(40) }, { state: 'MERGED' });
    await heard('The checks of acme/app#7 have passed');
    await heard('The checks of acme/app#7 have failed');
  });

  // Real Claude, 12/25: a list sent 19 seconds after a merge called the merged PRs ready to merge.
  // The daemon may have read the news by itself while Quoll wrote (exploratory test, 12/25).
  test.each([
    ['', false],
    [', also when it came while the list was written', true],
  ])('a list that GitHub has news about is not sent%s', async (_, meanwhile) => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { captain: meanwhile ? 'captain-pr-list-meanwhile' : 'captain-pr-list-moved' },
    });
    const pr = async (number: number) => {
      const { task } = await w.capJson<{ task: Task }>`task new ${`T${String(number)}`}`;
      const url = `https://github.com/acme/app/pull/${String(number)}`;
      await w.capJson`artifact add ${url} --task-id ${task.id} --kind pr`;
      return { repo: 'acme/app', number, headRef: branchOf(task) };
    };
    const [seven, eight] = [await pr(7), await pr(8)];
    w.github?.set([
      { ...seven, state: 'OPEN' },
      { ...eight, state: 'OPEN' },
    ]);
    await w.capJson`source add gh-mine --kind github-pr`;
    await w.capJson`source poll gh-mine`;
    const merge = () =>
      w.github?.set([
        { ...seven, state: 'MERGED' },
        { ...eight, state: 'OPEN' },
      ]);
    if (!meanwhile) merge();
    await w.capJson`captain send ${'hello'}`;
    if (meanwhile) {
      const writing = join(w.home, 'writing');
      await expect.poll(() => existsSync(writing), { timeout: 30_000 }).toBe(true);
      merge();
      await w.capJson`source poll gh-mine`;
      writeFileSync(join(w.home, 'seen'), '');
    }
    const said = async () =>
      (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items
        .filter((m) => m.origin === 'captain_say' && m.kind === 'assistant_text')
        .map((m) => m.body);
    await expect.poll(said, { timeout: 30_000 }).toEqual(['1. #8, and #7 is merged']);
  });

  // Real Claude, 12/26: "both can be merged now", 28 seconds after two colleagues had written on one.
  test('Quoll hears whose words on a PR its list leaves out, once', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { captain: 'captain-pr-list-left-out' },
    });
    const pr = async (number: number) => {
      const { task } = await w.capJson<{ task: Task }>`task new ${`T${String(number)}`}`;
      const url = `https://github.com/acme/app/pull/${String(number)}`;
      await w.capJson`artifact add ${url} --task-id ${task.id} --kind pr`;
      return { repo: 'acme/app', number, headRef: branchOf(task) };
    };
    const [seven, eight] = [await pr(7), await pr(8)];
    w.github?.set([seven, eight]);
    await w.capJson`source add gh-mine --kind github-pr`;
    await w.cap`watch add --source gh-mine --match ${{ kind: { in: ['pr.commented'] } }} --actions ${[{ do: 'ask_user' }]}`;
    await w.capJson`source poll gh-mine`;
    const at = new Date().toISOString();
    const words = { id: 1, author: 'tomreyes', association: 'MEMBER', body: 'Say why?', at };
    w.github?.set([{ ...seven, comments: [words] }, eight]);
    await w.capJson`source poll gh-mine`;
    await w.capJson`captain send ${'hello'}`;
    const said = async () =>
      (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items
        .filter((m) => m.origin === 'captain_say' && m.kind === 'assistant_text')
        .map((m) => m.body);
    await expect.poll(said, { timeout: 30_000 }).toEqual(['1. #7, 2. #8']);
    const line = 'What @tomreyes wrote on it still waits';
    expect(readFileSync(join(w.home, 'refused'), 'utf8')).toContain(`- acme/app#7: ${line}`);
    expect(readFileSync(join(w.home, 'refused'), 'utf8')).not.toContain('#8');
    expect(readFileSync(join(w.home, 'state'), 'utf8')).toContain(line);
  });
});
