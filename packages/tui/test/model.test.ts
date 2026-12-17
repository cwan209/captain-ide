import type { CodeDiff, Run, TaskNode, Verdict } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { batchOf, EMPTY, iconOf, linksOf } from '../src/model.ts';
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
  const verdict = { result: 'partial', passed: 2, total: 3 } as Verdict;
  const d = { ...EMPTY, diffs: new Map([['t_p', diff]]), verdicts: new Map([['t_p', verdict]]) };

  test('the focused node lists its files, overlaps, unmerged subtasks and verdict, files first', () => {
    const links = linksOf(d, [], 't_p');
    expect(links.map((l) => [l.group, l.label, l.status])).toEqual([
      ['改动', 'M shared.txt', '+2 −1 ⚠'],
      ['改动', 'A logo.png', '二进制'],
      ['改动', '⏳ Readme', '未合并 0 个'],
      ['证据', '验收 2/3', '❌ 部分'],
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
