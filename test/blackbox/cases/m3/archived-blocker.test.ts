// Exploratory test W2 (12/22): with a → b → c, archiving a left b and c waiting for good, with no card
// and nothing on the page saying what they waited on. Rust only: the TS daemon is frozen.
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { approve, approvedTree, node, release, until, working } from './live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a subtask others wait for is archived',
  { timeout: 120_000 },
  () => {
    test.each(['while it runs', 'before the plan is approved'])('%s: they go on', async (when) => {
      const w = await world({
        agents: { worker: 'gated-commit', leader: 'idle', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_SCHEDULER: '1' },
      });
      const { root, kids } = await approvedTree(w, ['A', 'B', 'C']);
      const [a = '', b = '', c = ''] = ['A', 'B', 'C'].map((t) => kids[t]?.id ?? '');
      await w.capJson`task block ${a} ${b}`;
      await w.capJson`task block ${b} ${c}`;
      const archive = () => w.capJson`task archive ${a} --stop-runs --yes`;
      if (when === 'while it runs') {
        await approve(w, root);
        await until('a worker on a', () => working(w, a));
        expect(await working(w, b)).toBe(false);
        await archive();
      } else {
        await archive();
        await approve(w, root);
      }
      for (const id of [b, c]) {
        await until('the next worker', () => working(w, id));
        release(w, id);
      }
      await until('the tree to be done', async () => (await node(w, root.id)).intent === 'done');
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
