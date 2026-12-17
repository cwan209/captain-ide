import {
  createIdGenerator,
  isLive,
  RunIdSchema,
  RunStateSchema,
  TaskIntentSchema,
  TaskSchema,
  type Task,
  type TaskId,
} from '@captain/protocol';
import fc from 'fast-check';
import { describe, expect, test } from 'vitest';
import { deriveNodes, type DeriveInput, type RunBrief } from '../src/index.ts';

const T0 = '2026-12-14T00:00:00.000Z';

const forest = fc
  .array(
    fc.record({
      parent: fc.option(fc.nat(), { freq: 3 }),
      draft: fc.boolean(),
      intent: fc.constantFrom(...TaskIntentSchema.options),
      archived: fc.boolean(),
      run: fc.option(fc.constantFrom(...RunStateSchema.options)),
      asks: fc.nat(2),
    }),
    { maxLength: 40, size: 'max' },
  )
  .chain((specs) =>
    fc.record({
      specs: fc.constant(specs),
      // Blocker index < blocked index keeps the graph acyclic, as addDep guarantees.
      deps: fc.array(fc.tuple(fc.nat(), fc.nat()), { maxLength: 60 }),
    }),
  );

function build({ specs, deps }: { specs: Spec[]; deps: [number, number][] }): DeriveInput {
  const ids = createIdGenerator();
  const tasks: Task[] = [];
  const currentRun = new Map<TaskId, RunBrief>();
  const userAsks = new Map<TaskId, number>();
  specs.forEach((s, i) => {
    const id = TaskSchema.shape.id.parse(ids.newId('task'));
    const parent = s.parent === null || i === 0 ? undefined : tasks[s.parent % i];
    tasks.push({
      id,
      parentId: parent?.id ?? null,
      ord: i,
      title: `t${i}`,
      brief: '',
      acceptance: '',
      phase: s.draft ? 'draft' : 'approved',
      archivedAt: s.archived ? T0 : null,
      intent: s.intent,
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
    });
    if (s.run !== null)
      currentRun.set(id, { id: RunIdSchema.parse(ids.newId('run')), state: s.run });
    if (s.asks > 0) userAsks.set(id, s.asks);
  });
  const edges = new Map<string, { blockerId: TaskId; blockedId: TaskId }>();
  for (const [a, b] of deps) {
    if (tasks.length < 2) break;
    const lo = Math.min(a, b) % tasks.length;
    const hi = Math.max(a, b) % tasks.length;
    const blocker = tasks[lo];
    const blocked = tasks[hi];
    if (blocker === undefined || blocked === undefined || lo === hi) continue;
    edges.set(`${lo}-${hi}`, { blockerId: blocker.id, blockedId: blocked.id });
  }
  return { tasks, deps: [...edges.values()], currentRun, userAsks };
}

interface Spec {
  parent: number | null;
  draft: boolean;
  intent: Task['intent'];
  archived: boolean;
  run: RunBrief['state'] | null;
  asks: number;
}

/** The spec written out directly, one node at a time, with no shared indexes. */
interface Expected {
  ready: boolean;
  displayState: string;
  childCount: number;
  badges: {
    total: number;
    done: number;
    running: number;
    failed: number;
    asksForUser: number;
    costUsd: number;
    costIsEstimate: boolean;
    ownCostUsd: number;
  };
}

function bruteForce(input: DeriveInput, t: Task): Expected {
  const kidsOf = (p: Task) =>
    input.tasks.filter(
      (c) => c.parentId === p.id && (p.archivedAt !== null || c.archivedAt === null),
    );
  const run = input.currentRun.get(t.id);
  const failed = run !== undefined && ['errored', 'stuck', 'interrupted'].includes(run.state);
  const active = run !== undefined && !failed && (run.state === 'queued' || isLive(run.state));
  const blockersOf = (x: Task) =>
    input.deps
      .filter((d) => d.blockedId === x.id)
      .map((d) => input.tasks.find((y) => y.id === d.blockerId));
  const ancestors: Task[] = [];
  for (let at = t.parentId; at !== null;) {
    const a = input.tasks.find((x) => x.id === at);
    if (a === undefined) break;
    ancestors.push(a);
    at = a.parentId;
  }
  const ready =
    t.phase === 'approved' &&
    t.archivedAt === null &&
    t.intent === 'todo' &&
    kidsOf(t).length === 0 &&
    [t, ...ancestors].every((x) => blockersOf(x).every((b) => b?.intent === 'done')) &&
    ancestors.every((a) => a.intent !== 'cancelled') &&
    !active;
  const display = (() => {
    if (t.archivedAt !== null) return 'archived';
    if (t.phase === 'draft') return 'draft';
    if (t.intent === 'done' || t.intent === 'cancelled') return t.intent;
    if (failed) return 'failed';
    if (active) return 'running';
    if (t.intent === 'blocked' || t.intent === 'verify') return t.intent;
    return ready ? 'ready' : 'todo';
  })();
  const descendants = (p: Task): Task[] => kidsOf(p).flatMap((c) => [c, ...descendants(c)]);
  const desc = descendants(t);
  const stateOf = (x: Task) => bruteForce(input, x).displayState;
  return {
    ready,
    displayState: display,
    childCount: kidsOf(t).length,
    badges: {
      total: desc.length,
      done: desc.filter((d) => d.intent === 'done').length,
      running: desc.filter((d) => stateOf(d) === 'running').length,
      failed: desc.filter((d) => stateOf(d) === 'failed').length,
      asksForUser: [t, ...desc].reduce((n, d) => n + (input.userAsks.get(d.id) ?? 0), 0),
      costUsd: 0,
      costIsEstimate: false,
      ownCostUsd: 0,
    },
  };
}

describe('derived state', () => {
  test('one-pass derivation matches the brute-force definition', { timeout: 60_000 }, () => {
    fc.assert(
      fc.property(forest, (f) => {
        const input = build(f);
        const nodes = deriveNodes(input);
        expect(nodes.size).toBe(input.tasks.length);
        for (const t of input.tasks) {
          const n = nodes.get(t.id);
          expect(n).toBeDefined();
          expect({
            ready: n?.ready,
            displayState: n?.displayState,
            childCount: n?.childCount,
            badges: n?.badges,
          }).toEqual(bruteForce(input, t));
          expect(n?.currentRunId).toBe(input.currentRun.get(t.id)?.id ?? null);
        }
      }),
      { numRuns: 300 },
    );
  });
});
