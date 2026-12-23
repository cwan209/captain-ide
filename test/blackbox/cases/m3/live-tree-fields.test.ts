// Luke 12/21: changing nodes of an approved tree while it runs: model and effort, brief, cancel,
// archive, and nodes that already finished.
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable } from '../../harness.ts';
import {
  approve,
  approvedTree,
  child,
  finish,
  live,
  liveWorld,
  node,
  setIntent,
  sleep,
  until,
  workers,
  working,
} from './live-tree.ts';

afterEach(closeAllWorlds);

const kid = (kids: Record<string, Task>, k: string): string => kids[k]?.id ?? '';
const stopped = async (w: Parameters<typeof workers>[0], id: string) =>
  (await workers(w, id)).every((r) => !live(r));

describe.skipIf(!realDaemonAvailable())(
  'editing nodes of a running tree',
  { timeout: 120_000 },
  () => {
    test('model and effort: a waiting task starts on the new ones, a running one keeps its run', async () => {
      const w = await liveWorld(1);
      const { root, kids } = await approvedTree(w, ['a', 'b']);
      await approve(w, root);
      const [a, b] = [kid(kids, 'a'), kid(kids, 'b')];
      await until('a to work', () => working(w, a));
      const [first] = await workers(w, a);

      const set = async (id: string) =>
        w.capJson`task set ${id} --model ${'haiku'} --effort ${'low'} --expect-version ${(await node(w, id)).version}`;
      await set(a);
      await set(b);
      await sleep(1500);
      // a's run is not restarted to pick the change up: the change is for its next run.
      expect(await workers(w, a)).toEqual([expect.objectContaining({ id: first?.id })]);
      expect(await working(w, a)).toBe(true);

      await finish(w, a);
      await until('b to work', () => working(w, b));
      expect(await workers(w, b)).toEqual([
        expect.objectContaining({ model: 'haiku', effort: 'low' }),
      ]);
      await finish(w, b);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('editing a running task: no restart; a stale version is refused', async () => {
      const w = await liveWorld(1);
      const { root, kids } = await approvedTree(w, ['a']);
      await approve(w, root);
      const a = kid(kids, 'a');
      await until('a to work', () => working(w, a));
      const v = (await node(w, a)).version;

      await w.capJson`task set ${a} --brief ${'do it, and the docs too'} --expect-version ${v}`;
      const stale = await w.cap`task set ${a} --title ${'renamed'} --expect-version ${v}`;
      expect(stale.code).toBe(4);
      expect((await node(w, a)).title).toBe('a');
      await sleep(1500);
      expect(await workers(w, a)).toHaveLength(1);
      expect(await working(w, a)).toBe(true);
      await finish(w, a);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('cancelling a running subtask stops its worker; it never starts again', async () => {
      const w = await liveWorld(1);
      const { root, kids } = await approvedTree(w, ['a', 'b']);
      await approve(w, root);
      const [a, b] = [kid(kids, 'a'), kid(kids, 'b')];
      await until('a to work', () => working(w, a));

      await setIntent(w, a, 'cancelled');
      await until('a to stop', () => stopped(w, a));
      await until('b to work', () => working(w, b));
      await finish(w, b);
      await sleep(1500);
      expect(await workers(w, a)).toHaveLength(1);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('cancelling the root stops every worker and starts nothing more', async () => {
      const w = await liveWorld(2);
      const { root, kids } = await approvedTree(w, ['a', 'b', 'c']);
      await approve(w, root);
      const [a, b, c] = [kid(kids, 'a'), kid(kids, 'b'), kid(kids, 'c')];
      await until('a and b to work', async () => (await working(w, a)) && working(w, b));

      await setIntent(w, root.id, 'cancelled');
      await until('a and b to stop', async () => (await stopped(w, a)) && stopped(w, b));
      await sleep(2000);
      expect(await workers(w, c)).toHaveLength(0);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('archiving a running subtree needs --stop-runs; the rest of the tree goes on', async () => {
      const w = await liveWorld(2);
      const { root, kids } = await approvedTree(w, ['a', 'b']);
      const [a, b] = [kid(kids, 'a'), kid(kids, 'b')];
      const a1 = await child(w, a, 'a1');
      await approve(w, root);
      await until('a1 and b to work', async () => (await working(w, a1.id)) && working(w, b));

      const refused = await w.cap`task archive ${a} --yes --json`;
      expect(refused.code).not.toBe(0);
      expect(await working(w, a1.id)).toBe(true);

      // The preview counts what goes and stops nothing.
      const plan = await w.capJson<{ archived: number }>`task archive ${a} --stop-runs --dry-run`;
      const real = await w.capJson<{
        archived: number;
      }>`task archive ${a} --stop-runs --yes`;
      expect(plan).toEqual(real);
      await until('a1 to stop', () => stopped(w, a1.id));
      expect(await working(w, b)).toBe(true);
      await finish(w, b);
      await sleep(1500);
      expect(await workers(w, a1.id)).toHaveLength(1);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('a subtask added under a finished one reopens it and runs', async () => {
      const w = await liveWorld(2);
      const { root, kids } = await approvedTree(w, ['a', 'b']);
      await approve(w, root);
      const [a, b] = [kid(kids, 'a'), kid(kids, 'b')];
      await until('a and b to work', async () => (await working(w, a)) && working(w, b));
      await finish(w, a);

      // a is done, b still runs: the person finds a missed a piece of work.
      const a1 = await child(w, a, 'a1');
      await until('a1 to work', () => working(w, a1.id));
      expect((await node(w, a)).intent).not.toBe('done');
      expect(await working(w, b)).toBe(true);
      await finish(w, a1.id);
      await finish(w, b);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('editing a finished task’s brief does not run it again', async () => {
      const w = await liveWorld(2);
      const { root, kids } = await approvedTree(w, ['a', 'b']);
      await approve(w, root);
      const [a, b] = [kid(kids, 'a'), kid(kids, 'b')];
      await until('a and b to work', async () => (await working(w, a)) && working(w, b));
      await finish(w, a);

      await w.capJson`task set ${a} --brief ${'better words'} --expect-version ${(await node(w, a)).version}`;
      await sleep(2000);
      expect((await node(w, a)).intent).toBe('done');
      expect(await workers(w, a)).toHaveLength(1);
      await finish(w, b);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
