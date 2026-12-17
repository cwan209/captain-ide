import { CaptainError, type PlanProblem } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { openDb, replay, type Db } from '../src/index.ts';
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

describe('plan options (#108)', () => {
  /** A draft root with options A, B, C of three subtasks each; B's second waits on its first. */
  function threeOptions(c: TestCore) {
    const root = newTask(c, 'root', undefined, { phase: 'draft', ...ready });
    const opts = ['A', 'B', 'C'].map((name) => {
      const option = newTask(c, `Option ${name}`, root.id, { option: true, brief: 'trade-off' });
      const kids = [1, 2, 3].map((i) => newTask(c, `${name}${i}`, option.id, ready));
      return { option, kids };
    });
    return { root, opts };
  }

  test('an option is a draft under a draft task, never under another option or a card', () => {
    const c = makeCore();
    const { opts } = threeOptions(c);
    const [a] = opts;
    expect(a?.option.isOption).toBe(true);
    expect(a?.option.phase).toBe('draft');
    expect(a?.kids.every((k) => !k.isOption && k.phase === 'draft')).toBe(true);
    const card = newTask(c, 'card');
    expect(() => newTask(c, 'x', card.id, { option: true })).toThrow(/not a draft/);
    expect(() => newTask(c, 'x', a?.option.id, { option: true })).toThrow(/itself an option/);
    expect(() => newTask(c, 'x', undefined, { option: true })).toThrow(/needs a parent/);
  });

  test('a plan with options left to pick is not approved', () => {
    const c = makeCore();
    const { root } = threeOptions(c);
    expect(
      problemsOf(() => c.cmd.plans.approve(c.ctx(), { id: root.id, expectVersion: 0 })),
    ).toEqual(['unpicked_options']);
  });

  test('pick keeps one option’s subtasks under the root and archives the rest', () => {
    const c = makeCore();
    const { root, opts } = threeOptions(c);
    const [a, b, cOpt] = opts;
    if (!a || !b || !cOpt) throw new Error('setup');
    const [b1, b2] = b.kids;
    if (!b1 || !b2) throw new Error('setup');
    c.cmd.tasks.addDep(c.ctx(), { blockerId: b1.id, blockedId: b2.id });
    // A dependency across options would leave a kept task waiting on work that never runs.
    c.cmd.tasks.addDep(c.ctx(), { blockerId: a.kids[0]?.id ?? '', blockedId: b2.id });

    const out = c.cmd.plans.pick(c.ctx(), { id: b.option.id, expectVersion: 0 });
    expect(out.result.parentId).toBe(root.id);
    expect(out.result.kept).toEqual(b.kids.map((k) => k.id));
    expect(out.result.dropped).toEqual([a.option.id, cOpt.option.id]);
    expect(out.events.map((e) => e.type)).toContain('plan.picked');

    const live = c.query.tasks.tree({ rootId: root.id });
    expect(live.nodes.map((n) => n.title)).toEqual(['root', 'B1', 'B2', 'B3']);
    expect(live.deps).toEqual([{ blockerId: b1.id, blockedId: b2.id }]);
    const all = c.query.tasks.tree({ rootId: root.id, includeArchived: true }).nodes;
    const archived = all.filter((n) => n.archivedAt !== null).map((n) => n.title);
    expect(archived.sort()).toEqual(
      ['Option A', 'A1', 'A2', 'A3', 'Option B', 'Option C', 'C1', 'C2', 'C3'].sort(),
    );

    // The picked plan now approves as usual; the history says what was picked.
    const approved = c.cmd.plans.approve(c.ctx(), { id: root.id, expectVersion: 0 }).result;
    expect(approved.approved.sort()).toEqual([root.id, ...b.kids.map((k) => k.id)].sort());
    const history = c.query.tasks.history({ id: root.id }).items.map((i) => i.text);
    expect(history.some((s) => s.startsWith('picked option "Option B"'))).toBe(true);
  });

  test('pick refuses what is not an option, and a stale version', () => {
    const c = makeCore();
    const { root, opts } = threeOptions(c);
    expect(() => c.cmd.plans.pick(c.ctx(), { id: root.id, expectVersion: 0 })).toThrow(
      /not a plan option/,
    );
    expect(() =>
      c.cmd.plans.pick(c.ctx(), { id: opts[0]?.option.id ?? '', expectVersion: 5 }),
    ).toThrow(expect.objectContaining({ code: 'conflict' }));
  });

  test('a picked plan replays to the same state', () => {
    const c = makeCore();
    const { root, opts } = threeOptions(c);
    c.cmd.plans.pick(c.ctx(), { id: opts[2]?.option.id ?? '', expectVersion: 0 });
    const fresh = openDb(':memory:');
    replay(fresh, c.query.events.read({ limit: 10_000 }));
    const dump = (db: Db) => ({
      tasks: db.prepare('SELECT * FROM tasks ORDER BY id').all(),
      deps: db.prepare('SELECT * FROM task_deps ORDER BY blocker_id, blocked_id').all(),
    });
    expect(dump(fresh)).toEqual(dump(c.db));
    const all = c.query.tasks.tree({ rootId: root.id, includeArchived: true }).nodes;
    expect(all.find((n) => n.title === 'Option A')?.isOption).toBe(true);
  });
});
