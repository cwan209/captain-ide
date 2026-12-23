// A task split while its worker is well into it keeps that worker (Luke 12/21). The worker hands
// over before the subtasks are done and sits idle; the task was then never checked (12/23).
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import {
  approve,
  approvedTree,
  child,
  node,
  release,
  until,
  workers,
  working,
} from './live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())(
  'a split task whose worker handed over first',
  { timeout: 180_000 },
  () => {
    test.each(['with its leader', 'without a leader'])(
      'is checked once its subtasks are done, %s',
      async (how) => {
        const w = await world({
          agents: { worker: 'gated-commit', leader: 'idle', verifier: 'verify-pass' },
          env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_SCHEDULER: '1' },
        });
        const { root, kids } = await approvedTree(w, ['a']);
        await approve(w, root);
        const a = kids['a']?.id ?? '';
        await until('a to work', () => working(w, a));
        const [run] = await workers(w, a);
        writeFileSync(join(run?.cwd ?? '', 'work.txt'), 'a line\n'.repeat(30));
        const a1 = await child(w, a, 'a1');
        await until('a1 to work', () => working(w, a1.id));
        release(w, a);
        await until('its worker to stop', async () => (await workers(w, a))[0]?.state === 'idle');
        await until('a back in todo', async () => (await node(w, a)).intent === 'todo');
        if (how === 'without a leader') {
          const { items } = await w.capJson<{ items: Run[] }>`run list --limit 200`;
          const leader = items.find((r) => r.role === 'leader');
          await w.capJson`run stop ${leader?.id ?? ''} --yes`;
        }

        release(w, a1.id);
        for (const id of [a1.id, a, root.id]) {
          await until(`${id} done`, async () => (await node(w, id)).intent === 'done', 60_000);
        }
        expect(await workers(w, a)).toHaveLength(1);
        expect((await checkInvariants(w)).violations).toEqual([]);
      },
    );
  },
);
