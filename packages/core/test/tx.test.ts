import { CaptainError } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { makeCore } from './helpers.ts';

const count = (c: ReturnType<typeof makeCore>, table: string): unknown =>
  c.db.prepare(`SELECT count(*) FROM ${table}`).pluck().get();

describe('command()', () => {
  test('state and events commit together; events of one command share a cmd id', () => {
    const c = makeCore();
    const { result, events } = c.cmd.tasks.create(c.ctx(), { title: 'A' });
    expect(events).toHaveLength(1);
    expect(events[0]).toMatchObject({
      type: 'task.created',
      entity: 'task',
      entityId: result.task.id,
      actor: 'user',
    });
    expect(c.query.events.read({})).toEqual(events);
    const root = result.task;
    c.cmd.tasks.create(c.ctx(), { title: 'child', parentId: root.id });
    const out = c.cmd.tasks.archive(c.ctx(), { id: root.id });
    expect(new Set(out.events.map((e) => e.cmdId)).size).toBe(1);
  });

  test('a failing command writes nothing', () => {
    const c = makeCore();
    const { task } = c.cmd.tasks.create(c.ctx(), { title: 'A' }).result;
    const before = c.query.events.lastSeq();
    expect(() =>
      c.cmd.tasks.update(c.ctx(), { id: task.id, expectVersion: 5, patch: { title: 'B' } }),
    ).toThrow(CaptainError);
    expect(c.query.events.lastSeq()).toBe(before);
    expect(c.query.tasks.get({ id: task.id }).task.title).toBe('A');
  });

  test('dry run returns the exact result and events, then rolls back', () => {
    const c = makeCore();
    const dry = c.cmd.tasks.create(c.ctx({ dryRun: true }), { title: 'A' });
    expect(dry.result.task.title).toBe('A');
    expect(dry.events.map((e) => e.type)).toEqual(['task.created']);
    expect(count(c, 'tasks')).toBe(0);
    expect(count(c, 'events')).toBe(0);
  });

  test('idempotency: same key and params → stored result, no new writes', () => {
    const c = makeCore();
    const ctx = c.ctx({ idempotencyKey: 'k1' });
    const first = c.cmd.tasks.create(ctx, { title: 'A' });
    const again = c.cmd.tasks.create(c.ctx({ idempotencyKey: 'k1' }), { title: 'A' });
    expect(again.replayed).toBe(true);
    expect(again.events).toEqual([]);
    expect(again.result).toEqual(first.result);
    expect(count(c, 'tasks')).toBe(1);
  });

  test('idempotency: same key, different params → conflict; keys are per actor', () => {
    const c = makeCore();
    c.cmd.tasks.create(c.ctx({ idempotencyKey: 'k1' }), { title: 'A' });
    expect(() => c.cmd.tasks.create(c.ctx({ idempotencyKey: 'k1' }), { title: 'B' })).toThrow(
      expect.objectContaining({ code: 'conflict' }),
    );
    const other = c.cmd.tasks.create(c.ctx({ idempotencyKey: 'k1', actor: 'captain' }), {
      title: 'B',
    });
    expect(other.replayed).toBe(false);
  });

  test('idempotency records are pruned by age', () => {
    const c = makeCore();
    const ctx = c.ctx({ idempotencyKey: 'k1' });
    c.cmd.tasks.create(ctx, { title: 'A' });
    const out = c.cmd.meta.pruneIdempotency(c.ctx(), { olderThan: '2100-01-01T00:00:00.000Z' });
    expect(out.result.removed).toBe(1);
    expect(out.events).toEqual([]);
  });

  test('daemon epochs increase', () => {
    const c = makeCore();
    expect(c.cmd.meta.startDaemon(c.ctx({ actor: 'system' }), { version: 'x' }).result.epoch).toBe(
      1,
    );
    expect(c.cmd.meta.startDaemon(c.ctx({ actor: 'system' }), { version: 'x' }).result.epoch).toBe(
      2,
    );
  });
});
