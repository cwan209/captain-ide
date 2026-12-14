import { CaptainError, METHODS } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import type { Caller } from '../src/server/identity.ts';
import { authorize, type ScopeLookup } from '../src/server/permissions.ts';

// t_root ─┬─ t_child ── t_grand
//         └─ t_side
// t_other (top level)
const parents: Record<string, string | null> = {
  t_root: null,
  t_child: 't_root',
  t_grand: 't_child',
  t_side: 't_root',
  t_other: null,
};
const runs: Record<string, string> = { r_mine: 't_root', r_childs: 't_child', r_others: 't_other' };
const lookup: ScopeLookup = {
  task: (ref) => {
    const parentId = parents[ref];
    if (parentId === undefined) throw new CaptainError('not_found', ref);
    return { id: ref, parentId };
  },
  taskOfRun: (ref) => runs[ref] ?? null,
};

const agent = (kind: Caller['kind'], taskId: string): Caller =>
  ({ actor: 'run:r_x', kind, run: { id: 'r_x', taskId } }) as unknown as Caller;

const code = (fn: () => void): string | null => {
  try {
    fn();
    return null;
  } catch (e) {
    return e instanceof CaptainError ? e.code : 'other';
  }
};

describe('authorize scopes', () => {
  test('own_task: a worker writes to its own task only', () => {
    const w = agent('worker', 't_child');
    expect(
      code(() => {
        authorize(w, METHODS['task.log'], { id: 't_child' }, lookup);
      }),
    ).toBeNull();
    expect(
      code(() => {
        authorize(w, METHODS['task.log'], { id: 't_grand' }, lookup);
      }),
    ).toBe('forbidden');
    expect(
      code(() => {
        authorize(w, METHODS['task.update'], { id: 't_root' }, lookup);
      }),
    ).toBe('forbidden');
    // No task named: the ask belongs to the caller's own task.
    expect(
      code(() => {
        authorize(w, METHODS['ask.create'], { body: 'q' }, lookup);
      }),
    ).toBeNull();
  });

  test('subtree: a leader acts on its task and below, never beside or above', () => {
    const l = agent('leader', 't_child');
    const create = METHODS['task.create'];
    expect(
      code(() => {
        authorize(l, create, { title: 'x', parentId: 't_grand' }, lookup);
      }),
    ).toBeNull();
    expect(
      code(() => {
        authorize(l, create, { title: 'x', parentId: 't_side' }, lookup);
      }),
    ).toBe('forbidden');
    expect(
      code(() => {
        authorize(l, create, { title: 'x' }, lookup);
      }),
    ).toBe('forbidden');
    const dep = METHODS['task.addDep'];
    expect(
      code(() => {
        authorize(l, dep, { blockerId: 't_grand', blockedId: 't_child' }, lookup);
      }),
    ).toBeNull();
    expect(
      code(() => {
        authorize(l, dep, { blockerId: 't_grand', blockedId: 't_other' }, lookup);
      }),
    ).toBe('forbidden');
    expect(
      code(() => {
        authorize(l, METHODS['run.stop'], { id: 'r_childs' }, lookup);
      }),
    ).toBeNull();
    expect(
      code(() => {
        authorize(l, METHODS['run.stop'], { id: 'r_others' }, lookup);
      }),
    ).toBe('forbidden');
    expect(
      code(() => {
        authorize(l, METHODS['run.start'], { taskId: 't_grand' }, lookup);
      }),
    ).toBeNull();
  });

  test('an unknown task is not_found, not silently allowed', () => {
    const l = agent('leader', 't_root');
    expect(
      code(() => {
        authorize(l, METHODS['task.log'], { id: 't_nope' }, lookup);
      }),
    ).toBe('not_found');
  });
});
