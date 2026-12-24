// Luke 12/21: changing an approved tree while its workers run. Adding, deleting and splitting
// nodes and changing dependencies must reach the scheduler at once, and must not disturb the
// workers already running.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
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
  sleep,
  until,
  workers,
  working,
} from './live-tree.ts';

afterEach(closeAllWorlds);

const kid = (kids: Record<string, Task>, k: string): string => kids[k]?.id ?? '';

describe.skipIf(!realDaemonAvailable())(
  'editing the structure of a running tree',
  { timeout: 120_000 },
  () => {
    test('a subtask added while a sibling runs starts on its own, once', async () => {
      const w = await liveWorld(2);
      const { root, kids } = await approvedTree(w, ['a']);
      await approve(w, root);
      const a = kid(kids, 'a');
      await until('a to work', () => working(w, a));

      const b = await child(w, root.id, 'b');
      expect((await node(w, b.id)).phase).toBe('approved');
      await until('b to work', () => working(w, b.id));
      expect(await working(w, a)).toBe(true);

      await finish(w, b.id);
      await finish(w, a);
      await sleep(1500);
      expect(await workers(w, b.id)).toHaveLength(1);
      expect(await workers(w, a)).toHaveLength(1);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('a dependency added mid-run holds back a task that has not started yet', async () => {
      // One slot: a runs first (tree order), then c is put in front of b.
      const w = await liveWorld(1);
      const { root, kids } = await approvedTree(w, ['a', 'b', 'c']);
      await approve(w, root);
      const [a, b, c] = [kid(kids, 'a'), kid(kids, 'b'), kid(kids, 'c')];
      await until('a to work', () => working(w, a));

      await w.capJson`task block ${c} ${b}`;
      await finish(w, a);
      await until('c to work', () => working(w, c));
      expect(await workers(w, b)).toHaveLength(0);

      await finish(w, c);
      await until('b to work', () => working(w, b));
      await finish(w, b);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('a dependency added on a task already running leaves its worker alone', async () => {
      const w = await liveWorld(2);
      const { root, kids } = await approvedTree(w, ['a', 'b', 'c']);
      await approve(w, root);
      const [a, b, c] = [kid(kids, 'a'), kid(kids, 'b'), kid(kids, 'c')];
      await until('a and b to work', async () => (await working(w, a)) && working(w, b));

      // b now waits for c, which hasn't run: b's worker is not stopped (only the person stops it).
      await w.capJson`task block ${c} ${b}`;
      await sleep(1500);
      expect(await working(w, b)).toBe(true);
      expect((await node(w, b)).ready).toBe(false);
      expect(await workers(w, c)).toHaveLength(0);

      await finish(w, a);
      await until('c to work', () => working(w, c));
      await finish(w, b);
      await finish(w, c);
      expect(await workers(w, b)).toHaveLength(1);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('removing a dependency mid-run lets the waiting task start at once', async () => {
      const w = await liveWorld(2);
      const { root, kids } = await approvedTree(w, ['a', 'b']);
      const [a, b] = [kid(kids, 'a'), kid(kids, 'b')];
      await w.capJson`task block ${a} ${b}`;
      await approve(w, root);
      await until('a to work', () => working(w, a));
      await sleep(1000);
      expect(await workers(w, b)).toHaveLength(0);

      await w.capJson`task unblock ${a} ${b}`;
      await until('b to work', () => working(w, b));
      expect(await working(w, a)).toBe(true);
      await finish(w, a);
      await finish(w, b);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('deleting a subtask that has not started: it never runs, the rest goes on', async () => {
      const w = await liveWorld(1);
      const { root, kids } = await approvedTree(w, ['a', 'b', 'c']);
      await approve(w, root);
      const [a, b, c] = [kid(kids, 'a'), kid(kids, 'b'), kid(kids, 'c')];
      await until('a to work', () => working(w, a));

      await w.capJson`task delete ${b} --yes`;
      await finish(w, a);
      await until('c to work', () => working(w, c));
      expect(await workers(w, b)).toHaveLength(0);
      await finish(w, c);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('deleting a running subtask is refused until its worker is stopped', async () => {
      const w = await liveWorld(1);
      const { root, kids } = await approvedTree(w, ['a', 'b']);
      await approve(w, root);
      const [a, b] = [kid(kids, 'a'), kid(kids, 'b')];
      await until('a to work', () => working(w, a));

      // Even forced: delete never stops agents itself.
      const refused = await w.cap`task delete ${a} --force --yes --json`;
      expect(refused.code).not.toBe(0);
      expect(await working(w, a)).toBe(true);

      const [run] = await workers(w, a);
      await w.capJson`run stop ${run?.id ?? ''} --yes`;
      await until('a to stop', async () => (await workers(w, a)).every((r) => !live(r)));
      await w.capJson`task delete ${a} --yes`;
      await until('b to work', () => working(w, b));
      await finish(w, b);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    // Luke 12/21: when a running leaf is split, its subtasks start at once; its worker is stopped
    // if it has done little (under 20 changed lines), else it goes on beside them.
    test('splitting a running leaf with little done: its worker stops, its subtasks run', async () => {
      const w = await liveWorld(3);
      const { root, kids } = await approvedTree(w, ['a']);
      await approve(w, root);
      const a = kid(kids, 'a');
      await until('a to work', () => working(w, a));

      const a1 = await child(w, a, 'a1');
      const a2 = await child(w, a, 'a2');
      await until('a1 and a2 to work', async () => (await working(w, a1.id)) && working(w, a2.id));
      await until('a to stop', async () => (await workers(w, a)).every((r) => !live(r)));
      await finish(w, a1.id);
      await finish(w, a2.id);
      expect(await workers(w, a)).toHaveLength(1);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('splitting a running leaf with work done: its worker goes on beside its subtasks', async () => {
      const w = await liveWorld(3);
      const { root, kids } = await approvedTree(w, ['a']);
      await approve(w, root);
      const a = kid(kids, 'a');
      await until('a to work', () => working(w, a));
      // The worker's work so far: 30 new lines in its worktree.
      const [run] = await workers(w, a);
      const lines = Array.from({ length: 30 }, (_, i) => `line ${i}`).join('\n');
      writeFileSync(join(run?.cwd ?? '', 'work.txt'), `${lines}\n`);

      const a1 = await child(w, a, 'a1');
      await until('a1 to work', () => working(w, a1.id));
      await sleep(1500);
      expect(await working(w, a)).toBe(true);
      // The subtask first: marking a done would end what is still open under it.
      await finish(w, a1.id);
      await finish(w, a);
      expect(await workers(w, a)).toHaveLength(1);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('moving a waiting subtask to another running tree runs it there, once', async () => {
      const w = await liveWorld(2);
      const one = await approvedTree(w, ['a', 'b']);
      const [a, b] = [kid(one.kids, 'a'), kid(one.kids, 'b')];
      await w.capJson`task block ${a} ${b}`;
      await approve(w, one.root);
      const two = await approvedTree(w, ['x']);
      const x = kid(two.kids, 'x');
      await approve(w, two.root);
      await until('a and x to work', async () => (await working(w, a)) && working(w, x));

      await w.capJson`task move ${b} ${two.root.id} --expect-version ${(await node(w, b)).version}`;
      const moved = await node(w, b);
      expect(moved.parentId).toBe(two.root.id);
      // The dependency on a stays: it still waits for a, now across trees.
      await sleep(1500);
      expect(await workers(w, b)).toHaveLength(0);
      await finish(w, a);
      await until('b to work', () => working(w, b));
      await finish(w, b);
      await finish(w, x);
      expect(await workers(w, b)).toHaveLength(1);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
