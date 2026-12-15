import type { Ask, Run, Task, TaskDep } from '@captain/protocol';

/**
 * Fake data for developing the UI without a daemon. Shaped like Captain's own backlog so the
 * screens look like real use. Validated against the protocol schemas in test/mock.test.ts, so a
 * protocol change that breaks the shapes fails there and not on screen.
 */
export interface Fixtures {
  tasks: Task[];
  deps: TaskDep[];
  runs: Run[];
  asks: Ask[];
}

/**
 * Deterministic, valid UUIDv7-shaped ids. The tail (the part people see, see shortId) is scrambled
 * from n so fixture ids look like real ones; multiplying by an odd constant mod 2^32 keeps them unique.
 */
export function fixtureId<P extends string>(prefix: P, n: number): `${P}_${string}` {
  const tail = (Math.imul(n + prefix.charCodeAt(0) * 256, 0x9e3779b1) >>> 0)
    .toString(16)
    .padStart(8, '0');
  return `${prefix}_019b1c2e00007000800000${n.toString(16).padStart(2, '0')}${tail}`;
}

const T0 = Date.parse('2026-12-14T08:00:00.000Z');
/** Minutes after the fixture epoch, as a protocol timestamp. */
export const at = (minutes: number): string => new Date(T0 + minutes * 60_000).toISOString();

const tid = (n: number) => fixtureId('t', n) as Task['id'];
const rid = (n: number) => fixtureId('r', n) as Run['id'];

function task(n: number, parent: number | null, title: string, over: Partial<Task> = {}): Task {
  return {
    id: tid(n),
    parentId: parent === null ? null : tid(parent),
    ord: n,
    title,
    brief: '',
    acceptance: '',
    phase: 'approved',
    intent: 'todo',
    archivedAt: null,
    model: null,
    effort: null,
    size: null,
    leaderRunId: null,
    pickedRunId: null,
    version: 1,
    createdAt: at(n),
    updatedAt: at(n + 30),
    ...over,
  };
}

function run(n: number, taskN: number, over: Partial<Run> = {}): Run {
  return {
    id: rid(n),
    taskId: tid(taskN),
    role: 'worker',
    adapter: 'claude-code',
    model: 'opus',
    effort: 'high',
    cwd: `/Users/you/repos/captain-ide/.captain/worktrees/${fixtureId('t', taskN).slice(-8)}`,
    sessionRef: null,
    resumedFrom: null,
    state: 'exited',
    confidence: 'certain',
    takenOver: false,
    lastSignal: 'Stop',
    lastSignalAt: at(n * 10 + 40),
    tokensIn: 180_000 + n * 9_000,
    tokensOut: 21_000 + n * 1_300,
    costUsd: 0.4 + n * 0.37,
    costIsEstimate: true,
    ctxTokens: 82_000,
    ctxWindow: 200_000,
    ctxPct: 41,
    diffStat: '+212 -18',
    exitCode: 0,
    createdAt: at(n * 10),
    startedAt: at(n * 10 + 1),
    endedAt: at(n * 10 + 40),
    ...over,
  };
}

export function defaultFixtures(): Fixtures {
  const tasks: Task[] = [
    task(1, null, 'Model-agnostic agent adapters', {
      brief:
        'Put every agent behind the adapter contract so Captain can spawn, message and stop Claude Code today and other CLIs later.',
      acceptance: 'Claude adapter passes the contract tests; a second adapter compiles against it.',
      model: 'opus',
      effort: 'high',
      size: 'L',
      leaderRunId: rid(1),
    }),
    task(2, 1, 'Adapter contract and fixtures', { intent: 'done', model: 'sonnet' }),
    task(3, 1, 'Claude Code adapter', {
      intent: 'done',
      model: 'opus',
      pickedRunId: rid(2),
    }),
    task(4, 1, 'Codex adapter', {
      brief:
        'Implement the adapter contract for the Codex CLI so Captain can spawn and compare Codex runs next to Claude runs.',
      acceptance:
        'spawn / send / status / kill conform; cost() returns a number or null with a reason; kill leaves no orphan process.',
      model: 'opus',
      effort: 'high',
      size: 'M',
    }),
    task(5, 1, 'Cost estimates for interactive runs', { model: 'sonnet', size: 'S' }),

    task(6, null, 'Split task definition from runs', {
      brief: 'One task, many runs: rerun the same frozen brief across models and effort levels.',
      model: 'opus',
      size: 'M',
      intent: 'verify',
    }),
    task(7, 6, 'Runs table in task detail', { intent: 'verify', model: 'sonnet' }),
    task(8, 6, 'Pick a run as the result', { model: 'sonnet' }),

    task(9, null, 'Wiki ↔ task backlinks + superseded', {
      brief: 'Every wiki page links to its tasks and back; superseded pages stay searchable.',
      model: 'sonnet',
      size: 'M',
    }),
    task(10, 9, 'Rename keeps links', { model: 'sonnet' }),
    task(11, 9, 'Superseded banner', { intent: 'done', model: 'haiku' }),
    task(12, 9, 'FTS over wiki pages', { model: 'sonnet' }),

    task(13, null, 'Digest + checkpoint every 2h', {
      intent: 'done',
      model: 'sonnet',
      brief: 'Captain writes a digest and a checkpoint every two hours of activity.',
    }),
    task(14, null, 'Side panel UI', {
      intent: 'blocked',
      brief: 'Parked until adapters land.',
      model: 'sonnet',
    }),
  ];

  const deps: TaskDep[] = [
    { blockerId: tid(2), blockedId: tid(3) },
    { blockerId: tid(2), blockedId: tid(4) },
    { blockerId: tid(1), blockedId: tid(14) },
  ];

  const runs: Run[] = [
    run(1, 1, { role: 'leader', state: 'idle', endedAt: null, exitCode: null, lastSignal: 'Stop' }),
    run(2, 3, { model: 'opus', diffStat: '+418 -22' }),
    run(3, 4, { model: 'codex', effort: 'medium', state: 'exited', costUsd: 0.25 }),
    run(4, 4, {
      model: 'opus',
      effort: 'high',
      state: 'working',
      endedAt: null,
      exitCode: null,
      lastSignal: 'PostToolUse',
      ctxPct: 41,
    }),
    run(5, 7, { model: 'sonnet', state: 'exited' }),
    run(6, 10, {
      model: 'sonnet',
      state: 'errored',
      exitCode: 1,
      lastSignal: 'StopFailure',
      diffStat: '+40 -3',
    }),
    run(7, 12, {
      model: 'sonnet',
      state: 'working',
      endedAt: null,
      exitCode: null,
      lastSignal: 'PreToolUse',
    }),
  ];

  const asks: Ask[] = [
    {
      id: fixtureId('a', 9) as Ask['id'],
      taskId: tid(4),
      runId: rid(4),
      kind: 'permission',
      routeTo: 'user',
      author: 'system',
      body: 'Bash: pnpm add -D @vitest/coverage-v8',
      answer: null,
      decisionWikiId: null,
      state: 'open',
      createdAt: at(60),
      answeredAt: null,
    },
    {
      id: fixtureId('a', 1) as Ask['id'],
      taskId: tid(4),
      runId: rid(4),
      kind: 'question',
      routeTo: 'user',
      author: `run:${rid(4)}`,
      body: 'Codex CLI exposes no cost. Estimate from token counts and mark it as an estimate, or leave cost empty for Codex runs?',
      answer: null,
      decisionWikiId: null,
      state: 'open',
      createdAt: at(300),
      answeredAt: null,
    },
    {
      id: fixtureId('a', 2) as Ask['id'],
      taskId: tid(5),
      runId: null,
      kind: 'question',
      routeTo: 'user',
      author: `run:${rid(1)}`,
      body: 'Should interactive-run cost come from statusLine totals or be recomputed from tokens with the price table?',
      answer: null,
      decisionWikiId: null,
      state: 'open',
      createdAt: at(320),
      answeredAt: null,
    },
    {
      id: fixtureId('a', 3) as Ask['id'],
      taskId: tid(10),
      runId: rid(6),
      kind: 'verify_fail',
      routeTo: 'user',
      author: 'system',
      body: 'Verifier FAIL: rename drops 3 of 5 backlinks. Retry once more as is, or widen scope to store links by id instead of path?',
      answer: null,
      decisionWikiId: null,
      state: 'open',
      createdAt: at(330),
      answeredAt: null,
    },
    {
      id: fixtureId('a', 4) as Ask['id'],
      taskId: tid(3),
      runId: rid(2),
      kind: 'question',
      routeTo: 'user',
      author: `run:${rid(2)}`,
      body: 'Write per-run settings into the worktree or into ~/.captain/runs?',
      answer: 'Into ~/.captain/runs, never into the repo.',
      decisionWikiId: null,
      state: 'answered',
      createdAt: at(120),
      answeredAt: at(125),
    },
  ];

  return { tasks, deps, runs, asks };
}
