import { createCore, openDb, type Ctx } from '@captain/core';
import { describe, expect, test } from 'vitest';
import { quietTree, routineEnd } from '../src/domains/captain/news.ts';
import { languageNudge } from '../src/domains/captain/service.ts';

const ctx = (): Ctx => ({ actor: 'user', now: new Date().toISOString() });

function setup() {
  const core = createCore(openDb(':memory:'));
  const task = (title: string, extra: Record<string, unknown> = {}) =>
    core.cmd.tasks.create(ctx(), { title, ...extra }).result.task;
  return { core, task, nodes: () => core.query.tasks.nodes() };
}

describe('what Captain hears about a tree', () => {
  test('a draft tree, or an approved tree a leader or the scheduler drives, is quiet', () => {
    const s = setup();
    const draft = s.task('Draft', { phase: 'draft' });
    const draftKid = s.task('Draft kid', { parentId: draft.id });
    expect(quietTree(s.nodes(), draftKid.id, false)).toBe(true);

    const root = s.task('Tree', { phase: 'approved' });
    const kid = s.task('Kid', { parentId: root.id, brief: 'b', acceptance: 'a' });
    const grandkid = s.task('Grandkid', { parentId: kid.id, brief: 'b', acceptance: 'a' });
    // Nobody drives it (manual mode, no leader yet): Captain follows it.
    expect(quietTree(s.nodes(), grandkid.id, false)).toBe(false);
    expect(quietTree(s.nodes(), grandkid.id, true)).toBe(true);
    const leader = s.core.cmd.runs.create(ctx(), {
      taskId: root.id,
      role: 'leader',
      adapter: 'claude-code',
      model: 'haiku',
      cwd: '/wt',
      runToken: 'tok-leader-0123456789abcdef',
      logPath: '/tmp/x.log',
    }).result.run;
    s.core.cmd.tasks.setLeader(ctx(), { id: root.id, runId: leader.id });
    expect(quietTree(s.nodes(), root.id, false)).toBe(true);

    // A simple task Captain started itself: not a tree, Captain waits on it.
    const simple = s.task('Simple', { phase: 'approved' });
    expect(quietTree(s.nodes(), simple.id, true)).toBe(false);

    // A one-step plan the person approved: the scheduler runs it, Captain hears only its end.
    const solo = s.task('Solo', { phase: 'draft', brief: 'b', acceptance: 'a' });
    expect(quietTree(s.nodes(), solo.id, true)).toBe(true);
    s.core.cmd.plans.approve(ctx(), { id: solo.id, expectVersion: 0 });
    const approved = (id: string) => s.core.query.events.approvedFromDraft(id);
    expect(quietTree(s.nodes(), solo.id, true, approved)).toBe(true);
    expect(quietTree(s.nodes(), solo.id, false, approved)).toBe(false);
    expect(quietTree(s.nodes(), simple.id, true, approved)).toBe(false);
  });

  test('routine ends: stops, finished reviewers, handed-over work; not a worker that left early', () => {
    const killed = { state: 'killed', role: 'worker' } as const;
    expect(routineEnd({ ...killed, lastSignal: 'process:exit' }, 'todo')).toBe(true);
    expect(routineEnd({ ...killed, lastSignal: 'user:stop' }, 'todo')).toBe(true);
    expect(routineEnd({ ...killed, lastSignal: 'spawn_failed' }, 'todo')).toBe(false);
    expect(routineEnd({ ...killed, lastSignal: 'reconciler:never_started' }, 'todo')).toBe(false);

    const exited = { state: 'exited', lastSignal: 'process:exit' } as const;
    expect(routineEnd({ ...exited, role: 'verifier' }, 'todo')).toBe(true);
    expect(routineEnd({ ...exited, role: 'worker' }, 'verify')).toBe(true);
    expect(routineEnd({ ...exited, role: 'worker' }, 'done')).toBe(true);
    expect(routineEnd({ ...exited, role: 'leader' }, 'cancelled')).toBe(true);
    expect(routineEnd({ ...exited, role: 'worker' }, 'todo')).toBe(false);
    expect(routineEnd({ ...exited, role: 'leader' }, 'blocked')).toBe(false);
    expect(routineEnd({ state: 'interrupted', lastSignal: null, role: 'worker' }, 'done')).toBe(
      false,
    );
  });
});

describe('language of a turn', () => {
  test('a person writing Chinese gets the reminder after their words; others none', () => {
    expect(languageNudge('给 tinyshop 加一个 count 接口')).toContain('中文');
    expect(languageNudge('add a count endpoint')).toBeUndefined();
  });
});
