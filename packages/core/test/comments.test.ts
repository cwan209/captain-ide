import { describe, expect, test } from 'vitest';
import { locateQuote, openDb, planMarkdown, replay, type Db } from '../src/index.ts';
import { makeCore, type TestCore } from './helpers.ts';

const newTask = (c: TestCore, title: string, parentId?: string, extra = {}) =>
  c.cmd.tasks.create(c.ctx(), { title, ...(parentId === undefined ? {} : { parentId }), ...extra })
    .result.task;

function tree(c: TestCore) {
  const root = newTask(c, 'Fix login retries', undefined, {
    phase: 'draft',
    brief: 'Logins fail under load.',
    acceptance: 'p99 under 2s',
  });
  const a = newTask(c, 'Add backoff', root.id, {
    brief: 'Retry 3 times with jitter.\nThen give up.',
    acceptance: 'unit tests for retry',
    size: 'S',
    model: 'sonnet',
  });
  const b = newTask(c, 'Load test', root.id, { brief: 'Run k6.', acceptance: 'report' });
  c.cmd.tasks.addDep(c.ctx(), { blockerId: a.id, blockedId: b.id });
  return { root, a, b };
}

describe('locate', () => {
  test('exact, repeated with context, whitespace-tolerant, gone', () => {
    expect(locateQuote('one two one', 'one', '', '')).toEqual({ start: 0, end: 3 });
    expect(locateQuote('one two one', 'one', 'two ', '')).toEqual({ start: 8, end: 11 });
    expect(locateQuote('retry  3\n times', 'retry 3 times', '', '')).toEqual({ start: 0, end: 15 });
    expect(locateQuote('nothing here', 'retry', '', '')).toBeNull();
  });
});

describe('plan prose and PLAN.md', () => {
  test('setProse is CAS from version 0, and plan.get renders prose then tree', () => {
    const c = makeCore();
    const { root, a } = tree(c);
    expect(c.query.plans.get({ id: root.id }).plan).toBeNull();
    const plan = c.cmd.plans.setProse(c.ctx(), {
      id: root.id,
      prose: 'Backoff first, then measure.\n',
      expectVersion: 0,
    }).result.plan;
    expect(plan.version).toBe(1);
    expect(() =>
      c.cmd.plans.setProse(c.ctx(), { id: root.id, prose: 'x', expectVersion: 0 }),
    ).toThrow(expect.objectContaining({ code: 'conflict' }));
    const got = c.query.plans.get({ id: root.id });
    expect(got.markdown).toContain('# Fix login retries');
    expect(got.markdown).toContain('## Plan\n\nBackoff first, then measure.');
    expect(got.markdown).toContain('### 1 Add backoff');
    expect(got.markdown).toContain('_size S · model sonnet · batch 1');
    expect(got.markdown).toContain('after: Add backoff');
    // Every section points at its field's text, verbatim.
    const lines = got.markdown.split('\n');
    for (const s of got.sections) {
      const node = c.query.tasks.get({ id: s.taskId }).task;
      const text = s.field === 'plan_prose' ? 'Backoff first, then measure.' : node[s.field];
      const firstLine = text.split('\n')[0] ?? '';
      expect(lines[s.line]?.slice(s.col)).toBe(firstLine);
    }
    expect(got.sections.filter((s) => s.taskId === a.id).map((s) => s.field)).toEqual([
      'title',
      'brief',
      'acceptance',
    ]);
  });

  test('the same tree gives the same bytes; tree edits change the task part only', () => {
    const c = makeCore();
    const { root, b } = tree(c);
    c.cmd.plans.setProse(c.ctx(), { id: root.id, prose: 'P', expectVersion: 0 });
    const one = c.query.plans.get({ id: root.id }).markdown;
    expect(c.query.plans.get({ id: root.id }).markdown).toBe(one);
    c.cmd.tasks.update(c.ctx(), {
      id: b.id,
      expectVersion: b.version,
      patch: { title: 'Soak test' },
    });
    const two = c.query.plans.get({ id: root.id }).markdown;
    expect(two).toContain('Soak test');
    expect(two.split('## Tasks')[0]).toBe(one.split('## Tasks')[0]);
  });

  test('a tree with no prose says so', () => {
    const c = makeCore();
    const root = newTask(c, 'solo');
    const {
      root: r,
      nodes,
      deps,
    } = {
      root: c.query.tasks.get({ id: root.id }).task,
      ...c.query.tasks.tree({ rootId: root.id }),
    };
    expect(planMarkdown(r, nodes, deps, '').markdown).toBe(
      '# solo\n\n## Plan\n\n_No plan prose yet._\n',
    );
  });
});

describe('comments', () => {
  test('open, reply, resolve, reopen; context is stored for repeats', () => {
    const c = makeCore();
    const { root, a } = tree(c);
    const t = c.cmd.comments.add(c.ctx(), {
      taskId: a.id,
      field: 'brief',
      quote: '3 times',
      body: 'why 3?',
    }).result.thread;
    expect(t.state).toBe('open');
    expect(t.rootId).toBe(root.id);
    expect(t.anchor).toEqual({ start: 6, end: 13 });
    expect(t.prefix).toBe('Retry ');
    const r = c.cmd.comments.reply(c.ctx({ actor: 'captain' }), {
      threadId: t.id,
      body: 'made it 5',
    }).result;
    expect(r.thread.comments.map((x) => x.author)).toEqual(['user', 'captain']);
    expect(c.cmd.comments.resolve(c.ctx(), { threadId: t.id }).result.thread.state).toBe(
      'resolved',
    );
    expect(c.cmd.comments.reopen(c.ctx(), { threadId: t.id }).result.thread.state).toBe('open');
    expect(c.query.comments.list({ rootId: root.id }).map((x) => x.id)).toEqual([t.id]);
    expect(c.query.comments.list({ taskId: a.id, state: 'resolved' })).toEqual([]);
  });

  test('refuses a quote that is not there, or ambiguous without context', () => {
    const c = makeCore();
    const { a } = tree(c);
    expect(() =>
      c.cmd.comments.add(c.ctx(), { taskId: a.id, field: 'brief', quote: 'nope', body: 'x' }),
    ).toThrow(/not in the task's brief/);
    expect(() =>
      c.cmd.comments.add(c.ctx(), { taskId: a.id, field: 'brief', quote: 't', body: 'x' }),
    ).toThrow(/more than once/);
    expect(() => c.cmd.comments.add(c.ctx(), { taskId: a.id, field: 'brief', body: 'x' })).toThrow(
      /quotes the text/,
    );
  });

  test('editing the text away orphans a thread; restoring it brings it back', () => {
    const c = makeCore();
    const { a } = tree(c);
    const t = c.cmd.comments.add(c.ctx(), {
      taskId: a.id,
      field: 'brief',
      quote: 'jitter',
      body: 'full jitter?',
    }).result.thread;
    let task = c.cmd.tasks.update(c.ctx(), {
      id: a.id,
      expectVersion: a.version,
      patch: { brief: 'Retry 3 times with\nfull   jitter.' },
    }).result.task;
    const moved = c.query.comments.list({ taskId: a.id })[0];
    expect(moved?.state).toBe('open');
    expect(moved?.anchor).not.toBeNull();
    task = c.cmd.tasks.update(c.ctx(), {
      id: a.id,
      expectVersion: task.version,
      patch: { brief: 'Retry forever.' },
    }).result.task;
    expect(c.query.comments.list({ taskId: a.id })[0]?.state).toBe('orphaned');
    c.cmd.tasks.update(c.ctx(), {
      id: a.id,
      expectVersion: task.version,
      patch: { brief: 'Retry with jitter.' },
    });
    expect(c.query.comments.list({ taskId: t.taskId })[0]?.state).toBe('open');
  });

  test('a node comment and a prose comment; deleting the task leaves the thread orphaned in its tree', () => {
    const c = makeCore();
    const { root, b } = tree(c);
    c.cmd.plans.setProse(c.ctx(), {
      id: root.id,
      prose: 'Measure before tuning.',
      expectVersion: 0,
    });
    c.cmd.comments.add(c.ctx(), {
      taskId: root.id,
      field: 'plan_prose',
      quote: 'Measure',
      body: 'with what?',
    });
    const node = c.cmd.comments.add(c.ctx(), {
      taskId: b.id,
      field: 'node',
      body: 'split this',
      label: 'granularity',
    }).result.thread;
    expect(node.anchor).toBeNull();
    expect(node.label).toBe('granularity');
    c.cmd.tasks.delete(c.ctx(), { id: b.id });
    const after = c.query.comments.list({ rootId: root.id });
    expect(after.map((t) => t.state)).toEqual(['open', 'orphaned']);
    expect(c.query.comments.taskOfThread(node.id)).toBe(b.id);
  });

  test('plans and comments replay to the same state', () => {
    const c = makeCore();
    const { root, a, b } = tree(c);
    c.cmd.plans.setProse(c.ctx(), { id: root.id, prose: 'one', expectVersion: 0 });
    c.cmd.plans.setProse(c.ctx(), { id: root.id, prose: 'two', expectVersion: 1 });
    const t = c.cmd.comments.add(c.ctx(), {
      taskId: a.id,
      field: 'title',
      quote: 'backoff',
      body: 'x',
    }).result.thread;
    c.cmd.comments.reply(c.ctx({ actor: 'captain' }), { threadId: t.id, body: 'y' });
    c.cmd.comments.resolve(c.ctx(), { threadId: t.id });
    c.cmd.comments.add(c.ctx(), { taskId: b.id, field: 'node', body: 'z' });
    c.cmd.tasks.delete(c.ctx(), { id: b.id });
    const fresh = openDb(':memory:');
    replay(fresh, c.query.events.read({ limit: 10_000 }));
    const dump = (db: Db) => ({
      plans: db.prepare('SELECT * FROM plans ORDER BY task_id').all(),
      threads: db.prepare('SELECT * FROM comment_threads ORDER BY id').all(),
      comments: db.prepare('SELECT * FROM comments ORDER BY id').all(),
    });
    expect(dump(fresh)).toEqual(dump(c.db));
  });
});
