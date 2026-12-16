import type { Run, TaskNode } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { iconOf } from '../src/model.ts';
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
