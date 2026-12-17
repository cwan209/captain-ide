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
const asks: Record<string, string> = {
  a_leaders: 'leader:r_x',
  a_others: 'leader:r_childs',
  a_captains: 'captain',
  a_users: 'user',
};
const watches: Record<string, string | null> = {
  sb_mine: 't_root',
  sb_other: 't_other',
  sb_global: null,
};
const threads: Record<string, string | null> = {
  ct_mine: 't_grand',
  ct_other: 't_other',
  ct_gone: null,
};
const runs: Record<string, string> = { r_mine: 't_root', r_childs: 't_child', r_others: 't_other' };
const lookup: ScopeLookup = {
  task: (ref) => {
    const parentId = parents[ref];
    if (parentId === undefined) throw new CaptainError('not_found', ref);
    return { id: ref, parentId };
  },
  taskOfRun: (ref) => runs[ref] ?? null,
  routeOfAsk: (ref) => {
    const route = asks[ref];
    if (route === undefined) throw new CaptainError('not_found', ref);
    return route;
  },
  taskOfWatch: (ref) => {
    const task = watches[ref];
    if (task === undefined) throw new CaptainError('not_found', ref);
    return task;
  },
  taskOfThread: (ref) => threads[ref] ?? null,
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

  test('routed_to_me: only whoever an ask is routed to answers or hands it on', () => {
    const leader = agent('leader', 't_root');
    const captain = agent('captain', 't_root');
    const worker = agent('worker', 't_child');
    const ok = (c: Caller, method: 'ask.answer' | 'ask.route' | 'ask.dismiss', id: string) =>
      code(() => {
        authorize(c, METHODS[method], { id, text: 'x', routeTo: 'user' }, lookup);
      });
    expect(ok(leader, 'ask.answer', 'a_leaders')).toBeNull();
    expect(ok(leader, 'ask.route', 'a_leaders')).toBeNull();
    expect(ok(leader, 'ask.dismiss', 'a_leaders')).toBeNull();
    expect(ok(leader, 'ask.answer', 'a_others')).toBe('forbidden');
    expect(ok(leader, 'ask.answer', 'a_users')).toBe('forbidden');
    expect(ok(leader, 'ask.answer', 'a_captains')).toBe('forbidden');
    expect(ok(captain, 'ask.answer', 'a_captains')).toBeNull();
    expect(ok(captain, 'ask.answer', 'a_users')).toBe('forbidden');
    // Workers never answer asks, and only the user decides permissions.
    expect(ok(worker, 'ask.answer', 'a_leaders')).toBe('forbidden');
    expect(
      code(() => {
        authorize(leader, METHODS['ask.decide'], { id: 'a_leaders', decision: 'allow' }, lookup);
      }),
    ).toBe('forbidden');
    expect(ok(leader, 'ask.answer', 'a_nope')).toBe('not_found');
  });

  test('watch: agents subscribe and unsubscribe their own tasks, never globally', () => {
    const w = agent('worker', 't_root');
    const add = (c: Caller, p: Record<string, unknown>) =>
      code(() => {
        authorize(
          c,
          METHODS['watch.add'],
          { match: {}, actions: [{ do: 'notify' }], ...p },
          lookup,
        );
      });
    const rm = (c: Caller, id: string) =>
      code(() => {
        authorize(c, METHODS['watch.remove'], { id }, lookup);
      });
    expect(add(w, { taskId: 't_root' })).toBeNull();
    expect(add(w, { taskId: 't_other' })).toBe('forbidden');
    expect(add(w, {})).toBe('forbidden');
    expect(rm(w, 'sb_mine')).toBeNull();
    expect(rm(w, 'sb_other')).toBe('forbidden');
    expect(rm(w, 'sb_global')).toBe('forbidden');
    expect(rm(w, 'sb_nope')).toBe('not_found');
    expect(rm(agent('leader', 't_root'), 'sb_mine')).toBeNull();
  });

  test('comments: agents comment on their part of the tree; threads count as their task', () => {
    const run = (c: Caller, m: 'comment.add' | 'comment.reply', p: Record<string, unknown>) =>
      code(() => {
        authorize(c, METHODS[m], p, lookup);
      });
    const leader = agent('leader', 't_child');
    expect(run(leader, 'comment.add', { taskId: 't_grand', field: 'node', body: 'x' })).toBeNull();
    expect(run(leader, 'comment.add', { taskId: 't_side', field: 'node', body: 'x' })).toBe(
      'forbidden',
    );
    expect(run(leader, 'comment.reply', { threadId: 'ct_mine', body: 'x' })).toBeNull();
    expect(run(leader, 'comment.reply', { threadId: 'ct_other', body: 'x' })).toBe('forbidden');
    expect(run(leader, 'comment.reply', { threadId: 'ct_gone', body: 'x' })).toBe('forbidden');
    expect(
      run(agent('worker', 't_grand'), 'comment.reply', { threadId: 'ct_mine', body: 'x' }),
    ).toBeNull();
    expect(
      code(() => {
        authorize(
          agent('verifier', 't_grand'),
          METHODS['comment.reply'],
          { threadId: 'ct_mine', body: 'x' },
          lookup,
        );
      }),
    ).toBe('forbidden');
  });
});
