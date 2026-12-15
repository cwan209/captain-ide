import { describe, expect, test } from 'vitest';
import { makeCore, type TestCore } from './helpers.ts';

const change = (kind: string, observationKey: string) => ({
  kind,
  observationKey,
  summary: `PR o/r#1: ${kind}`,
  data: { repo: 'o/r', number: 1 },
});

function withSource(c: TestCore) {
  return c.cmd.sources.add(c.ctx(), { name: 'gh-mine', kind: 'github-pr', config: {} }).result
    .source;
}

const observe = (c: TestCore, kinds: [string, string][], items = ['o/r#1']) =>
  c.cmd.sources.observe(c.ctx({ actor: 'system' }), {
    source: 'gh-mine',
    items: items.map((key) => ({ key, snapshot: { key } })),
    changes: kinds.map(([k, o]) => ({ itemKey: 'o/r#1', change: change(k, o) })),
  });

describe('sources', () => {
  test('the first poll is a baseline: it records what exists and reports nothing', () => {
    const c = makeCore();
    withSource(c);
    const first = observe(c, [['pr.commented', 'comment@1']]);
    expect(first.result).toMatchObject({ baseline: true, fresh: [] });
    expect(first.events.filter((e) => e.type === 'source.observed')).toEqual([]);
    // Seen in the baseline: still not news on the next poll.
    const second = observe(c, [
      ['pr.commented', 'comment@1'],
      ['pr.commented', 'comment@2'],
    ]);
    expect(second.result.baseline).toBe(false);
    expect(second.result.fresh.map((f) => f.change.observationKey)).toEqual(['comment@2']);
    const observed = second.events.filter((e) => e.type === 'source.observed');
    expect(observed).toHaveLength(1);
    expect(observed[0]?.payload).toMatchObject({ source: 'gh-mine', itemKey: 'o/r#1' });
  });

  test('each observation is reported once, however often it is seen', () => {
    const c = makeCore();
    withSource(c);
    observe(c, []);
    expect(observe(c, [['pr.ci_failed', 'ci_failed@abc']]).result.fresh).toHaveLength(1);
    expect(observe(c, [['pr.ci_failed', 'ci_failed@abc']]).result.fresh).toHaveLength(0);
    expect(observe(c, [['pr.ci_failed', 'ci_failed@def']]).result.fresh).toHaveLength(1);
  });

  test('snapshots follow the poll; an item that drops out loses its state', () => {
    const c = makeCore();
    withSource(c);
    observe(c, [], ['o/r#1', 'o/r#2']);
    expect([...c.query.sources.items('gh-mine').keys()].sort()).toEqual(['o/r#1', 'o/r#2']);
    observe(c, [], ['o/r#2']);
    expect([...c.query.sources.items('gh-mine').keys()]).toEqual(['o/r#2']);
    expect(c.query.sources.item({ source: 'gh-mine', key: 'o/r#2' }).snapshot).toEqual({
      key: 'o/r#2',
    });
  });

  test('names are unique; removing a source removes the subscriptions that name it', () => {
    const c = makeCore();
    withSource(c);
    expect(() => withSource(c)).toThrow();
    const task = c.cmd.tasks.create(c.ctx(), { title: 't' }).result.task;
    c.cmd.sources.addWatch(c.ctx(), {
      taskId: task.id,
      source: 'gh-mine',
      match: { kind: { eq: 'pr.ci_failed' } },
      actions: [{ do: 'wake_run' }],
    });
    c.cmd.sources.addWatch(c.ctx(), { match: {}, actions: [{ do: 'ask_user' }] });
    expect(c.query.sources.watches({}).items).toHaveLength(2);
    expect(c.query.sources.watches({ taskId: task.id }).items[0]?.until).toBe('task_closed');
    const out = c.cmd.sources.remove(c.ctx(), { source: 'gh-mine' });
    expect(out.result).toEqual({ removed: true, subscriptionsRemoved: 1 });
    expect(c.query.sources.watches({}).items.map((w) => w.sourceId)).toEqual([null]);
  });

  test('deleting a task removes its subscriptions', () => {
    const c = makeCore();
    withSource(c);
    const task = c.cmd.tasks.create(c.ctx(), { title: 't' }).result.task;
    const w = c.cmd.sources.addWatch(c.ctx(), {
      taskId: task.id,
      match: {},
      actions: [{ do: 'notify' }],
    }).result.subscription;
    c.cmd.tasks.delete(c.ctx(), { id: task.id });
    expect(c.query.sources.watches({}).items).toEqual([]);
    expect(c.query.events.read({ limit: 1000 }).some((e) => e.entityId === w.id)).toBe(false);
  });
});
