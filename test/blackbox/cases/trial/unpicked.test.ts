// Exploratory P67 (12/22): a planned subtask whose eval had ended waited for a pick, and so did its
// parent, with nothing in Needs you. Rust only: the TS daemon is frozen.
import type { Ask, Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { approve, approvedTree, node, sleep, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const openAsks = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;

async function planned(verifier: string): Promise<{ w: World; kid: string; trial: string }> {
  const w = await world({
    agents: { worker: 'trial-work', leader: 'answers-each', verifier },
    env: { CAPTAIN_SCHEDULER: '1', CAPTAIN_STALL_WATCH: '1', CAPTAIN_STALL_SECONDS: '2' },
  });
  const { root, kids } = await approvedTree(w, ['A']);
  const kid = kids['A']?.id ?? '';
  const started = await w.capJson<{
    trial: { id: string };
  }>`trial start ${kid} --variants sonnet --budget 1`;
  await approve(w, root);
  const trial = started.trial.id;
  await until(
    'the trial to end',
    async () => (await w.capJson<{ state: string }>`trial show ${trial}`).state === 'done',
    60_000,
  );
  await until('a card', async () => (await openAsks(w)).length > 0);
  return { w, kid, trial };
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a planned task whose eval ended',
  { timeout: 120_000 },
  () => {
    test('one card says so, and a pick closes it', async () => {
      const { w, kid, trial } = await planned('verify-pass');
      await sleep(3000);
      const cards = await openAsks(w);
      expect(cards).toHaveLength(1);
      expect(cards[0]).toMatchObject({ kind: 'stuck', taskId: kid, routeTo: 'user' });
      expect(cards[0]?.body).toMatch(/^Nothing is moving "A" .*nobody picked a result\. Pick one/);
      await w.capJson`trial pick ${trial} --variant 1 --reason ${'passed'}`;
      await until('the card to close', async () => (await openAsks(w)).length === 0);
      expect((await node(w, kid)).intent).toBe('done');
    });

    test('no result passed: the card says that, and an ordinary worker can take over', async () => {
      const { w, kid } = await planned('verify-partial');
      expect((await openAsks(w))[0]?.body).toContain('no result passed its check');
      const { run } = await w.capJson<{ run: Run }>`run start ${kid}`;
      expect(run.role).toBe('worker');
      await until('the card to close', async () => (await openAsks(w)).length === 0);
    });
  },
);
