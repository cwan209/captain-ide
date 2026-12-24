// Luke 12/21: pausing an approved tree while it runs (#663). The person sets a task to blocked:
// its subtree's agents stop and nothing in it starts; back to todo, the stopped work starts again,
// once.
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, type World } from '../../harness.ts';
import {
  approve,
  approvedTree,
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
const stopped = async (w: World, id: string) => (await workers(w, id)).every((r) => !live(r));

describe.skipIf(!realDaemonAvailable())('pausing a running tree', { timeout: 120_000 }, () => {
  test('blocking the root stops its workers; todo starts the stopped work again, once', async () => {
    const w = await liveWorld(2);
    const { root, kids } = await approvedTree(w, ['a', 'b', 'c']);
    await approve(w, root);
    const [a, b, c] = [kid(kids, 'a'), kid(kids, 'b'), kid(kids, 'c')];
    await until('a and b to work', async () => (await working(w, a)) && working(w, b));

    await setIntent(w, root.id, 'blocked');
    await until('a and b to stop', async () => (await stopped(w, a)) && stopped(w, b));
    await sleep(2000);
    expect(await stopped(w, a)).toBe(true);
    expect(await workers(w, c)).toHaveLength(0);

    await setIntent(w, root.id, 'todo');
    await until('a and b to work again', async () => (await working(w, a)) && working(w, b));
    await finish(w, a);
    await until('c to work', () => working(w, c));
    await finish(w, b);
    await finish(w, c);
    await sleep(1500);
    expect(await workers(w, a)).toHaveLength(2);
    expect(await workers(w, b)).toHaveLength(2);
    expect(await workers(w, c)).toHaveLength(1);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  // Explored 12/23 (paused) and 12/24 (cancelled): with nothing left to start, the tree stood still
  // for good once the person took that back.
  test.each([
    ['paused', 'blocked'],
    ['cancelled', 'cancelled'],
  ] as const)('a tree %s after its last subtask is checked once it goes on', async (_, held) => {
    const w = await liveWorld(1, { CAPTAIN_AUTO_VERIFY: '1' });
    const { root, kids } = await approvedTree(w, ['a']);
    await approve(w, root);
    const a = kid(kids, 'a');
    await until('a to work', () => working(w, a));

    await setIntent(w, root.id, held);
    await until('a to stop', () => stopped(w, a));
    await setIntent(w, a, 'done');
    await setIntent(w, root.id, 'todo');
    await until('the tree to pass', async () => (await node(w, root.id)).intent === 'done');
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('blocking one subtask pauses only it', async () => {
    const w = await liveWorld(2);
    const { root, kids } = await approvedTree(w, ['a', 'b']);
    await approve(w, root);
    const [a, b] = [kid(kids, 'a'), kid(kids, 'b')];
    await until('a and b to work', async () => (await working(w, a)) && working(w, b));

    await setIntent(w, a, 'blocked');
    await until('a to stop', () => stopped(w, a));
    expect(await working(w, b)).toBe(true);
    await sleep(1500);
    expect(await workers(w, a)).toHaveLength(1);

    await setIntent(w, a, 'todo');
    await until('a to work again', () => working(w, a));
    await finish(w, a);
    await finish(w, b);
    expect(await workers(w, a)).toHaveLength(2);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a run stopped by hand is not started again by the scheduler', async () => {
    const w = await liveWorld(1);
    const { root, kids } = await approvedTree(w, ['a', 'b']);
    await approve(w, root);
    const [a, b] = [kid(kids, 'a'), kid(kids, 'b')];
    await until('a to work', () => working(w, a));

    const [run] = await workers(w, a);
    await w.capJson`run stop ${run?.id ?? ''} --yes`;
    await until('a to stop', () => stopped(w, a));
    // The slot goes to b; a waits for a person.
    await until('b to work', () => working(w, b));
    await finish(w, b);
    await sleep(1500);
    expect(await workers(w, a)).toHaveLength(1);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });
});
