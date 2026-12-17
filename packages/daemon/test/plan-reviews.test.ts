import { createCore, openDb, type CommandOutput, type Core, type Ctx } from '@captain/core';
import { PLAN_REVIEW_SEND_BACK, type Ask, type Run } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { Bus } from '../src/bus.ts';
import { APPROVED, NOTE_MARK, PlanReviews } from '../src/domains/plans/reviews.ts';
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
    tellCaptain: (text) => {
      told.push(text);
      return Promise.resolve();
    },
  });
  const ctx = (): Ctx => ({ actor: 'captain', now: c.now() });
  const publish = <R>(out: CommandOutput<R>): R => {
    bus.emit('core.events', out.events);
    return out.result;
  };
  const captainIdle = () => {
    bus.emit('run.changed', { role: 'captain', state: 'idle' } as Run);
  };
  return { core, c, told, reviews, ctx, publish, captainIdle };
}

const settle = () => new Promise((r) => setTimeout(r, 5));

function reviewsOf(core: Core, taskId: string): Ask[] {
  return core.query.asks.list({ taskId, limit: 50 }).items.filter((a) => a.kind === 'plan_review');
}

describe('plan reviews', () => {
  test('filed on submit only; send back tells Captain; submit again re-files; approve closes', async () => {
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
    // Building the tree files nothing: half a plan must not be approvable.
    expect(reviewsOf(core, root.id)).toEqual([]);

    const { ask: first } = reviews.submit(kid.task.id, 'look at the API split', 'captain');
    expect(first).toMatchObject({ state: 'open', routeTo: 'user', author: 'captain' });
    expect(first.taskId).toBe(root.id);
    expect(first.body).toContain(`${NOTE_MARK}look at the API split`);
    // Submitting twice files one review.
    expect(reviews.submit(root.id, undefined, 'captain').ask.id).toBe(first.id);
    // A new note replaces the open review: the card shows the latest one.
    const renoted = reviews.submit(root.id, 'look at the API split', 'captain').ask;
    expect(renoted.id).toBe(first.id);
    expect(() => reviews.submit(card.id, undefined, 'captain')).toThrow(/no draft plan/);

    c.tick();
    publish(core.cmd.asks.answer(ctx(), { id: first.id, text: 'smaller steps' }));
    await settle();
    expect(told).toHaveLength(1);
    expect(told[0]).toContain('smaller steps');
    expect(told[0]).toContain('capi plan submit');
    expect(reviewsOf(core, root.id).filter((a) => a.state === 'open')).toEqual([]);

    c.tick();
    const { ask: second } = reviews.submit(root.id, 'split it', 'captain');
    expect(second.id).not.toBe(first.id);

    c.tick();
    const v = core.query.tasks.get({ id: root.id }).task.version;
    publish(core.cmd.plans.approve(ctx(), { id: root.id, expectVersion: v }));
    expect(reviewsOf(core, root.id).find((a) => a.id === second.id)).toMatchObject({
      state: 'answered',
      answer: APPROVED,
    });
    // Closing on approval is not a send back.
    expect(told).toHaveLength(1);
    reviews.stop();
  });

  test('a Captain turn that ends without submitting still files, once, and not after a send back', () => {
    const { core, c, reviews, ctx, publish, captainIdle } = setup();
    const a = core.cmd.tasks.create(ctx(), { title: 'A', phase: 'draft' }).result.task;
    reviews.start();
    captainIdle();
    const [ra] = reviewsOf(core, a.id);
    expect(ra?.author).toBe('system');
    captainIdle();
    expect(reviewsOf(core, a.id)).toHaveLength(1);

    c.tick();
    publish(core.cmd.asks.answer(ctx(), { id: ra?.id ?? '', text: 'no' }));
    captainIdle();
    expect(reviewsOf(core, a.id).filter((x) => x.state === 'open')).toEqual([]);
    c.tick();
    publish(
      core.cmd.tasks.update(ctx(), { id: a.id, expectVersion: a.version, patch: { brief: 'v2' } }),
    );
    captainIdle();
    expect(reviewsOf(core, a.id).filter((x) => x.state === 'open')).toHaveLength(1);
    reviews.stop();
  });

  test('a cancelled draft loses its review', () => {
    const { core, c, reviews, ctx, publish } = setup();
    const a = core.cmd.tasks.create(ctx(), { title: 'A', phase: 'draft' }).result.task;
    reviews.start();
    reviews.submit(a.id, undefined, 'captain');
    c.tick();
    publish(
      core.cmd.tasks.update(ctx(), {
        id: a.id,
        expectVersion: a.version,
        patch: { intent: 'cancelled' },
      }),
    );
    expect(reviewsOf(core, a.id)[0]?.state).toBe('dismissed');
    reviews.stop();
  });

  test("Captain's draft split of an approved task is reviewed too; approving the drafts closes it", () => {
    const { core, c, reviews, ctx, publish } = setup();
    const top = core.cmd.tasks.create(ctx(), { title: 'Card' }).result.task;
    reviews.start();
    expect(() => reviews.submit(top.id, undefined, 'captain')).toThrow(/no draft plan/);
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
    reviews.submit(top.id, undefined, 'captain');
    expect(reviewsOf(core, top.id).map((a) => a.state)).toEqual(['open']);
    c.tick();
    const v = core.query.tasks.get({ id: top.id }).task.version;
    publish(core.cmd.plans.approve(ctx(), { id: top.id, expectVersion: v }));
    expect(reviewsOf(core, top.id)[0]).toMatchObject({ state: 'answered', answer: APPROVED });
    reviews.stop();
  });

  test('resubmitting with a new note replaces the open review', () => {
    const { core, reviews, ctx } = setup();
    const root = core.cmd.tasks.create(ctx(), { title: 'Ship', phase: 'draft' }).result.task;
    const first = reviews.submit(root.id, 'first take', 'captain').ask;
    const second = reviews.submit(root.id, 'split the API as asked', 'captain').ask;
    expect(second.id).not.toBe(first.id);
    expect(second.body).toContain('split the API as asked');
    expect(core.query.asks.get(first.id).ask.state).toBe('dismissed');
    expect(reviewsOf(core, root.id).filter((a) => a.state === 'open')).toHaveLength(1);
  });

  test('a plan the person drafted: no send back, not filed by the Captain net, a CLI answer stays put', async () => {
    const { core, told, reviews, publish, captainIdle } = setup();
    const me = (): Ctx => ({ actor: 'user', now: new Date().toISOString() });
    const root = publish(core.cmd.tasks.create(me(), { title: 'Mine', phase: 'draft' })).task;
    publish(
      core.cmd.tasks.create(me(), {
        title: 'Step',
        parentId: root.id,
        brief: 'b',
        acceptance: 'a',
      }),
    );
    reviews.start();
    captainIdle();
    await settle();
    expect(reviewsOf(core, root.id)).toEqual([]);

    const { ask } = reviews.submit(root.id, undefined, 'user');
    expect(ask.body).not.toContain(PLAN_REVIEW_SEND_BACK);
    expect(ask.body).toContain('Comment on it in the plan page');
    publish(core.cmd.asks.answer(me(), { id: ask.id, text: 'hm' }));
    await settle();
    expect(told).toEqual([]);
  });

  test("captainDraft: a live draft tree Captain made, not the person's, not once approved", () => {
    const { core, reviews, ctx } = setup();
    const me = (): Ctx => ({ actor: 'user', now: new Date().toISOString() });
    const mine = core.cmd.tasks.create(me(), { title: 'Mine', phase: 'draft' }).result.task;
    const myStep = core.cmd.tasks.create(me(), { title: 'Step', parentId: mine.id }).result.task;
    expect(reviews.captainDraft(myStep.id)).toBe(false);
    const root = core.cmd.tasks.create(ctx(), { title: 'Ship', phase: 'draft' }).result.task;
    const kid = core.cmd.tasks.create(ctx(), {
      title: 'API',
      parentId: root.id,
      brief: 'b',
      acceptance: 'a',
    }).result.task;
    expect(reviews.captainDraft(root.id)).toBe(true);
    expect(reviews.captainDraft(kid.id)).toBe(true);
    core.cmd.tasks.update(ctx(), {
      id: root.id,
      expectVersion: root.version,
      patch: { acceptance: 'a' },
    });
    core.cmd.plans.approve(me(), { id: root.id, expectVersion: root.version + 1 });
    expect(reviews.captainDraft(kid.id)).toBe(false);
  });
});
