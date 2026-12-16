import { createCore, openDb, type Ctx } from '@captain/core';
import { RunIdSchema, type Event, type RunId, type RunState } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { Bus } from '../src/bus.ts';
import { FinishedTasks } from '../src/domains/scheduler/finished.ts';
import { quietLog } from './helpers.ts';

const ctx = (): Ctx => ({ actor: 'user', now: new Date().toISOString() });
const tick = () => new Promise((r) => setTimeout(r, 0));

describe('finished tasks free their workers', () => {
  test('done or cancelled by anyone stops live workers only, once', async () => {
    const core = createCore(openDb(':memory:'));
    const bus = new Bus();
    const stopped: RunId[] = [];
    const finished = new FinishedTasks({
      core: () => core,
      stopRun: (id) => {
        stopped.push(id);
        return Promise.resolve();
      },
      bus,
      log: quietLog,
    });
    finished.start();
    const publish = <T extends { events: readonly Event[] }>(out: T): T => {
      bus.emit('core.events', out.events);
      return out;
    };
    const run = (taskId: string, role: 'worker' | 'leader', to: RunState) => {
      const { run: r } = core.cmd.runs.create(ctx(), {
        taskId,
        role,
        adapter: 'claude-code',
        model: 'haiku',
        cwd: '/tmp',
        runToken: `tok-${role}-${taskId}-0123456789abcdef`,
        logPath: '/tmp/x.log',
      }).result;
      for (const s of ['starting', to] as const) {
        core.cmd.runs.transition(ctx(), {
          id: RunIdSchema.parse(r.id),
          to: s,
          confidence: 'certain',
        });
      }
      return r.id;
    };
    const set = (id: string, intent: 'verify' | 'done' | 'cancelled' | 'todo') => {
      const v = core.query.tasks.get({ id }).task.version;
      publish(core.cmd.tasks.update(ctx(), { id, expectVersion: v, patch: { intent } }));
    };

    const a = core.cmd.tasks.create(ctx(), { title: 'a' }).result.task;
    const b = core.cmd.tasks.create(ctx(), { title: 'b' }).result.task;
    const worker = run(a.id, 'worker', 'idle');
    run(a.id, 'leader', 'idle');
    const other = run(b.id, 'worker', 'working');

    const ask = (kind: 'stuck' | 'question') =>
      core.cmd.asks.create(ctx(), { kind, taskId: a.id, routeTo: 'user', body: kind }).result.ask
        .id;
    const stuck = ask('stuck');
    const question = ask('question');
    set(a.id, 'verify');
    await tick();
    expect(stopped).toEqual([]);
    set(a.id, 'done');
    await tick();
    expect(stopped).toEqual([worker]);
    // Leftover stuck asks close with the task; a question stays on record.
    expect(core.query.asks.get(stuck).ask.state).toBe('dismissed');
    expect(core.query.asks.get(question).ask.state).toBe('open');
    set(b.id, 'cancelled');
    await tick();
    expect(stopped).toEqual([worker, other]);

    finished.stop();
    set(b.id, 'todo');
    set(b.id, 'done');
    await tick();
    expect(stopped).toHaveLength(2);
  });
});
