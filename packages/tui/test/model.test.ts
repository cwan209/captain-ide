import type { CodeDiff, Run, TaskNode } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { batchOf, EMPTY, iconOf, linksOf, metaOf, usd } from '../src/model.ts';
import { commentAuthor } from '../src/plancomments.ts';
import { planSummary } from '../src/ui.ts';
import { captainLabel, costLine } from '../src/views.ts';
import { parsePr, prKey, prStatusText } from '../src/pr.ts';

const node = (over: Partial<TaskNode>): TaskNode =>
  ({ id: 't_1', displayState: 'running', childCount: 0, ...over }) as TaskNode;
const run = (state: Run['state']): Run => ({ state }) as Run;

describe('iconOf', () => {
  test('a running leaf whose agent idles at its prompt shows 💤, a working one 🔄', () => {
    expect(iconOf(node({}), [], run('idle'))).toBe('💤');
    expect(iconOf(node({}), [], run('working'))).toBe('🔄');
  });

  test('a parent keeps 🔄 while its leader idles, and an open ask wins over everything', () => {
    expect(iconOf(node({ childCount: 2 }), [], run('idle'))).toBe('🔄');
    expect(iconOf(node({}), [{ taskId: 't_1' } as never], run('idle'))).toBe('🙋');
  });
});

describe('PR status', () => {
  const pr = (over: object) =>
    parsePr('gh-mine', {
      state: 'OPEN',
      draft: false,
      checks: null,
      reviewDecision: null,
      mergeable: 'MERGEABLE',
      ...over,
    });

  test('the row shows what to act on first', () => {
    expect(prStatusText(pr({ checks: 'FAILURE', reviewDecision: 'CHANGES_REQUESTED' }))).toBe(
      '❌ CI 要改',
    );
    expect(prStatusText(pr({ mergeable: 'CONFLICTING' }))).toBe('冲突');
    expect(prStatusText(pr({ draft: true, checks: 'SUCCESS' }))).toBe('草稿');
    expect(prStatusText(pr({ reviewDecision: 'APPROVED', checks: 'SUCCESS' }))).toBe('✅ 可合并');
    expect(prStatusText(pr({ checks: 'PENDING' }))).toBe('⏳ CI');
    expect(prStatusText(pr({ state: 'MERGED' }))).toBe('已合并');
    expect(prStatusText(null)).toBe('没在跟');
    expect(prStatusText(undefined)).toBe('…');
  });

  test('keys from URLs; a garbled snapshot degrades instead of throwing', () => {
    expect(prKey('https://github.com/acme/app/pull/12')).toBe('acme/app#12');
    expect(prKey('https://example.com/x')).toBeNull();
    expect(parsePr('gh', { state: 'WEIRD', draft: 'yes' })?.state).toBe('OPEN');
    expect(parsePr('gh', 'not an object')).toBeNull();
  });
});

describe('code links (#107)', () => {
  const diff: CodeDiff = {
    taskId: 't_p' as CodeDiff['taskId'],
    view: 'tree',
    base: 'a',
    head: 'b',
    files: [
      {
        path: 'shared.txt',
        oldPath: null,
        status: 'modified',
        additions: 2,
        deletions: 1,
        binary: false,
        tasks: [],
      },
      {
        path: 'logo.png',
        oldPath: null,
        status: 'added',
        additions: null,
        deletions: null,
        binary: true,
        tasks: [],
      },
    ],
    pending: [
      { taskId: 't_c' as CodeDiff['taskId'], title: 'Readme', view: 'worktree', files: [] },
    ],
    overlaps: [{ path: 'shared.txt', taskIds: [] }],
    patch: null,
    truncated: false,
    note: null,
  };
  const d = { ...EMPTY, diffs: new Map([['t_p', diff]]) };

  test('the focused node lists its files, overlaps and unmerged subtasks, before other links', () => {
    const links = linksOf(d, [], 't_p');
    expect(links.map((l) => [l.group, l.label, l.status])).toEqual([
      ['改动', 'M shared.txt', '+2 −1 ⚠'],
      ['改动', 'A logo.png', '二进制'],
      ['改动', '⏳ Readme', '未合并 0 个'],
    ]);
    expect(links[0]?.file).toEqual({ taskId: 't_p', path: 'shared.txt' });
    expect(links[2]?.child).toBe('t_c');
    expect(linksOf(d, [], null)).toEqual([]);
  });

  test('batch: 1-based, critical marked, nothing for a top-level task', () => {
    expect(
      batchOf(node({ parentId: 't_p' as TaskNode['parentId'], wave: 1, onCriticalPath: true })),
    ).toBe('批次 2 · 关键');
    expect(
      batchOf(node({ parentId: 't_p' as TaskNode['parentId'], wave: 0, onCriticalPath: false })),
    ).toBe('批次 1');
    expect(batchOf(node({ parentId: null, wave: 0 }))).toBe('');
  });
});

describe('cost text', () => {
  const withCost = (costUsd: number, ownCostUsd: number) =>
    ({ badges: { costUsd, ownCostUsd, costIsEstimate: true } }) as unknown as TaskNode;
  test('small amounts keep a third decimal; ~ marks an estimate', () => {
    expect(usd(0.0123, true)).toBe('~$0.012');
    expect(usd(9.7, false)).toBe('$9.70');
    expect(usd(123.4, false)).toBe('$123');
  });
  test('a node says where its money went', () => {
    expect(costLine(withCost(0, 0))).toBeNull();
    expect(costLine(withCost(0.5, 0.5))).toBe('花费 ~$0.50');
    expect(costLine(withCost(0.5, 0))).toBe('花费 ~$0.50（全在子任务）');
    expect(costLine(withCost(0.5, 0.2))).toBe('花费 ~$0.50（本节点 ~$0.20，其余是子任务）');
  });
});

describe('evidence scope', () => {
  const n = (id: string, parentId: string | null): TaskNode =>
    ({ id, parentId, title: id, verdict: null }) as unknown as TaskNode;
  const nodes = [n('t_r', null), n('t_a', 't_r'), n('t_b', 't_r')];
  const ev = (label: string) => ({ group: '证据' as const, label, status: '', url: null });
  const pr = {
    group: 'PR' as const,
    label: 'app#1',
    status: '',
    url: 'https://github.com/o/app/pull/1',
  };
  const d = {
    ...EMPTY,
    links: new Map([
      ['t_r', [pr]],
      ['t_a', [ev('a works')]],
      ['t_b', [ev('b works')]],
    ]),
  };

  test('a leaf shows its own evidence; the root shows all; PRs stay tree-wide', () => {
    expect(linksOf(d, nodes, 't_a').map((l) => l.label)).toEqual(['app#1', 'a works', 'PLAN.md']);
    expect(linksOf(d, nodes, 't_r').map((l) => l.label)).toEqual([
      'app#1',
      'a works',
      'b works',
      'PLAN.md',
    ]);
    expect(linksOf(d, nodes).map((l) => l.label)).toEqual([
      'app#1',
      'a works',
      'b works',
      'PLAN.md',
    ]);
  });
});

describe('planSummary', () => {
  const t = (id: string, parentId: string | null, over: Partial<TaskNode> = {}): TaskNode =>
    ({
      id,
      parentId,
      title: id,
      phase: 'draft',
      intent: 'todo',
      archivedAt: null,
      isOption: false,
      brief: 'b',
      acceptance: 'a',
      ...over,
    }) as TaskNode;

  test('leaves missing brief or acceptance are named; parents and option subtrees are not', () => {
    const nodes = [
      t('root', null, { brief: '', acceptance: '' }),
      t('ok', 'root'),
      t('bare', 'root', { acceptance: '' }),
      t('opt', 'root', { isOption: true }),
      t('inOpt', 'opt', { brief: '' }),
      t('gone', 'root', { intent: 'cancelled', brief: '' }),
    ];
    expect(planSummary({ ...EMPTY, nodes }, 'root')).toEqual({
      drafts: 3,
      missing: ['bare'],
      options: 1,
    });
  });
});

describe('evidence while a check runs (#184)', () => {
  const verdict = { result: 'pass', passed: null, total: null, stage: 'review' };
  const leaf = { id: 't_a', parentId: null, title: 'A', verdict } as unknown as TaskNode;
  const verifier = (endedAt: string | null) =>
    ({ id: 'r_v', taskId: 't_a', role: 'verifier', endedAt }) as unknown as Run;
  const status = (runs: Run[]) =>
    linksOf({ ...EMPTY, runs: new Map(runs.map((r) => [r.id, r])) }, [leaf], 't_a').find(
      (l) => l.group === '证据',
    )?.status;

  test('the old verdict gives way to "checking" until the verifier ends', () => {
    expect(status([])).toBe('PASS');
    expect(status([verifier(null)])).toBe('🔍 检查中…');
    expect(status([verifier('2026-12-17T00:00:00Z')])).toBe('PASS');
  });

  test('a node checked for the first time gets a row too', () => {
    const fresh = { ...leaf, verdict: null } as unknown as TaskNode;
    const d = { ...EMPTY, runs: new Map([['r_v', verifier(null)]]) };
    expect(linksOf(d, [fresh], 't_a').map((l) => l.status)).toContain('🔍 检查中…');
  });
});

describe('a plan check is not an acceptance check (#194)', () => {
  const root = {
    id: 't_r',
    parentId: null,
    title: 'Root',
    verdict: null,
    isOption: false,
    badges: { total: 0, done: 0, costUsd: 0, costIsEstimate: false },
    noRepo: true,
    repo: null,
    currentRunId: null,
    leaderRunId: null,
    pickedRunId: null,
  } as unknown as TaskNode;
  const checker = {
    id: 'r_c',
    taskId: 't_r',
    role: 'verifier',
    purpose: 'plan_check',
    endedAt: null,
  } as unknown as Run;
  const d = { ...EMPTY, runs: new Map([[checker.id, checker]]) };

  test('the node reads as being plan-checked, not verified, and keeps no stale-evidence row', () => {
    expect(metaOf(d, root)).toContain('计划检查中…');
    expect(metaOf(d, root)).not.toContain('验证中');
    expect(linksOf(d, [root], 't_r').filter((l) => l.group === '证据')).toEqual([]);
  });

  test("the checker's findings are signed by the plan check, other runs by their role", () => {
    expect(commentAuthor(d, 'run:r_c')).toBe('计划检查');
    const worker = { id: 'r_w', role: 'worker' } as unknown as Run;
    expect(commentAuthor({ ...d, runs: new Map([['r_w', worker]]) }, 'run:r_w')).toBe('worker');
    expect(commentAuthor(d, 'run:r_gone')).toBe('agent');
    expect(commentAuthor(d, 'user')).toBe('你');
  });
});

describe('captain header', () => {
  test('context % shows once the daemon reports it', () => {
    const base = {
      ...EMPTY.captain,
      mode: 'headless' as const,
      model: 'opus',
      state: 'idle' as const,
    };
    expect(captainLabel({ ...EMPTY, captain: base })).not.toContain('ctx');
    expect(captainLabel({ ...EMPTY, captain: { ...base, ctxPct: 41.6 } })).toContain(
      'opus · ctx 42%',
    );
  });
});
