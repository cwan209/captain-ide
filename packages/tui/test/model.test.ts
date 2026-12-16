import type { Run, TaskNode } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { iconOf } from '../src/model.ts';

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
