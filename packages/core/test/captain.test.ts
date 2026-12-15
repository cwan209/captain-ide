import { describe, expect, test } from 'vitest';
import { createCore, openDb, replay } from '../src/index.ts';
import { makeCore, newToken, type TestCore } from './helpers.ts';

function captainRun(c: TestCore) {
  return c.cmd.runs.create(c.ctx(), {
    taskId: null,
    role: 'captain',
    adapter: 'claude-code',
    model: 'opus',
    cwd: '/w',
    runToken: newToken(),
    logPath: '/l',
  }).result.run;
}

describe('captain messages', () => {
  test('rows of a turn come back oldest first, with an event each', () => {
    const c = makeCore();
    const run = captainRun(c);
    const add = (kind: 'user_text' | 'assistant_text' | 'tool_call', body: string, ok?: boolean) =>
      c.cmd.captain.addMessage(c.ctx(), {
        runId: run.id,
        turnId: 'turn-1',
        origin: 'user',
        kind,
        body,
        ...(ok === undefined ? {} : { ok }),
      });
    const first = add('user_text', 'hi');
    expect(first.events.map((e) => [e.type, e.entity])).toEqual([
      ['captain.message_added', 'captain'],
    ]);
    add('tool_call', 'capi task tree', false);
    add('assistant_text', 'hello');
    const { items, nextCursor } = c.query.captain.history({});
    expect(items.map((m) => [m.kind, m.body, m.ok])).toEqual([
      ['user_text', 'hi', null],
      ['tool_call', 'capi task tree', false],
      ['assistant_text', 'hello', null],
    ]);
    expect(nextCursor).toBeNull();
  });

  test('pages go backwards from the newest', () => {
    const c = makeCore();
    const run = captainRun(c);
    for (let i = 0; i < 5; i++) {
      c.cmd.captain.addMessage(c.ctx(), {
        runId: run.id,
        turnId: `t${i}`,
        origin: 'agent',
        kind: 'user_text',
        body: `m${i}`,
      });
    }
    const p1 = c.query.captain.history({ limit: 2 });
    expect(p1.items.map((m) => m.body)).toEqual(['m3', 'm4']);
    const p2 = c.query.captain.history({ limit: 2, cursor: p1.nextCursor ?? '' });
    expect(p2.items.map((m) => m.body)).toEqual(['m1', 'm2']);
    expect(() => c.query.captain.history({ cursor: 'nope' })).toThrow(/bad cursor/);
  });

  test('only Captain runs have dock messages', () => {
    const c = makeCore();
    const task = c.cmd.tasks.create(c.ctx(), { title: 't' }).result.task;
    const worker = c.cmd.runs.create(c.ctx(), {
      taskId: task.id,
      role: 'worker',
      adapter: 'claude-code',
      model: 'sonnet',
      cwd: '/w',
      runToken: newToken(),
      logPath: '/l',
    }).result.run;
    expect(() =>
      c.cmd.captain.addMessage(c.ctx(), {
        runId: worker.id,
        turnId: 't',
        origin: 'user',
        kind: 'user_text',
        body: 'x',
      }),
    ).toThrow(/not a Captain run/);
  });

  test('latestRun is the newest Captain run; replay rebuilds the messages', () => {
    const c = makeCore();
    expect(c.query.captain.latestRun()).toBeNull();
    captainRun(c);
    const second = captainRun(c);
    expect(c.query.captain.latestRun()?.id).toBe(second.id);
    c.cmd.captain.addMessage(c.ctx(), {
      runId: second.id,
      turnId: 't',
      origin: 'captain_say',
      kind: 'assistant_text',
      body: 'PR is green',
    });
    const fresh = createCore(openDb(':memory:'));
    replay(fresh.db, c.query.events.read({ since: 0, limit: 1000 }));
    expect(fresh.query.captain.history({})).toEqual(c.query.captain.history({}));
  });
});

describe('captain checkpoints', () => {
  test('the latest one wins, survives a replay, and remembers whether it rotated', () => {
    const c = makeCore();
    expect(c.query.captain.latestCheckpoint()).toBeNull();
    const run = captainRun(c);
    c.cmd.captain.checkpoint(c.ctx(), { runId: null, note: 'a', digest: '# a', rotate: false });
    const out = c.cmd.captain.checkpoint(c.ctx({ actor: 'captain' }), {
      runId: run.id,
      note: 'b',
      digest: '# b',
      rotate: true,
    });
    expect(out.events.map((e) => [e.type, e.entity])).toEqual([
      ['captain.checkpointed', 'captain'],
    ]);
    expect(c.query.captain.latestCheckpoint()).toMatchObject({
      note: 'b',
      runId: run.id,
      rotate: true,
    });
    const fresh = createCore(openDb(':memory:'));
    replay(fresh.db, c.query.events.read({ since: 0, limit: 1000 }));
    expect(fresh.query.captain.latestCheckpoint()).toEqual(c.query.captain.latestCheckpoint());
  });
});
