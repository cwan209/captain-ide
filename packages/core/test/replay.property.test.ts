import {
  CaptainError,
  RUN_TRANSITIONS,
  RunStateSchema,
  TaskIntentSchema,
  type Ask,
  type Run,
  type Task,
} from '@captain/protocol';
import fc from 'fast-check';
import { describe, expect, test } from 'vitest';
import { openDb, replay, type Db } from '../src/index.ts';
import { makeCore, newToken, type TestCore } from './helpers.ts';

/**
 * Random command sequences against one database, then a rebuild from its event log into an empty
 * one: the state tables must match (§5.1). Ops pick their targets by index into what exists, so
 * most of them hit real rows; the ones the domain refuses (cycles, CAS, illegal transitions) are
 * part of the point: a refused command must leave no trace in either the tables or the log.
 */
const w = <T>(weight: number, arbitrary: fc.Arbitrary<T>) => ({ weight, arbitrary });
const op = fc.oneof(
  w(
    4,
    fc.record({
      k: fc.constant('task'),
      parent: fc.option(fc.nat()),
      draft: fc.boolean(),
      before: fc.option(fc.nat()),
    }),
  ),
  w(
    2,
    fc.record({
      k: fc.constant('update'),
      i: fc.nat(),
      stale: fc.boolean(),
      intent: fc.constantFrom(...TaskIntentSchema.options),
      title: fc.option(fc.string({ minLength: 1, maxLength: 8 })),
    }),
  ),
  w(1, fc.record({ k: fc.constant('move'), i: fc.nat(), parent: fc.option(fc.nat()) })),
  w(2, fc.record({ k: fc.constant('dep'), a: fc.nat(), b: fc.nat(), remove: fc.boolean() })),
  w(1, fc.record({ k: fc.constant('log'), i: fc.nat() })),
  w(1, fc.record({ k: fc.constant('archive'), i: fc.nat(), undo: fc.boolean() })),
  w(1, fc.record({ k: fc.constant('delete'), i: fc.nat() })),
  w(2, fc.record({ k: fc.constant('run'), i: fc.nat() })),
  // Mostly legal steps, so runs travel the whole machine; sometimes any state, to hit refusals.
  w(
    4,
    fc.record({
      k: fc.constant('transition'),
      r: fc.nat(),
      next: fc.nat(),
      any: fc.option(fc.constantFrom(...RunStateSchema.options), { freq: 5 }),
    }),
  ),
  w(1, fc.record({ k: fc.constant('usage'), r: fc.nat(), tokens: fc.nat(1_000_000) })),
  w(1, fc.record({ k: fc.constant('takeover'), r: fc.nat(), on: fc.boolean() })),
  w(1, fc.record({ k: fc.constant('touch'), r: fc.nat() })),
  w(1, fc.record({ k: fc.constant('ask'), i: fc.option(fc.nat()), toUser: fc.boolean() })),
  w(1, fc.record({ k: fc.constant('answer'), a: fc.nat(), dismiss: fc.boolean() })),
  w(1, fc.record({ k: fc.constant('epoch') })),
  w(1, fc.record({ k: fc.constant('dry'), i: fc.nat() })),
);
type Op = typeof op extends fc.Arbitrary<infer T> ? T : never;

function pick<T>(list: readonly T[], i: number): T | undefined {
  return list.length === 0 ? undefined : list[i % list.length];
}

function exec(c: TestCore, o: Op, tasks: Task[], runs: Run[], asks: Ask[]): void {
  const task = (i: number) => pick(tasks, i);
  const current = (i: number) => {
    const t = task(i);
    return t === undefined ? undefined : c.query.tasks.get({ id: t.id }).task;
  };
  switch (o.k) {
    case 'task': {
      const parent = o.parent === null ? undefined : task(o.parent);
      const before = o.before === null ? undefined : task(o.before);
      tasks.push(
        c.cmd.tasks.create(c.ctx(), {
          title: `t${tasks.length}`,
          ...(parent === undefined ? {} : { parentId: parent.id }),
          ...(before === undefined ? {} : { before: before.id }),
          ...(o.draft ? { phase: 'draft' as const } : {}),
        }).result.task,
      );
      return;
    }
    case 'update': {
      const t = current(o.i);
      if (t === undefined) return;
      c.cmd.tasks.update(c.ctx(), {
        id: t.id,
        expectVersion: t.version + (o.stale ? 1 : 0),
        patch: { intent: o.intent, ...(o.title === null ? {} : { title: o.title }) },
      });
      return;
    }
    case 'move': {
      const t = current(o.i);
      if (t === undefined) return;
      const parent = o.parent === null ? undefined : task(o.parent);
      c.cmd.tasks.move(c.ctx(), {
        id: t.id,
        expectVersion: t.version,
        newParentId: parent?.id ?? null,
      });
      return;
    }
    case 'dep': {
      const a = task(o.a);
      const b = task(o.b);
      if (a === undefined || b === undefined) return;
      const p = { blockerId: a.id, blockedId: b.id };
      if (o.remove) c.cmd.tasks.removeDep(c.ctx(), p);
      else c.cmd.tasks.addDep(c.ctx(), p);
      return;
    }
    case 'log': {
      const t = task(o.i);
      if (t !== undefined) c.cmd.tasks.log(c.ctx(), { id: t.id, kind: 'note', text: 'n' });
      return;
    }
    case 'archive': {
      const t = task(o.i);
      if (t === undefined) return;
      if (o.undo) c.cmd.tasks.unarchive(c.ctx(), { id: t.id });
      else c.cmd.tasks.archive(c.ctx(), { id: t.id });
      return;
    }
    case 'delete': {
      const t = task(o.i);
      if (t === undefined) return;
      c.cmd.tasks.delete(c.ctx(), { id: t.id });
      return;
    }
    case 'run': {
      const t = task(o.i);
      if (t === undefined) return;
      runs.push(
        c.cmd.runs.create(c.ctx(), {
          taskId: t.id,
          role: 'worker',
          adapter: 'claude-code',
          model: 'sonnet',
          cwd: '/w',
          runToken: newToken(),
          logPath: '/l',
        }).result.run,
      );
      return;
    }
    case 'transition': {
      const picked = pick(runs, o.r);
      if (picked === undefined) return;
      const from = c.query.runs.get({ id: picked.id }).run.state;
      const to = o.any ?? pick(RUN_TRANSITIONS[from], o.next);
      if (to === undefined) return;
      c.cmd.runs.transition(c.ctx(), { id: picked.id, to, confidence: 'certain', signal: 's' });
      return;
    }
    case 'usage': {
      const r = pick(runs, o.r);
      if (r !== undefined)
        c.cmd.runs.usage(c.ctx(), { id: r.id, tokensIn: o.tokens, ctxPct: 12.5 });
      return;
    }
    case 'takeover': {
      const r = pick(runs, o.r);
      if (r !== undefined) c.cmd.runs.update(c.ctx(), { id: r.id, takenOver: o.on });
      return;
    }
    case 'touch': {
      const r = pick(runs, o.r);
      if (r !== undefined)
        c.cmd.runs.touch(c.ctx(), { id: r.id, signal: 'hook', outputAt: c.ctx().now });
      return;
    }
    case 'ask': {
      const t = o.i === null ? undefined : task(o.i);
      asks.push(
        c.cmd.asks.create(c.ctx(), {
          body: 'q?',
          ...(t === undefined ? {} : { taskId: t.id }),
          routeTo: o.toUser ? 'user' : 'captain',
        }).result.ask,
      );
      return;
    }
    case 'answer': {
      const a = pick(asks, o.a);
      if (a === undefined) return;
      if (o.dismiss) c.cmd.asks.dismiss(c.ctx(), { id: a.id, reason: 'r' });
      else c.cmd.asks.answer(c.ctx(), { id: a.id, text: 'yes' });
      return;
    }
    case 'epoch':
      c.cmd.meta.startDaemon(c.ctx({ actor: 'system' }), { version: 'test' });
      return;
    case 'dry': {
      const t = task(o.i);
      c.cmd.tasks.create(c.ctx({ dryRun: true }), {
        title: 'dry',
        ...(t === undefined ? {} : { parentId: t.id }),
      });
      return;
    }
  }
}

const VOLATILE_RUN_COLUMNS = ['run_token', 'last_signal', 'last_signal_at', 'last_output_at'];

/** Every state column except what the log deliberately leaves out (see events/replay.ts). */
function snapshot(db: Db) {
  const all = (sql: string) => db.prepare(sql).all();
  return {
    tasks: all('SELECT * FROM tasks ORDER BY id'),
    deps: all('SELECT * FROM task_deps ORDER BY blocker_id, blocked_id'),
    runs: all('SELECT * FROM runs ORDER BY id').map((r) => {
      const cols = Object.entries(r as Record<string, unknown>);
      return Object.fromEntries(cols.filter(([k]) => !VOLATILE_RUN_COLUMNS.includes(k)));
    }),
    asks: all('SELECT * FROM asks ORDER BY id'),
    // Crash and clean-exit bookkeeping (§7.5) is not history; only the epoch is replayed.
    meta: all("SELECT * FROM meta WHERE k = 'daemon_epoch'"),
  };
}

describe('event log is complete', () => {
  test(
    'replaying the log rebuilds the state tables; refused commands leave no trace',
    { timeout: 60_000 },
    () => {
      fc.assert(
        fc.property(
          fc.integer({ min: 1, max: 1 << 30 }),
          fc.array(op, { minLength: 10, maxLength: 120, size: 'max' }),
          (seed, ops) => {
            const c = makeCore(seed);
            const tasks: Task[] = [];
            const runs: Run[] = [];
            const asks: Ask[] = [];
            for (const o of ops) {
              const before = snapshot(c.db);
              const seq = c.query.events.lastSeq();
              try {
                exec(c, o, tasks, runs, asks);
              } catch (e) {
                if (!(e instanceof CaptainError)) throw e;
                expect(c.query.events.lastSeq()).toBe(seq);
                expect(snapshot(c.db)).toEqual(before);
              }
            }
            const fresh = openDb(':memory:');
            replay(fresh, c.query.events.read({ limit: 1_000_000 }));
            expect(snapshot(fresh)).toEqual(snapshot(c.db));
          },
        ),
        { numRuns: 100 },
      );
    },
  );

  test('CAS: a write with any version but the current one is refused and changes nothing', () => {
    fc.assert(
      fc.property(fc.nat(20), fc.nat(20), (writes, guess) => {
        const c = makeCore();
        let t = c.cmd.tasks.create(c.ctx(), { title: 'x' }).result.task;
        for (let i = 0; i < writes; i++) {
          t = c.cmd.tasks.update(c.ctx(), {
            id: t.id,
            expectVersion: t.version,
            patch: { title: `v${i}` },
          }).result.task;
        }
        const attempt = () =>
          c.cmd.tasks.update(c.ctx(), { id: t.id, expectVersion: guess, patch: { title: 'new' } });
        if (guess === t.version) {
          expect(attempt().result.task.version).toBe(t.version + 1);
        } else {
          expect(attempt).toThrow(expect.objectContaining({ code: 'conflict' }));
          expect(c.query.tasks.get({ id: t.id }).task.version).toBe(t.version);
        }
      }),
    );
  });
});
