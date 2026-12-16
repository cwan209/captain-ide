import { CaptainError, type PlanProblem } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { makeCore, type TestCore } from './helpers.ts';

const newTask = (c: TestCore, title: string, parentId?: string, extra = {}) =>
  c.cmd.tasks.create(c.ctx(), { title, ...(parentId === undefined ? {} : { parentId }), ...extra })
    .result.task;

const ready = { brief: 'do it', acceptance: 'it is done' };

function problemsOf(fn: () => unknown): PlanProblem['problem'][] {
  try {
    fn();
  } catch (e) {
    if (e instanceof CaptainError && e.code === 'validation') {
      const data = e.data as { problems: PlanProblem[] };
      return data.problems.map((p) => p.problem).sort();
    }
    throw e;
  }
  throw new Error('expected a validation error');
}

describe('plan.approve', () => {
  test('turns every draft in the subtree approved, in one step', () => {
    const c = makeCore();
    const root = newTask(c, 'root', undefined, { phase: 'draft' });
    const a = newTask(c, 'a', root.id, ready);
    const b = newTask(c, 'b', root.id, ready);
    const out = c.cmd.plans.approve(c.ctx(), { id: root.id, expectVersion: 0 }).result;
    expect(out.approved.sort()).toEqual([root.id, a.id, b.id].sort());
    expect(out.task.phase).toBe('approved');
    const phases = c.query.tasks.tree({ rootId: root.id }).nodes.map((n) => n.phase);
    expect(phases).toEqual(['approved', 'approved', 'approved']);
    // Leaves are now runnable.
    expect(c.query.tasks.get({ id: a.id }).task.ready).toBe(true);
  });

  test('approving again changes nothing', () => {
    const c = makeCore();
    const root = newTask(c, 'root', undefined, { phase: 'draft', ...ready });
    const first = c.cmd.plans.approve(c.ctx(), { id: root.id, expectVersion: 0 }).result;
    const again = c.cmd.plans.approve(c.ctx(), {
      id: root.id,
      expectVersion: first.task.version,
    }).result;
    expect(again.approved).toEqual([]);
  });

  test('refuses leaves without brief or acceptance, and lists every problem', () => {
    const c = makeCore();
    const root = newTask(c, 'root', undefined, { phase: 'draft' });
    newTask(c, 'no brief', root.id, { acceptance: 'x' });
    newTask(c, 'no acceptance', root.id, { brief: 'x' });
    newTask(c, 'fine', root.id, ready);
    expect(
      problemsOf(() => c.cmd.plans.approve(c.ctx(), { id: root.id, expectVersion: 0 })),
    ).toEqual(['no_acceptance', 'no_brief']);
    // Nothing changed.
    expect(c.query.tasks.tree({ rootId: root.id }).nodes.every((n) => n.phase === 'draft')).toBe(
      true,
    );
  });

  test('a parent needs no brief of its own; cancelled drafts are ignored', () => {
    const c = makeCore();
    const root = newTask(c, 'root', undefined, { phase: 'draft' });
    newTask(c, 'leaf', root.id, ready);
    const gone = newTask(c, 'dropped', root.id);
    c.cmd.tasks.update(c.ctx(), { id: gone.id, expectVersion: 0, patch: { intent: 'cancelled' } });
    const out = c.cmd.plans.approve(c.ctx(), { id: root.id, expectVersion: 0 }).result;
    expect(out.approved).not.toContain(gone.id);
  });

  test('a subtree under a draft parent waits for the parent', () => {
    const c = makeCore();
    const root = newTask(c, 'root', undefined, { phase: 'draft' });
    const mid = newTask(c, 'mid', root.id, ready);
    expect(
      problemsOf(() => c.cmd.plans.approve(c.ctx(), { id: mid.id, expectVersion: 0 })),
    ).toEqual(['parent_is_draft']);
  });

  test('CAS on the root', () => {
    const c = makeCore();
    const root = newTask(c, 'root', undefined, { phase: 'draft', ...ready });
    expect(() => c.cmd.plans.approve(c.ctx(), { id: root.id, expectVersion: 3 })).toThrow(
      expect.objectContaining({ code: 'conflict' }),
    );
  });
});

describe('dependencies that deadlock with the tree', () => {
  test('a child cannot wait on what waits on its parent', () => {
    const c = makeCore();
    const p = newTask(c, 'p');
    const kid = newTask(c, 'kid', p.id);
    const x = newTask(c, 'x');
    c.cmd.tasks.addDep(c.ctx(), { blockerId: p.id, blockedId: x.id });
    expect(() => c.cmd.tasks.addDep(c.ctx(), { blockerId: x.id, blockedId: kid.id })).toThrow(
      /deadlock/,
    );
  });

  test('a task cannot wait on its own descendant... or move to where it would', () => {
    const c = makeCore();
    const p = newTask(c, 'p');
    const kid = newTask(c, 'kid', p.id);
    expect(() => c.cmd.tasks.addDep(c.ctx(), { blockerId: kid.id, blockedId: p.id })).toThrow(
      expect.objectContaining({ code: 'validation' }),
    );
    const other = newTask(c, 'other');
    c.cmd.tasks.addDep(c.ctx(), { blockerId: other.id, blockedId: p.id });
    expect(() =>
      c.cmd.tasks.move(c.ctx(), { id: other.id, expectVersion: 0, newParentId: p.id }),
    ).toThrow(expect.objectContaining({ code: 'validation' }));
  });

  test('ordinary dependencies between siblings are fine', () => {
    const c = makeCore();
    const p = newTask(c, 'p');
    const a = newTask(c, 'a', p.id);
    const b = newTask(c, 'b', p.id);
    expect(c.cmd.tasks.addDep(c.ctx(), { blockerId: a.id, blockedId: b.id }).result.added).toBe(
      true,
    );
  });
});

describe('task.brief', () => {
  test('carries the task, its acceptance, and the tree around it', () => {
    const c = makeCore();
    const root = newTask(c, 'Ship login', undefined, { brief: 'Users log in with email.' });
    const api = newTask(c, 'API', root.id, ready);
    const page = newTask(c, 'Page', root.id, {
      brief: 'Build the form.',
      acceptance: 'Form works',
    });
    c.cmd.tasks.addDep(c.ctx(), { blockerId: api.id, blockedId: page.id });
    const { brief } = c.query.tasks.brief({ id: page.id });
    expect(brief).toContain('# Page');
    expect(brief).toContain('Build the form.');
    expect(brief).toContain('## Done when\n\nForm works');
    expect(brief).toContain('Part of: Ship login › Page');
    expect(brief).toContain('> Users log in with email.');
    expect(brief).toContain(`## Waits on\n\n- API (${api.id}, ready)`);
    expect(brief).toContain('## Sibling tasks');
  });

  test('a top-level task with no context is just its title and brief', () => {
    const c = makeCore();
    const t = newTask(c, 'Solo', undefined, { brief: 'Alone.' });
    expect(c.query.tasks.brief({ id: t.id }).brief).toBe('# Solo\n\nAlone.');
  });
});
