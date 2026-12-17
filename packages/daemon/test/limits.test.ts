import { createCore, openDb } from '@captain/core';
import type { RunId } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import type { Caller } from '../src/server/identity.ts';
import { AgentLimits } from '../src/server/limits.ts';

const agent = (id: string) =>
  ({ kind: 'worker', actor: id, run: { id: id as RunId, taskId: null } }) as unknown as Caller;
const user = { kind: 'user', actor: 'user', run: null } as unknown as Caller;

describe('agent limits (§10.4)', () => {
  test('spawns per minute, per agent; the person is never limited', () => {
    let now = 0;
    const l = new AgentLimits(
      { spawnsPerMinute: 2, maxTreeDepth: 4, maxChildrenPerAgent: 8 },
      () => now,
    );
    l.spawn(agent('r_a'));
    l.spawn(agent('r_a'));
    expect(() => {
      l.spawn(agent('r_a'));
    }).toThrow(/limit 2/);
    l.spawn(agent('r_b'));
    for (let i = 0; i < 10; i++) l.spawn(user);
    now = 61_000;
    l.spawn(agent('r_a'));
  });

  test('tree depth counts from the top-level task', () => {
    const core = createCore(openDb(':memory:'));
    const ctx = { actor: 'user' as const, now: new Date().toISOString() };
    let parent = core.cmd.tasks.create(ctx, { title: 'd0' }).result.task.id;
    for (let d = 1; d <= 2; d++)
      parent = core.cmd.tasks.create(ctx, { title: `d${d}`, parentId: parent }).result.task.id;
    expect(core.query.tasks.depth(parent)).toBe(2);
    const l = new AgentLimits(
      { spawnsPerMinute: 6, maxTreeDepth: 3, maxChildrenPerAgent: 8 },
      () => 0,
    );
    l.createTask(agent('r_a'), undefined, core);
    const d3 = core.cmd.tasks.create(ctx, { title: 'd3', parentId: parent }).result.task.id;
    expect(() => {
      l.createTask(agent('r_a'), d3, core);
    }).toThrow(/depth 4/);
    l.createTask(user, d3, core);
  });

  test('Captain: drafts are free, approved tasks count per hour, not for life', () => {
    const core = createCore(openDb(':memory:'));
    const captain = {
      kind: 'captain',
      actor: 'captain',
      run: { id: 'r_c' as RunId, taskId: null },
    } as unknown as Caller;
    let now = Date.UTC(2026, 11, 16, 12);
    const l = new AgentLimits(
      { spawnsPerMinute: 6, maxTreeDepth: 4, maxChildrenPerAgent: 2 },
      () => now,
    );
    const make = (phase: 'draft' | 'approved') =>
      core.cmd.tasks.create(
        { actor: 'captain', now: new Date(now).toISOString() },
        { title: 'x', phase },
      );
    for (let i = 0; i < 5; i++) {
      l.createTask(captain, undefined, core, true);
      make('draft');
    }
    l.createTask(captain, undefined, core);
    make('approved');
    l.createTask(captain, undefined, core);
    make('approved');
    expect(() => {
      l.createTask(captain, undefined, core);
    }).toThrow(/limit 2/);
    l.createTask(captain, undefined, core, true);
    now += 3_601_000;
    l.createTask(captain, undefined, core);
  });
});
