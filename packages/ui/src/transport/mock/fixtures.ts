import {
  shortId,
  type Ask,
  type CaptainMessage,
  type CommentThread,
  type Run,
  type Task,
  type TaskDep,
} from '@captain/protocol';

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
  /** The Captain dock: Captain's run (no task) and its message rows. */
  captain: { run: Run; messages: CaptainMessage[] } | null;
  /** Plan comment threads (§5.5); read-only in the web, so a list is all the mock needs. */
  comments?: CommentThread[];
  /** Notes on tasks' event logs, as the daemon writes them (`task.logged`, kind note). */
  notes?: { taskId: string; text: string }[];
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
    repo: null,
    isOption: false,
    noRepo: false,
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
    // A plan still in review (#162): a draft subtree under an approved task.
    task(15, 14, 'Panel layout plan', {
      phase: 'draft',
      brief: 'Lay out the side panel: tree on the left, run on the right.',
    }),
    task(16, 15, 'Panel shell', {
      phase: 'draft',
      brief: 'An empty panel that docks right.',
      acceptance: 'Opens and closes with the shortcut.',
      size: 'S',
      model: 'sonnet',
    }),
    task(17, 15, 'Tree in the panel', {
      phase: 'draft',
      brief: 'The task tree, read-only.',
      acceptance: 'Shows the selected task tree.',
      size: 'M',
    }),
  ];

  const deps: TaskDep[] = [
    { blockerId: tid(2), blockedId: tid(3) },
    { blockerId: tid(2), blockedId: tid(4) },
    { blockerId: tid(1), blockedId: tid(14) },
    { blockerId: tid(16), blockedId: tid(17) },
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
    // A plan check of the draft (#109): a headless verifier, its log stream-json.
    run(8, 15, {
      role: 'verifier',
      model: 'haiku',
      effort: null,
      costUsd: 0.034,
      costIsEstimate: false,
      ctxTokens: null,
      ctxWindow: null,
      ctxPct: null,
      diffStat: null,
      lastSignal: null,
      lastSignalAt: null,
    }),
  ];
  const notes = [{ taskId: tid(15), text: `plan check started (haiku, run ${shortId(rid(8))})` }];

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
      closedBy: null,
      closeReason: null,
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
      closedBy: null,
      closeReason: null,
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
      closedBy: null,
      closeReason: null,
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
      closedBy: null,
      closeReason: null,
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
      closedBy: 'user',
      closeReason: null,
    },
  ];

  // One open question on the draft plan, so Approve says it is approving over it.
  const comments: CommentThread[] = [
    {
      id: fixtureId('ct', 1) as CommentThread['id'],
      taskId: tid(16),
      rootId: tid(14),
      field: 'brief',
      quote: 'docks right',
      prefix: 'An empty panel that ',
      suffix: '.',
      state: 'open',
      label: null,
      anchor: { start: 20, end: 31 },
      comments: [
        {
          id: fixtureId('c', 1) as CommentThread['comments'][number]['id'],
          threadId: fixtureId('ct', 1) as CommentThread['id'],
          author: 'user',
          body: 'Left as well?',
          createdAt: at(200),
        },
      ],
      createdAt: at(200),
      updatedAt: at(200),
    },
  ];

  return { tasks, deps, runs, asks, captain: captainFixture(), comments, notes };
}

/** A morning in the dock: the person's turns, an agent turn folded, one `captain say`. */
function captainFixture(): { run: Run; messages: CaptainMessage[] } {
  const run: Run = {
    ...runFixture(),
    id: rid(40),
    taskId: null,
    role: 'captain',
    model: 'opus',
    effort: null,
    cwd: '/Users/you/repos/captain-ide',
    sessionRef: '6f1d2c3b-0000-4000-8000-0000000000c0',
    state: 'idle',
    lastSignal: 'stream:result',
    costUsd: 1.84,
    costIsEstimate: false,
    ctxTokens: 124_000,
    ctxWindow: 200_000,
    ctxPct: 62,
    diffStat: null,
    exitCode: null,
    endedAt: null,
  };
  let n = 0;
  const m = (
    turn: number,
    origin: CaptainMessage['origin'],
    kind: CaptainMessage['kind'],
    body: string,
    ok: boolean | null = null,
  ): CaptainMessage => {
    n += 1;
    return {
      id: fixtureId('m', n) as CaptainMessage['id'],
      runId: run.id,
      turnId: `turn-${String(turn)}`,
      origin,
      kind,
      body,
      ok: kind === 'tool_call' ? (ok ?? true) : null,
      createdAt: at(120 + n),
    };
  };
  const messages: CaptainMessage[] = [
    m(1, 'system', 'event', `Captain started (${rid(40).slice(-8)}, opus)`),
    m(2, 'user', 'user_text', 'What is blocked right now?'),
    m(2, 'user', 'tool_call', 'Bash: capi task tree --json'),
    m(2, 'user', 'tool_call', 'Bash: capi ask list --state open --json'),
    m(
      2,
      'user',
      'assistant_text',
      'Two things: codex-cost waits on your answer, and rename-keeps-links failed verification (3/5 backlinks). Everything else is moving.',
    ),
    m(
      3,
      'agent',
      'user_text',
      'Run 3c1e9a07 (worker on task "codex-spawn") ended: exited (exit 0).',
    ),
    m(3, 'agent', 'tool_call', 'Bash: capi task get t_codex --json'),
    m(3, 'agent', 'assistant_text', 'codex-spawn is in verify; started the verifier.'),
    m(
      3,
      'captain_say',
      'assistant_text',
      'codex-spawn finished and is being verified. Nothing needed from you yet.',
    ),
    m(4, 'user', 'user_text', 'Hold the side panel until adapters is done.'),
    m(4, 'user', 'tool_call', 'Bash: capi task set t_side --intent blocked', false),
    m(4, 'user', 'tool_call', 'Bash: capi task set t_side --intent blocked --expect-version 3'),
    m(4, 'user', 'assistant_text', 'Done: side panel is **blocked** until `adapters` lands.'),
  ];
  return { run, messages };
}

function runFixture(): Run {
  return run(40, 1);
}
