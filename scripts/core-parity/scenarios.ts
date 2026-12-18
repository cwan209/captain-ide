// Hand-written parity scenarios: every core command and query, the paths their fixes care about,
// and the error paths. `$<step>.<path>` names an earlier step's result (see record.ts).
import type { Step } from './record.ts';

const T = (title: string, extra: Record<string, unknown> = {}): Step => ({
  op: 'cmd:tasks.create',
  params: { title, ...extra },
});

const run = (taskId: string, role: string, extra: Record<string, unknown> = {}): Step => ({
  op: 'cmd:runs.create',
  params: {
    taskId,
    role,
    adapter: 'claude-code',
    model: 'opus',
    cwd: '/w',
    runToken: `tok-${taskId}-${role}-0123456789abcdef`,
    logPath: `/logs/${role}`,
    ...extra,
  },
});

export const handWritten: Record<string, Step[]> = {
  tasks: [
    T('Build login', { brief: 'Users sign in.', acceptance: 'Tests pass.', model: 'opus' }), // 0
    T('Form', { parentId: '$0.task.id', size: 'S' }), // 1
    T('API', { parentId: '$0.task.id', effort: 'high' }), // 2
    T('Docs first', { parentId: '$0.task.id', before: '$1.task.id' }), // 3
    {
      op: 'cmd:tasks.update',
      params: { id: '$1.task.id', expectVersion: 0, patch: { intent: 'verify', brief: 'A form' } },
    }, // 4
    {
      op: 'cmd:tasks.update',
      params: { id: '$1.task.id', expectVersion: 0, patch: { title: 'stale' } },
    }, // 5 conflict
    { op: 'cmd:tasks.addDep', params: { blockerId: '$2.task.id', blockedId: '$1.task.id' } }, // 6
    { op: 'cmd:tasks.addDep', params: { blockerId: '$1.task.id', blockedId: '$2.task.id' } }, // 7 cycle
    { op: 'cmd:tasks.addDep', params: { blockerId: '$1.task.id', blockedId: '$1.task.id' } }, // 8 self
    { op: 'cmd:tasks.log', params: { id: '$1.task.id', kind: 'note', text: 'started' } }, // 9
    { op: 'cmd:tasks.log', params: { id: '$1.task.id', kind: 'evidence', text: '42 tests pass' } }, // 10
    { op: 'q:tasks.get', params: [{ id: '$1.task.id' }] },
    { op: 'q:tasks.tree', params: [{}] },
    { op: 'q:tasks.tree', params: [{ rootId: '$0.task.id', depth: 1 }] },
    { op: 'q:tasks.brief', params: [{ id: '$1.task.id' }] },
    { op: 'q:tasks.history', params: [{ id: '$1.task.id' }] },
    { op: 'q:tasks.history', params: [{ id: '$1.task.id', limit: 2 }] },
    { op: 'q:tasks.nodes' },
    { op: 'q:tasks.depth', params: ['$1.task.id'] },
    T('Other tree'), // 19
    {
      op: 'cmd:tasks.move',
      params: { id: '$2.task.id', expectVersion: 0, newParentId: '$19.task.id' },
    }, // 20
    {
      op: 'cmd:tasks.move',
      params: { id: '$0.task.id', expectVersion: 0, newParentId: '$1.task.id' },
    }, // 21 into own subtree
    {
      op: 'cmd:tasks.move',
      params: {
        id: '$3.task.id',
        expectVersion: 0,
        newParentId: '$0.task.id',
        before: '$1.task.id',
      },
    },
    { op: 'cmd:tasks.move', params: { id: '$3.task.id', expectVersion: 1, newParentId: null } },
    { op: 'cmd:tasks.removeDep', params: { blockerId: '$2.task.id', blockedId: '$1.task.id' } },
    { op: 'cmd:tasks.removeDep', params: { blockerId: '$2.task.id', blockedId: '$1.task.id' } },
    { op: 'q:tasks.get', params: [{ id: 't_0000' }] }, // ambiguous prefix
    { op: 'q:tasks.get', params: [{ id: 't_ffff' }] }, // unknown
    { op: 'q:tasks.get', params: [{ id: 'r_1' }] }, // wrong kind
    {
      op: 'cmd:tasks.update',
      params: { id: '$0.task.id', expectVersion: 0, patch: { repo: 'app' } },
    },
    {
      op: 'cmd:tasks.update',
      params: { id: '$1.task.id', expectVersion: 1, patch: { repo: 'app' } },
    }, // not top-level
    {
      op: 'cmd:tasks.update',
      params: { id: '$0.task.id', expectVersion: 1, patch: { noRepo: true } },
    },
    T('Repo child', { parentId: '$0.task.id', repo: 'app' }),
    T('No repo child', { parentId: '$0.task.id', noRepo: true }),
    T('Top with repo', { repo: 'svc' }),
    { op: 'cmd:tasks.archive', params: { id: '$0.task.id' } },
    { op: 'q:tasks.tree', params: [{ includeArchived: true }] },
    { op: 'cmd:tasks.unarchive', params: { id: '$0.task.id' } },
    { op: 'cmd:tasks.delete', params: { id: '$19.task.id' }, dryRun: true },
    { op: 'cmd:tasks.delete', params: { id: '$19.task.id' } },
    { op: 'q:tasks.nodes' },
    { op: 'q:events.read', params: [{ since: 0, limit: 1000 }] },
    { op: 'q:events.lastSeq' },
    { op: 'q:events.tail', params: [{ limit: 5 }] },
    { op: 'q:events.creatorOf', params: ['task', '$0.task.id'] },
    { op: 'q:events.countBy', params: ['task.created', 'user'] },
  ],

  plans: [
    T('Plan me', { phase: 'draft', brief: 'Big job' }), // 0
    T('Step A', { parentId: '$0.task.id', acceptance: 'A works' }), // 1
    T('Step B', { parentId: '$0.task.id', size: 'L' }), // 2
    { op: 'cmd:tasks.addDep', params: { blockerId: '$1.task.id', blockedId: '$2.task.id' } },
    {
      op: 'cmd:plans.setProse',
      params: { id: '$0.task.id', prose: '# Why\n\nBecause.', expectVersion: 0 },
    }, // 4
    { op: 'cmd:plans.setProse', params: { id: '$0.task.id', prose: 'stale', expectVersion: 0 } },
    {
      op: 'cmd:plans.setProse',
      params: { id: '$0.task.id', prose: '# Why\n\nBecause it is.', expectVersion: 1 },
    },
    { op: 'q:plans.get', params: [{ id: '$0.task.id' }] },
    { op: 'q:tasks.brief', params: [{ id: '$2.task.id' }] },
    { op: 'cmd:plans.approve', params: { id: '$0.task.id', expectVersion: 9 } },
    { op: 'cmd:plans.approve', params: { id: '$0.task.id', expectVersion: 0 } }, // 10
    { op: 'cmd:plans.approve', params: { id: '$0.task.id', expectVersion: 1 } },
    { op: 'q:events.approvedFromDraft', params: ['$0.task.id'] },
    { op: 'q:events.countApprovedCreatedSince', params: ['user', '2026-12-17T00:00:00.000Z'] },
    T('Choose', { phase: 'draft' }), // 14
    T('Option A', { parentId: '$14.task.id', option: true }), // 15
    T('Option B', { parentId: '$14.task.id', option: true }), // 16
    T('A1', { parentId: '$15.task.id' }),
    T('A2', { parentId: '$15.task.id' }),
    T('B1', { parentId: '$16.task.id' }),
    T('Not an option', { parentId: '$14.task.id' }),
    { op: 'q:plans.get', params: [{ id: '$14.task.id' }] },
    { op: 'cmd:plans.pick', params: { id: '$20.task.id', expectVersion: 0 } },
    { op: 'cmd:plans.pick', params: { id: '$15.task.id', expectVersion: 0 } },
    { op: 'q:tasks.tree', params: [{ rootId: '$14.task.id' }] },
    { op: 'cmd:plans.approve', params: { id: '$14.task.id', expectVersion: 0 } },
    { op: 'q:tasks.tree', params: [{}] },
  ],

  runs: [
    T('Work'), // 0
    run('$0.task.id', 'worker', { sessionRef: 'sess-1' }), // 1
    {
      op: 'cmd:runs.started',
      params: {
        id: '$1.run.id',
        pid: 100,
        pgid: 100,
        sid: 100,
        pidStart: 'Fri Dec 18 00:00:01 2026',
        daemonEpoch: 1,
      },
    },
    {
      op: 'cmd:runs.transition',
      params: {
        id: '$1.run.id',
        to: 'working',
        confidence: 'certain',
        signal: 'hook:UserPromptSubmit',
      },
    },
    { op: 'cmd:runs.transition', params: { id: '$1.run.id', to: 'queued', confidence: 'certain' } }, // illegal
    {
      op: 'cmd:runs.usage',
      params: {
        id: '$1.run.id',
        tokensIn: 10,
        tokensOut: 5,
        costUsd: 0.25,
        ctxTokens: 1000,
        ctxWindow: 200000,
        ctxPct: 0.5,
      },
    },
    { op: 'cmd:runs.usage', params: { id: '$1.run.id', costUsd: 0.75, costIsEstimate: true } },
    {
      op: 'cmd:runs.touch',
      params: { id: '$1.run.id', signal: 'hook:Stop', outputAt: '2026-12-18T00:00:07.000Z' },
    },
    { op: 'cmd:runs.update', params: { id: '$1.run.id', diffStat: '+1 -2' } },
    { op: 'cmd:tasks.setLeader', params: { id: '$0.task.id', runId: '$1.run.id' } },
    {
      op: 'cmd:runs.transition',
      params: { id: '$1.run.id', to: 'exited', confidence: 'certain', exitCode: 0 },
    }, // 10
    { op: 'cmd:runs.update', params: { id: '$1.run.id', takenOver: true } },
    run('$0.task.id', 'worker', {
      sessionRef: 'sess-1',
      resumedFrom: '$1.run.id',
      runToken: 'tok-resumed-0123456789abcdef',
    }), // 12
    { op: 'cmd:runs.usage', params: { id: '$12.run.id', costUsd: 1.0 } },
    { op: 'cmd:runs.usage', params: { id: '$12.run.id', costUsd: 1.5 } },
    run('$0.task.id', 'verifier', {
      purpose: 'plan_check',
      runToken: 'tok-verifier-0123456789abcdef',
    }), // 15
    {
      op: 'cmd:runs.create',
      params: {
        taskId: null,
        role: 'captain',
        adapter: 'claude-code',
        model: 'opus',
        cwd: '/w',
        runToken: 'tok-captain-0123456789abcdef',
        logPath: '/l/c',
      },
    }, // 16
    { op: 'cmd:runs.usage', params: { id: '$16.run.id', costUsd: 2 } },
    { op: 'q:runs.get', params: [{ id: '$1.run.id' }] },
    { op: 'q:runs.list', params: [{}] },
    { op: 'q:runs.list', params: [{ taskId: '$0.task.id', live: true }] },
    { op: 'q:runs.list', params: [{ states: ['exited'], limit: 1 }] },
    { op: 'q:runs.cost', params: [{}] },
    { op: 'q:runs.cost', params: [{ taskId: '$0.task.id' }] },
    { op: 'q:runs.active' },
    { op: 'q:runs.byToken', params: ['tok-resumed-0123456789abcdef'] },
    { op: 'q:runs.byToken', params: ['nope'] },
    { op: 'q:runs.record', params: ['$1.run.id'] },
    { op: 'q:tasks.tree', params: [{}] },
    { op: 'q:tasks.brief', params: [{ id: '$0.task.id' }] },
    { op: 'cmd:tasks.archive', params: { id: '$0.task.id' } }, // live runs
    { op: 'cmd:tasks.archive', params: { id: '$0.task.id', stopRuns: true } },
    { op: 'q:cleanup.pending' },
    { op: 'cmd:tasks.delete', params: { id: '$0.task.id' } },
    { op: 'cmd:tasks.delete', params: { id: '$0.task.id', deleteBranches: ['captain/work'] } },
    { op: 'q:cleanup.pending' },
  ],

  asks: [
    T('Asking'), // 0
    run('$0.task.id', 'leader'), // 1
    run('$0.task.id', 'worker', { runToken: 'tok-worker-0123456789abcdef' }), // 2
    {
      op: 'cmd:asks.create',
      params: {
        body: 'Which DB?',
        taskId: '$0.task.id',
        runId: '$2.run.id',
        routeTo: 'leader:$1.run.id',
      },
      actor: 'run:$2.run.id',
    }, // 3
    {
      op: 'cmd:asks.create',
      params: {
        body: 'May I run rm?',
        taskId: '$0.task.id',
        runId: '$2.run.id',
        kind: 'permission',
        requestId: 'req-1',
      },
    }, // 4
    {
      op: 'cmd:asks.create',
      params: { body: 'Stuck', taskId: '$0.task.id', runId: '$2.run.id', kind: 'stuck' },
    }, // 5
    { op: 'cmd:asks.create', params: { body: 'Loose one' } }, // 6
    { op: 'q:asks.list', params: [{}] },
    { op: 'q:asks.list', params: [{ state: 'open', taskId: '$0.task.id', limit: 2 }] },
    { op: 'q:asks.trees', params: [{}] },
    { op: 'q:asks.trees', params: [{ routeTo: 'user' }] },
    { op: 'q:asks.openPermission', params: [{ runId: '$2.run.id', requestId: 'req-1' }] },
    { op: 'q:asks.openPermissionsOfRun', params: ['$2.run.id'] },
    { op: 'q:asks.openOfRun', params: ['$2.run.id'] },
    { op: 'q:asks.openStuckOfRun', params: ['$2.run.id'] },
    { op: 'cmd:asks.decide', params: { id: '$3.ask.id', decision: 'allow' } }, // not permission
    { op: 'cmd:asks.decide', params: { id: '$4.ask.id', decision: 'deny', message: 'no' } },
    { op: 'cmd:asks.answer', params: { id: '$3.ask.id', text: 'SQLite' } },
    { op: 'cmd:asks.answer', params: { id: '$3.ask.id', text: 'again' } },
    {
      op: 'cmd:asks.route',
      params: { id: '$5.ask.id', routeTo: 'captain', reason: 'leader gone' },
    },
    { op: 'cmd:asks.reroute', params: { from: 'captain', to: 'user', reason: 'captain down' } },
    { op: 'cmd:asks.dismiss', params: { id: '$6.ask.id', reason: 'old' } },
    { op: 'cmd:asks.dismiss', params: { id: '$6.ask.id' } },
    { op: 'q:asks.get', params: ['$5.ask.id'] },
    { op: 'q:tasks.tree', params: [{}] },
    { op: 'cmd:runs.transition', params: { id: '$2.run.id', to: 'killed', confidence: 'certain' } },
    { op: 'q:asks.list', params: [{ state: 'dismissed' }] },
  ],

  captain: [
    {
      op: 'cmd:runs.create',
      params: {
        taskId: null,
        role: 'captain',
        adapter: 'claude-code',
        model: 'opus',
        cwd: '/w',
        sessionRef: 's-c',
        runToken: 'tok-captain-0123456789abcdef',
        logPath: '/l/c',
      },
    }, // 0
    {
      op: 'cmd:captain.addMessage',
      params: {
        runId: '$0.run.id',
        turnId: 'turn-1',
        origin: 'user',
        kind: 'user_text',
        body: 'hi',
      },
    },
    {
      op: 'cmd:captain.addMessage',
      params: {
        runId: '$0.run.id',
        turnId: 'turn-1',
        origin: 'agent',
        kind: 'assistant_text',
        body: 'hello',
        ok: true,
      },
    },
    {
      op: 'cmd:captain.checkpoint',
      params: { runId: '$0.run.id', note: 'n', digest: 'd', rotate: false },
    },
    {
      op: 'cmd:captain.checkpoint',
      params: { runId: null, note: 'n2', digest: 'd2', rotate: true },
    },
    { op: 'q:captain.history', params: [{}] },
    { op: 'q:captain.history', params: [{ limit: 1 }] },
    { op: 'q:captain.latestRun' },
    { op: 'q:captain.resumableRun' },
    { op: 'q:captain.latestCheckpoint' },
    { op: 'cmd:runs.transition', params: { id: '$0.run.id', to: 'exited', confidence: 'certain' } },
    { op: 'q:captain.resumableRun' },
    { op: 'q:runs.cost', params: [{}] },
  ],

  comments: [
    T('Commented', {
      brief: 'Use Postgres. Use Postgres twice.',
      acceptance: 'It runs — fast 🚀 here',
    }), // 0
    {
      op: 'cmd:comments.add',
      params: { taskId: '$0.task.id', field: 'acceptance', quote: 'fast 🚀', body: 'how fast?' },
    }, // 1
    {
      op: 'cmd:comments.add',
      params: { taskId: '$0.task.id', field: 'brief', quote: 'Use Postgres', body: 'which?' },
    }, // ambiguous
    {
      op: 'cmd:comments.add',
      params: {
        taskId: '$0.task.id',
        field: 'brief',
        quote: 'Use Postgres',
        suffix: ' twice',
        body: 'this one',
      },
    }, // 3
    {
      op: 'cmd:comments.add',
      params: { taskId: '$0.task.id', field: 'brief', quote: 'MySQL', body: 'nope' },
    },
    {
      op: 'cmd:comments.add',
      params: { taskId: '$0.task.id', field: 'node', body: 'whole task', label: 'plan-check' },
      actor: 'captain',
    }, // 5
    { op: 'cmd:comments.reply', params: { threadId: '$1.thread.id', body: 'sub-second' } },
    { op: 'cmd:comments.resolve', params: { threadId: '$1.thread.id' } },
    { op: 'cmd:comments.reopen', params: { threadId: '$1.thread.id' } },
    {
      op: 'cmd:tasks.update',
      params: { id: '$0.task.id', expectVersion: 0, patch: { brief: 'Use SQLite.' } },
    },
    { op: 'q:comments.list', params: [{ taskId: '$0.task.id' }] },
    { op: 'q:comments.list', params: [{ rootId: '$0.task.id', state: 'open' }] },
    { op: 'q:comments.get', params: ['$3.thread.id'] },
    { op: 'q:comments.get', params: ['ct_00000000000000000000000000000000'] },
    { op: 'q:comments.taskOfThread', params: ['$1.thread.id'] },
    { op: 'q:tasks.tree', params: [{}] },
    { op: 'q:tasks.history', params: [{ id: '$0.task.id' }] },
  ],

  misc: [
    T('Verified'), // 0
    run('$0.task.id', 'verifier'), // 1
    {
      op: 'cmd:verdicts.record',
      params: {
        taskId: '$0.task.id',
        runId: null,
        verifierRunId: null,
        stage: 'commands',
        result: 'fail',
        passed: 3,
        total: 5,
        summary: '2 failed',
      },
    },
    {
      op: 'cmd:verdicts.record',
      params: {
        taskId: '$0.task.id',
        runId: null,
        verifierRunId: '$1.run.id',
        stage: 'verifier',
        result: 'pass',
        summary: 'ok',
      },
    },
    { op: 'q:verdicts.list', params: ['$0.task.id'] },
    {
      op: 'cmd:worktrees.record',
      params: {
        taskId: '$0.task.id',
        repo: '/r',
        path: '/r/.wt/x',
        branch: 'captain/x',
        baseSha: 'abc',
      },
    },
    {
      op: 'cmd:worktrees.recordCommits',
      params: { taskId: '$0.task.id', runId: '$1.run.id', shas: ['s1', 's2'] },
    },
    {
      op: 'cmd:worktrees.recordCommits',
      params: { taskId: '$0.task.id', runId: null, shas: ['s2', 's3'] },
    },
    { op: 'cmd:worktrees.markMerged', params: { taskId: '$0.task.id', mergedSha: 'm1' } },
    { op: 'cmd:worktrees.markMerged', params: { taskId: '$0.task.id', mergedSha: 'm1' } },
    { op: 'q:worktrees.forTask', params: ['$0.task.id'] },
    { op: 'q:worktrees.inSubtree', params: ['$0.task.id'] },
    { op: 'q:worktrees.all' },
    { op: 'q:worktrees.commits', params: ['$0.task.id'] },
    { op: 'cmd:worktrees.markRemoved', params: { taskId: '$0.task.id' } },
    { op: 'cmd:worktrees.markRemoved', params: { taskId: '$0.task.id' } },
    {
      op: 'cmd:tasks.update',
      params: { id: '$0.task.id', expectVersion: 0, patch: { repo: 'other' } },
    },
    { op: 'q:tasks.tree', params: [{}] },
    { op: 'cmd:meta.startDaemon', params: { version: '2.0.0' } },
    { op: 'cmd:meta.startDaemon', params: { version: '2.0.0' } },
    { op: 'cmd:meta.cleanExit', params: { epoch: 2 } },
    { op: 'cmd:meta.startDaemon', params: { version: '2.0.1' } },
    { op: 'cmd:tasks.log', params: { id: '$0.task.id', kind: 'note', text: 'keyed' }, key: 'k-1' }, // 22
    { op: 'cmd:tasks.log', params: { id: '$0.task.id', kind: 'note', text: 'keyed' }, key: 'k-1' }, // replay
    { op: 'cmd:tasks.log', params: { id: '$0.task.id', kind: 'note', text: 'other' }, key: 'k-1' }, // mismatch
    { op: 'cmd:tasks.create', params: { title: 'Dry' }, dryRun: true },
    { op: 'cmd:meta.pruneIdempotency', params: { olderThan: '2026-12-18T00:00:23.000Z' } },
    {
      op: 'cmd:tasks.create',
      params: { title: 'Keyed', parentId: '$0.task.id', size: 'M' },
      key: 'k-2',
    },
    {
      op: 'cmd:tasks.create',
      params: { title: 'Keyed', parentId: '$0.task.id', size: 'M' },
      key: 'k-2',
    },
    {
      op: 'cmd:runs.create',
      params: {
        taskId: '$0.task.id',
        role: 'worker',
        adapter: 'claude-code',
        model: 'opus',
        cwd: '/w',
        runToken: 'tok-keyed-0123456789abcdef',
        logPath: '/l/k',
      },
      key: 'k-3',
    },
    { op: 'cmd:tasks.archive', params: { id: '$0.task.id', stopRuns: true }, key: 'k-4' },
    { op: 'cmd:tasks.archive', params: { id: '$27.task.id', stopRuns: true }, key: 'k-5' }, // extra field, hashed as sent
    { op: 'cmd:tasks.archive', params: { id: '$0.task.id', force: true } },
    { op: 'q:cleanup.pending' },
  ],

  sources: [
    T('Watched'), // 0
    {
      op: 'cmd:sources.add',
      params: {
        name: 'gh-mine',
        kind: 'github-pr',
        config: { repo: 'a/b' },
        watch: ['x'],
        intervalSec: 60,
      },
    }, // 1
    { op: 'cmd:sources.add', params: { name: 'gh-mine', kind: 'github-pr' } }, // dup
    { op: 'cmd:sources.set', params: { source: 'gh-mine', enabled: false, intervalSec: 120 } },
    {
      op: 'cmd:sources.observe',
      params: {
        source: 'gh-mine',
        items: [{ key: 'pr/1', snapshot: { state: 'open' }, version: 'v1' }],
        changes: [
          {
            itemKey: 'pr/1',
            change: {
              kind: 'ci_failed',
              observationKey: 'ci_failed@a',
              summary: 'CI failed',
              data: { sha: 'a' },
            },
          },
        ],
      },
    },
    {
      op: 'cmd:sources.observe',
      params: {
        source: 'gh-mine',
        items: [
          { key: 'pr/1', snapshot: { state: 'open', n: 2 } },
          { key: 'pr/2', snapshot: {} },
        ],
        changes: [
          {
            itemKey: 'pr/1',
            change: {
              kind: 'ci_failed',
              observationKey: 'ci_failed@a',
              summary: 'CI failed',
              data: {},
            },
          },
          {
            itemKey: 'pr/1',
            change: {
              kind: 'comment',
              observationKey: 'c@1',
              summary: 'New comment',
              data: { n: 1 },
            },
          },
        ],
      },
    },
    {
      op: 'cmd:sources.pollFailed',
      params: { source: 'gh-mine', error: 'rate limited', state: 'backoff' },
    },
    {
      op: 'cmd:sources.addWatch',
      params: {
        taskId: '$0.task.id',
        source: 'gh-mine',
        match: { kind: { eq: 'comment' }, any: [{ 'data.n': { in: [1, 2] } }] },
        actions: [{ do: 'ask_user' }, { do: 'notify' }],
        until: 'task_closed',
      },
    }, // 7
    {
      op: 'cmd:sources.addWatch',
      params: { match: { kind: { glob: 'ci_*' } }, actions: [{ do: 'wake_leader' }] },
    },
    {
      op: 'cmd:sources.fired',
      params: {
        id: '$7.subscription.id',
        itemKey: 'pr/1',
        observationKey: 'c@1',
        actions: ['ask_user'],
      },
    },
    { op: 'q:sources.list' },
    { op: 'q:sources.get', params: ['gh-mine'] },
    { op: 'q:sources.items', params: ['gh-mine'] },
    { op: 'q:sources.item', params: [{ source: 'gh-mine', key: 'pr/1' }] },
    { op: 'q:sources.item', params: [{ source: 'gh-mine', key: 'pr/9' }] },
    { op: 'q:sources.watches', params: [{}] },
    { op: 'q:sources.watches', params: [{ taskId: '$0.task.id' }] },
    { op: 'q:sources.watch', params: ['$7.subscription.id'] },
    { op: 'cmd:sources.removeWatch', params: { id: '$7.subscription.id' } },
    { op: 'cmd:sources.remove', params: { source: 'gh-mine' } },
    { op: 'q:sources.list' },
  ],
};
