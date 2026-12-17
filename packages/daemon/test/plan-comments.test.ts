import { createCore, openDb, type CommandOutput, type Ctx } from '@captain/core';
import type { Run } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { Bus } from '../src/bus.ts';
import { CommentRouting } from '../src/domains/plans/comments.ts';
import { quietLog } from './helpers.ts';

function setup(leader: Run | null = null, failRun = false) {
  const core = createCore(openDb(':memory:'));
  const bus = new Bus();
  const captain: string[] = [];
  const runs: { id: string; text: string }[] = [];
  const routing = new CommentRouting({
    core: () => core,
    bus,
    log: quietLog,
    tellCaptain: (text) => {
      captain.push(text);
      return Promise.resolve();
    },
    sendToRun: (id, text) => {
      if (failRun) return Promise.reject(new Error('run ended'));
      runs.push({ id, text });
      return Promise.resolve();
    },
    leaderFor: () => leader,
    batchMs: 60_000,
  });
  let s = 0;
  const ctx = (actor: Ctx['actor'] = 'user'): Ctx => ({
    actor,
    now: new Date(Date.UTC(2026, 11, 17, 8, 0, ++s)).toISOString(),
  });
  const publish = <R>(out: CommandOutput<R>): R => {
    bus.emit('core.events', out.events);
    return out.result;
  };
  routing.start();
  return { core, routing, captain, runs, ctx, publish };
}

describe('plan comment routing', () => {
  test("the person's comments on a draft go to Captain, batched into one message", async () => {
    const { core, routing, captain, ctx, publish } = setup();
    const root = core.cmd.tasks.create(ctx(), { title: 'Ship', phase: 'draft' }).result.task;
    const kid = core.cmd.tasks.create(ctx(), {
      title: 'API',
      parentId: root.id,
      brief: 'Retry 3 times.',
    }).result.task;
    publish(
      core.cmd.comments.add(ctx(), {
        taskId: kid.id,
        field: 'brief',
        quote: '3 times',
        body: 'why 3?',
      }),
    );
    const t = publish(
      core.cmd.comments.add(ctx(), { taskId: root.id, field: 'node', body: 'too big' }),
    ).thread;
    publish(core.cmd.comments.reply(ctx(), { threadId: t.id, body: 'split it' }));
    // Captain's own reply is not echoed back to it.
    publish(core.cmd.comments.reply(ctx('captain'), { threadId: t.id, body: 'ok' }));
    expect(captain).toEqual([]);
    await routing.flush();
    expect(captain).toHaveLength(1);
    const msg = captain[0] ?? '';
    expect(msg).toContain('[plan comments]');
    expect(msg).toContain('"API"');
    expect(msg).toContain('> 3 times');
    expect(msg).toContain('why 3?');
    expect(msg).toContain('too big');
    expect(msg).toContain('split it');
    expect(msg).not.toContain('\n  ok');
    expect(msg).toContain('capi comment resolve');
    routing.stop();
  });

  test('approved work goes to its leader; if the run is gone, to Captain', async () => {
    const leader = { id: 'r_0000000000000000000000000000000a', role: 'leader' } as Run;
    const a = setup(leader);
    const task = a.core.cmd.tasks.create(a.ctx(), { title: 'Live' }).result.task;
    a.publish(a.core.cmd.comments.add(a.ctx(), { taskId: task.id, field: 'node', body: 'faster' }));
    await a.routing.flush();
    expect(a.runs.map((r) => r.id)).toEqual([leader.id]);
    expect(a.captain).toEqual([]);

    const b = setup(leader, true);
    const t2 = b.core.cmd.tasks.create(b.ctx(), { title: 'Live' }).result.task;
    b.publish(b.core.cmd.comments.add(b.ctx(), { taskId: t2.id, field: 'node', body: 'faster' }));
    await b.routing.flush();
    expect(b.captain).toHaveLength(1);
    a.routing.stop();
    b.routing.stop();
  });

  test("agents' and checks' threads are not routed", async () => {
    const { core, routing, captain, runs, ctx, publish } = setup();
    const task = core.cmd.tasks.create(ctx(), { title: 'X', phase: 'draft' }).result.task;
    publish(
      core.cmd.comments.add(ctx('system'), {
        taskId: task.id,
        field: 'node',
        body: 'gap',
        label: 'missing_work',
      }),
    );
    await routing.flush();
    expect([...captain, ...runs]).toEqual([]);
    routing.stop();
  });

  test('a task deleted while its comment waits: the batch still goes out, nothing throws', async () => {
    const { core, routing, captain, ctx, publish } = setup();
    const root = core.cmd.tasks.create(ctx(), { title: 'Ship', phase: 'draft' }).result.task;
    const kid = core.cmd.tasks.create(ctx(), { title: 'Gone', parentId: root.id }).result.task;
    publish(core.cmd.comments.add(ctx(), { taskId: kid.id, field: 'node', body: 'drop it' }));
    core.cmd.tasks.delete(ctx(), { id: kid.id });
    await routing.flush();
    expect(captain).toHaveLength(1);
    expect(captain[0]).toContain('deleted task');
    routing.stop();
  });

  test('a plan sent back drops what still waits for Captain on that tree only', async () => {
    const { core, routing, captain, ctx, publish } = setup();
    const a = core.cmd.tasks.create(ctx(), { title: 'A', phase: 'draft' }).result.task;
    const b = core.cmd.tasks.create(ctx(), { title: 'B', phase: 'draft' }).result.task;
    publish(core.cmd.comments.add(ctx(), { taskId: a.id, field: 'node', body: 'on A' }));
    publish(core.cmd.comments.add(ctx(), { taskId: b.id, field: 'node', body: 'on B' }));
    routing.discardFor(a.id);
    await routing.flush();
    expect(captain).toHaveLength(1);
    expect(captain[0]).toContain('on B');
    expect(captain[0]).not.toContain('on A');
    routing.discardFor(b.id);
    routing.stop();
  });
});
