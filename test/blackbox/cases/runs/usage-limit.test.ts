// Exploratory D11 (12/22): at the usage limit every agent ran into it for itself, each with a card,
// again after every restart, and nothing went on once it was over. Rust only.
import { existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Ask, Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import {
  FAKE_AGENT,
  closeAllWorlds,
  realDaemonAvailable,
  world,
  type World,
} from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { approve, approvedTree, node, sleep, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const openAsks = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
const runs = async (w: World, role = 'worker') =>
  (await w.capJson<{ items: Run[] }>`run list --limit 200`).items.filter((r) => r.role === role);

/**
 * An agent program whose workers run into the limit until `over` is called. A resumed one takes
 * `resumeMs` to come up, as Claude does.
 */
async function limited(firstPauseMs: number, resumeMs = 0) {
  const dir = mkdtempSync(join(tmpdir(), 'limit-'));
  const at = join(dir, 'at-limit');
  const entry = join(dir, 'main.ts');
  writeFileSync(at, '');
  writeFileSync(
    entry,
    `import { existsSync } from 'node:fs';
const i = process.argv.indexOf('commit-task');
if (i > 0 && existsSync(${JSON.stringify(at)})) {
  process.argv[i] = process.argv.includes('--resume') ? 'at-limit-resumed' : 'at-limit';
}
if (process.argv.includes('--resume')) await new Promise((r) => setTimeout(r, ${resumeMs}));
await import(${JSON.stringify(FAKE_AGENT)});
`,
  );
  const w = await world({
    agents: { worker: 'commit-task', leader: 'idle', verifier: 'verify-pass' },
    env: {
      CAPTAIN_TEST_FAKE_AGENT: entry,
      CAPTAIN_TEST_LIMIT_MS: String(firstPauseMs),
      CAPTAIN_SCHEDULER: '1',
      CAPTAIN_AUTO_VERIFY: '1',
      CAPTAIN_STALL_WATCH: '1',
      CAPTAIN_STALL_SECONDS: '2',
    },
  });
  const over = () => {
    if (existsSync(at)) rmSync(at);
  };
  return { w, over };
}

const KIDS = ['A', 'B', 'C', 'D', 'E'];

describe.skipIf(!realDaemonAvailable())('the usage limit', { timeout: 120_000 }, () => {
  test('one card, no new agent, and the same agents go on once it is over', async () => {
    const { w, over } = await limited(12_000);
    const { root } = await approvedTree(w, KIDS);
    await approve(w, root);
    await until('a card', async () => (await openAsks(w)).length > 0);
    await sleep(5000);
    const cards = await openAsks(w);
    expect(cards.map((c) => c.body)).toHaveLength(1);
    expect(cards[0]?.body).toMatch(/^The usage limit is reached\. /);
    expect(cards[0]?.body).toContain("You've hit your session limit · resets 3pm");
    const hit = await runs(w);
    expect(hit.length).toBeLessThan(KIDS.length);

    over();
    await until('done', async () => (await node(w, root.id)).intent === 'done', 80_000);
    const all = await runs(w);
    expect(all).toHaveLength(KIDS.length); // nobody started over
    expect(await openAsks(w)).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a restart meanwhile wakes nobody; closing the card tries at once', async () => {
    const { w, over } = await limited(600_000);
    const { root } = await approvedTree(w, KIDS);
    await approve(w, root);
    await until('a card', async () => (await openAsks(w)).length > 0);
    // A start that was already under way runs into it as well.
    await until('all of them stopped', async () =>
      (await runs(w)).every((r) => r.state === 'errored'),
    );
    await sleep(2000);
    const hit = (await runs(w)).length;
    await w.daemon.stop();
    await w.daemon.start();
    await until(
      'them back',
      async () => (await runs(w)).filter((r) => r.state === 'idle').length === hit,
    );
    await sleep(3000);
    const [card, ...more] = await openAsks(w);
    expect(card?.body).toMatch(/^The usage limit is reached\. /);
    expect(more).toEqual([]);
    expect(await runs(w)).toHaveLength(2 * hit);

    over();
    await w.capJson`ask dismiss ${card?.id ?? ''}`;
    await until('done', async () => (await node(w, root.id)).intent === 'done', 80_000);
    expect(await openAsks(w)).toEqual([]);
  });

  // 12/24: the first try found the agents still starting, took them for gone and closed the card.
  // They sat at their prompts for good.
  test('over while Captain was away: agents that take a while to start go on too', async () => {
    const { w, over } = await limited(4000, 3000);
    const { root } = await approvedTree(w, KIDS);
    await approve(w, root);
    await until('a card', async () => (await openAsks(w)).length > 0);
    await until('all of them stopped', async () =>
      (await runs(w)).every((r) => r.state === 'errored'),
    );
    await w.daemon.stop();
    over();
    await sleep(4000);
    await w.daemon.start();
    await until('done', async () => (await node(w, root.id)).intent === 'done', 80_000);
    expect(await openAsks(w)).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  // 12/23: there are limits of a single model. Each word to a Captain on another one closed the
  // card and sent every agent into the limit again, for a new card.
  test('a turn of Captain has one agent try, and the card stays', async () => {
    const w = await world({
      agents: { worker: 'at-limit-always', leader: 'idle', captain: 'captain' },
      env: { CAPTAIN_TEST_LIMIT_MS: '600000', CAPTAIN_SCHEDULER: '1' },
    });
    await w.capJson`captain send ${'hello'}`;
    const { root } = await approvedTree(w, ['A', 'B']);
    await approve(w, root);
    await until('both at the limit', async () => {
      const all = await runs(w);
      return all.length === 2 && all.every((r) => r.state === 'errored');
    });
    // Captain's turns about the news of the tree.
    await sleep(4000);
    const [card] = await openAsks(w);
    const tries = () =>
      w.agentLog().filter((e) => e.t === 'input' && String(e['text']).includes('limit was reached'))
        .length;
    const before = tries();
    await w.capJson`captain send ${'hello again'}`;
    await until('a try', () => Promise.resolve(tries() > before));
    await sleep(3000);
    expect(tries()).toBe(before + 1);
    expect((await openAsks(w)).map((a) => a.id)).toEqual([card?.id]);
    expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toHaveLength(1);
  });
});
