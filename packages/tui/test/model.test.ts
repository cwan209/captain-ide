import type { Run, TaskNode } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { iconOf, usd } from '../src/model.ts';
import { costLine } from '../src/views.ts';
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
