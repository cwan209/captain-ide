import type { TaskNode } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { EFFORTS, isUnder, MODELS, nextIn, planFields, removalOf, SIZES } from '../src/planedit.ts';

const node = (over: Record<string, unknown>): TaskNode =>
  ({ id: 't_1', parentId: null, phase: 'draft', ...over }) as unknown as TaskNode;

describe('nextIn', () => {
  test('steps through the values and back to the default (null)', () => {
    expect(nextIn(SIZES, null)).toBe('S');
    expect(nextIn(SIZES, 'S')).toBe('M');
    expect(nextIn(SIZES, 'L')).toBeNull();
    expect(nextIn(EFFORTS, 'max')).toBeNull();
  });

  test('a value typed by hand (a full model id) starts the cycle over', () => {
    expect(nextIn(MODELS, 'claude-opus-5-5')).toBe('haiku');
  });
});

describe('removalOf', () => {
  test('a draft subtree that never ran is deleted; approved or run work is archived', () => {
    const draft = [node({ id: 't_1' }), node({ id: 't_2', parentId: 't_1' })];
    expect(removalOf(draft, () => false)).toBe('delete');
    expect(removalOf(draft, (id) => id === 't_2')).toBe('archive');
    expect(removalOf([...draft, node({ id: 't_3', phase: 'approved' })], () => false)).toBe(
      'archive',
    );
  });
});

describe('isUnder', () => {
  const nodes = [
    { id: 'a', parentId: null },
    { id: 'b', parentId: 'a' },
    { id: 'c', parentId: 'b' },
  ];
  test('a node is under itself and its ancestors, not its children', () => {
    expect(isUnder(nodes, 'c', 'a')).toBe(true);
    expect(isUnder(nodes, 'b', 'b')).toBe(true);
    expect(isUnder(nodes, 'a', 'c')).toBe(false);
  });
});

test('planFields shows only what is set', () => {
  expect(planFields({ model: 'sonnet', effort: null, size: 'M' })).toEqual(['sonnet', '大小 M']);
  expect(planFields({ model: null, effort: null, size: null })).toEqual([]);
});
