import { createCore, openDb, type CommandOutput, type Core, type Ctx } from '@captain/core';
import type { Ask } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { Bus } from '../src/bus.ts';
import { APPROVED, PlanReviews } from '../src/domains/plans/reviews.ts';
import { quietLog } from './helpers.ts';

// A clock that only moves when told, so "changed after the review closed" is exact.
function clock(): { now: () => string; tick: () => void } {
  let t = Date.parse('2026-12-16T10:00:00.000Z');
  return {
    now: () => new Date(t).toISOString(),
    tick: () => {
      t += 1000;
    },
  };
}

function setup() {
  const core = createCore(openDb(':memory:'));
  const bus = new Bus();
  const c = clock();
  const told: string[] = [];
  const reviews = new PlanReviews({
    core: () => core,
    bus,
    log: quietLog,
    now: c.now,
    settleMs: 0,
    tellCaptain: (text) => {
      told.push(text);
      return Promise.resolve();
    },
  });
  const ctx = (): Ctx => ({ actor: 'user', now: c.now() });
  const publish = <R>(out: CommandOutput<R>): R => {
    bus.emit('core.events', out.events);
    return out.result;
  };
  return { core, bus, c, told, reviews, ctx, publish };
}

const settle = () => new Promise((r) => setTimeout(r, 5));

function reviewsOf(core: Core, taskId: string): Ask[] {
  return core.query.asks.list({ taskId, limit: 50 }).items.filter((a) => a.kind === 'plan_review');
}

describe('plan reviews', () => {
  test('one review per draft tree; send back tells Captain; a change re-files; approve closes', async () => {
    const { core, c, told, reviews, ctx, publish } = setup();
    const root = core.cmd.tasks.create(ctx(), { title: 'Ship', phase: 'draft' }).result.task;
    const card = core.cmd.tasks.create(ctx(), { title: 'Typo' }).result.task;
    reviews.start();
    const kid = publish(
      core.cmd.tasks.create(ctx(), {
        title: 'API',
        parentId: root.id,
        brief: 'b',
        acceptance: 'a',
      }),
    );
    await settle();
    const [first] = reviewsOf(core, root.id);
    expect(reviewsOf(core, root.id)).toHaveLength(1);
    expect(first).toMatchObject({ state: 'open', routeTo: 'user', author: 'system' });
    expect(reviewsOf(core, card.id)).toEqual([]);

    c.tick();
    publish(core.cmd.asks.answer(ctx(), { id: first?.id ?? '', text: 'smaller steps' }));
    await settle();
    expect(told).toHaveLength(1);
    expect(told[0]).toContain('smaller steps');
    expect(told[0]).toContain('"Ship"');
    expect(reviewsOf(core, root.id).filter((a) => a.state === 'open')).toEqual([]);

    c.tick();
    publish(
      core.cmd.tasks.update(ctx(), {
        id: kid.task.id,
        expectVersion: kid.task.version,
        patch: { brief: 'b2' },
      }),
    );
    await settle();
    const open = reviewsOf(core, root.id).filter((a) => a.state === 'open');
    expect(open).toHaveLength(1);

    c.tick();
    const v = core.query.tasks.get({ id: root.id }).task.version;
    publish(core.cmd.plans.approve(ctx(), { id: root.id, expectVersion: v }));
    const closed = reviewsOf(core, root.id).find((a) => a.id === open[0]?.id);
    expect(closed).toMatchObject({ state: 'answered', answer: APPROVED });
    // Closing on approval is not a send back.
    expect(told).toHaveLength(1);
    reviews.stop();
  });

  test('a cancelled draft loses its review; dismissed stays closed until a change', () => {
    const { core, c, reviews, ctx, publish } = setup();
    const a = core.cmd.tasks.create(ctx(), { title: 'A', phase: 'draft' }).result.task;
    const b = core.cmd.tasks.create(ctx(), { title: 'B', phase: 'draft' }).result.task;
    reviews.start();
    const ra = reviewsOf(core, a.id)[0];
    const rb = reviewsOf(core, b.id)[0];
    expect(ra?.state).toBe('open');

    c.tick();
    publish(
      core.cmd.tasks.update(ctx(), {
        id: a.id,
        expectVersion: a.version,
        patch: { intent: 'cancelled' },
      }),
    );
    expect(reviewsOf(core, a.id)[0]?.state).toBe('dismissed');

    c.tick();
    publish(core.cmd.asks.dismiss(ctx(), { id: rb?.id ?? '' }));
    reviews.stop();
    reviews.start();
    expect(reviewsOf(core, b.id).filter((x) => x.state === 'open')).toEqual([]);
    reviews.stop();
  });

  test("Captain's draft split of an approved task is reviewed too; approving the drafts closes it", async () => {
    const { core, c, reviews, ctx, publish } = setup();
    const top = core.cmd.tasks.create(ctx(), { title: 'Card' }).result.task;
    reviews.start();
    expect(reviewsOf(core, top.id)).toEqual([]);
    c.tick();
    publish(
      core.cmd.tasks.create(ctx(), {
        title: 'Step',
        parentId: top.id,
        phase: 'draft',
        brief: 'b',
        acceptance: 'a',
      }),
    );
    await settle();
    expect(reviewsOf(core, top.id).map((a) => a.state)).toEqual(['open']);
    c.tick();
    const v = core.query.tasks.get({ id: top.id }).task.version;
    publish(core.cmd.plans.approve(ctx(), { id: top.id, expectVersion: v }));
    expect(reviewsOf(core, top.id)[0]).toMatchObject({ state: 'answered', answer: APPROVED });
    reviews.stop();
  });
});
