import { TaskSchema, type Task, type TaskDep, type TaskId } from '@captain/protocol';
import fc from 'fast-check';
import { describe, expect, test } from 'vitest';
import { schedulePositions } from '../src/index.ts';

const T0 = '2026-12-16T00:00:00.000Z';

const ids = new Map<string, TaskId>();
/** Task ids are opaque hex; tests name tasks and map each name to a stable id. */
const id = (name: string): TaskId => {
  let v = ids.get(name);
  if (v === undefined) {
    v = TaskSchema.shape.id.parse(`t_${(ids.size + 1).toString(16).padStart(32, '0')}`);
    ids.set(name, v);
  }
  return v;
};

function task(name: string, over: Partial<Task> = {}): Task {
  return {
    id: id(name),
    parentId: null,
    ord: 0,
    title: name,
    brief: '',
    acceptance: '',
    phase: 'approved',
    archivedAt: null,
    intent: 'todo',
    model: null,
    effort: null,
    size: null,
    leaderRunId: null,
    pickedRunId: null,
    repo: null,
    isOption: false,
    noRepo: false,
    version: 0,
    createdAt: T0,
    updatedAt: T0,
    ...over,
  };
}

const child = (name: string, parent: string, over: Partial<Task> = {}) =>
  task(name, { parentId: id(parent), ...over });
const dep = (blocker: string, blocked: string): TaskDep => ({
  blockerId: id(blocker),
  blockedId: id(blocked),
});

function positions(tasks: Task[], deps: TaskDep[]) {
  const p = schedulePositions(tasks, deps);
  const waves = Object.fromEntries(tasks.map((t) => [t.title, p.wave.get(t.id) ?? null]));
  const critical = tasks
    .filter((t) => p.critical.has(t.id))
    .map((t) => t.title)
    .sort();
  return { waves, critical };
}

describe('batches (wave)', () => {
  test('diamond: a before b and c, both before d', () => {
    const tasks = [
      task('root'),
      child('a', 'root'),
      child('b', 'root'),
      child('c', 'root'),
      child('d', 'root'),
    ];
    const deps = [dep('a', 'b'), dep('a', 'c'), dep('b', 'd'), dep('c', 'd')];
    expect(positions(tasks, deps).waves).toEqual({ root: 0, a: 0, b: 1, c: 1, d: 2 });
  });

  test("a parent's blocker holds back its whole subtree", () => {
    const tasks = [task('p1'), child('x', 'p1'), child('y', 'p1'), task('p2'), child('z', 'p2')];
    const deps = [dep('x', 'y'), dep('p1', 'p2')];
    // p1's subtree finishes after batch 1, so p2 and its child start in batch 2.
    expect(positions(tasks, deps).waves).toEqual({ p1: 0, x: 0, y: 1, p2: 2, z: 2 });
  });

  test('dependencies across subtrees', () => {
    const tasks = [task('root'), child('a', 'root'), child('b', 'root'), child('b1', 'b')];
    expect(positions(tasks, [dep('a', 'b1')]).waves).toEqual({ root: 0, a: 0, b: 0, b1: 1 });
  });

  test('done tasks keep their batch; cancelled and archived ones drop out', () => {
    const tasks = [
      task('a', { intent: 'done' }),
      task('b', { intent: 'cancelled' }),
      task('c', { archivedAt: T0 }),
      task('d'),
    ];
    const deps = [dep('a', 'd'), dep('b', 'd'), dep('c', 'd')];
    expect(positions(tasks, deps).waves).toEqual({ a: 0, b: null, c: null, d: 1 });
  });

  test('a dependency on its own ancestor is a cycle: no batch, never critical', () => {
    const tasks = [task('p'), child('c', 'p'), task('after'), task('free')];
    // p cannot finish before c, and c cannot start before p's blocker... which is c itself.
    const deps = [dep('c', 'p'), dep('p', 'after')];
    expect(positions(tasks, deps)).toEqual({
      waves: { p: null, c: null, after: null, free: 0 },
      critical: ['free'],
    });
  });
});

describe('critical path', () => {
  test('follows the heaviest chain by size', () => {
    const tasks = [
      task('root'),
      child('a', 'root', { size: 'S' }),
      child('b', 'root', { size: 'L' }),
      child('c', 'root', { size: 'S' }),
      child('d', 'root', { size: 'M' }),
    ];
    // a→c→d = 1+1+2, b→d = 3+2: b wins.
    const deps = [dep('a', 'c'), dep('c', 'd'), dep('b', 'd')];
    expect(positions(tasks, deps).critical).toEqual(['b', 'd', 'root']);
  });

  test('finished work weighs nothing, so the path moves to what is left', () => {
    const tasks = [
      task('root'),
      child('a', 'root', { size: 'L', intent: 'done' }),
      child('b', 'root', { size: 'S' }),
      child('c', 'root', { size: 'S' }),
    ];
    const deps = [dep('a', 'c')];
    // With a done, a→c weighs 1 and b weighs 1; the tie goes to the first chain found.
    const { critical } = positions(tasks, deps);
    expect(critical).not.toContain('a');
    expect(critical).toContain('root');
  });

  test('a fully done tree has no critical path', () => {
    const tasks = [task('root', { intent: 'done' }), child('a', 'root', { intent: 'done' })];
    expect(positions(tasks, []).critical).toEqual([]);
  });

  test('each top-level tree has its own path', () => {
    const tasks = [
      task('r1'),
      child('a', 'r1', { size: 'L' }),
      child('b', 'r1', { size: 'S' }),
      task('r2'),
      child('c', 'r2', { size: 'S' }),
    ];
    expect(positions(tasks, []).critical).toEqual(['a', 'c', 'r1', 'r2']);
  });

  test('a path through a blocking parent reaches into its subtree', () => {
    const tasks = [
      task('root'),
      child('p', 'root'),
      child('p1', 'p', { size: 'L' }),
      child('p2', 'p', { size: 'S' }),
      child('q', 'root', { size: 'S' }),
    ];
    expect(positions(tasks, [dep('p', 'q')]).critical).toEqual(['p', 'p1', 'q', 'root']);
  });
});

describe('properties', () => {
  // Random forests with acyclic dependencies between leaves. Dependencies on parents can deadlock
  // through tree edges (a parent waits for its children), which the cycle test covers.
  const forest = fc.record({
    parents: fc.array(fc.option(fc.nat(), { freq: 3 }), { maxLength: 30 }),
    sizes: fc.array(fc.constantFrom('S', 'M', 'L', null), { minLength: 30, maxLength: 30 }),
    done: fc.array(fc.boolean(), { minLength: 30, maxLength: 30 }),
    deps: fc.array(fc.tuple(fc.nat(), fc.nat()), { maxLength: 40 }),
  });

  test('batches respect every tree and dependency edge', () => {
    fc.assert(
      fc.property(forest, ({ parents, sizes, done, deps }) => {
        const tasks: Task[] = [];
        parents.forEach((p, i) => {
          const parent = p === null || i === 0 ? undefined : tasks[p % i];
          tasks.push(
            task(`n${i}`, {
              parentId: parent?.id ?? null,
              size: sizes[i] ?? null,
              intent: done[i] === true ? 'done' : 'todo',
            }),
          );
        });
        const isLeaf = (x: TaskId) => !tasks.some((t) => t.parentId === x);
        const edges: TaskDep[] = [];
        for (const [a, b] of deps) {
          if (tasks.length < 2) break;
          // Blocker index below blocked index keeps the dependencies acyclic.
          const [i, j] = [a % tasks.length, b % tasks.length];
          const lo = tasks[Math.min(i, j)];
          const hi = tasks[Math.max(i, j)];
          if (lo === undefined || hi === undefined || lo === hi) continue;
          if (!isLeaf(lo.id) || !isLeaf(hi.id)) continue;
          edges.push({ blockerId: lo.id, blockedId: hi.id });
        }
        const { wave } = schedulePositions(tasks, edges);
        // No cycles here, so everything has a batch.
        expect(wave.size).toBe(tasks.length);
        const w = (x: TaskId) => wave.get(x) ?? -1;
        for (const t of tasks) {
          if (t.parentId !== null) expect(w(t.id)).toBeGreaterThanOrEqual(w(t.parentId));
        }
        for (const e of edges) expect(w(e.blockedId)).toBeGreaterThan(w(e.blockerId));
      }),
      { numRuns: 300 },
    );
  });
});
