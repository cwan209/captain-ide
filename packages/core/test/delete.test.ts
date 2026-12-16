import { describe, expect, test } from 'vitest';
import { openDb, replay } from '../src/index.ts';
import { makeCore, newToken, type TestCore } from './helpers.ts';

const newTask = (c: TestCore, title: string, parentId?: string) =>
  c.cmd.tasks.create(c.ctx(), { title, ...(parentId === undefined ? {} : { parentId }) }).result
    .task;

const endedRun = (c: TestCore, taskId: string, logPath: string, resumedFrom?: string) => {
  const run = c.cmd.runs.create(c.ctx(), {
    taskId,
    role: 'worker',
    adapter: 'claude-code',
    model: 'sonnet',
    cwd: '/w',
    runToken: newToken(),
    logPath,
    ...(resumedFrom === undefined ? {} : { resumedFrom }),
  }).result.run;
  c.cmd.runs.transition(c.ctx(), { id: run.id, to: 'killed', confidence: 'certain' });
  return run;
};

const tables = (c: TestCore) => ({
  tasks: c.db.prepare('SELECT * FROM tasks ORDER BY id').all(),
  deps: c.db.prepare('SELECT * FROM task_deps ORDER BY 1, 2').all(),
  runs: c.db.prepare('SELECT * FROM runs ORDER BY id').all(),
  asks: c.db.prepare('SELECT * FROM asks ORDER BY id').all(),
});

function world() {
  const c = makeCore();
  const root = newTask(c, 'doomed');
  const child = newTask(c, 'child', root.id);
  const keep = newTask(c, 'keep');
  const movedOut = newTask(c, 'moved out', child.id);
  c.cmd.tasks.move(c.ctx(), { id: movedOut.id, expectVersion: 0, newParentId: null });
  c.cmd.tasks.addDep(c.ctx(), { blockerId: child.id, blockedId: keep.id });
  // keep blocking root would deadlock (root's subtree includes child, which keep waits on).
  c.cmd.tasks.addDep(c.ctx(), { blockerId: movedOut.id, blockedId: root.id });
  const r1 = endedRun(c, child.id, '/logs/r1.log');
  // A run elsewhere that resumed a doomed run (unusual, but must not leave a dangling reference).
  const r2 = endedRun(c, keep.id, '/logs/r2.log', r1.id);
  c.cmd.asks.create(c.ctx(), { body: 'q', taskId: child.id });
  c.cmd.asks.create(c.ctx(), { body: 'from the doomed run', runId: r1.id });
  const keptAsk = c.cmd.asks.create(c.ctx(), { body: 'kept', taskId: keep.id }).result.ask;
  return { c, root, child, keep, movedOut, r1, r2, keptAsk };
}

describe('task.delete', () => {
  test('removes the subtree, its runs, asks and deps, and every event about them', () => {
    const { c, root, child, keep, movedOut, r1, r2, keptAsk } = world();
    const out = c.cmd.tasks.delete(c.ctx(), { id: root.id });
    expect(out.result).toMatchObject({
      root: { id: root.id, title: 'doomed' },
      tasks: 2,
      runs: 1,
      asks: 2,
      logPaths: ['/logs/r1.log'],
    });
    expect(out.events.map((e) => e.type)).toEqual(['run.updated', 'task.deleted']);

    const t = tables(c);
    expect(t.tasks.map((r) => (r as { id: string }).id).sort()).toEqual(
      [keep.id, movedOut.id].sort(),
    );
    expect(t.deps).toEqual([]);
    expect(t.runs.map((r) => (r as { id: string }).id)).toEqual([r2.id]);
    expect(t.asks.map((r) => (r as { id: string }).id)).toEqual([keptAsk.id]);
    expect(c.query.runs.get({ id: r2.id }).run.resumedFrom).toBeNull();

    const log = c.query.events.read({ limit: 10_000 });
    const gone = new Set<string>([root.id, child.id, r1.id]);
    expect(log.filter((e) => gone.has(e.entityId) && e.type !== 'task.deleted')).toEqual([]);
    expect(JSON.stringify(log.filter((e) => e.type === 'task.deps_changed'))).not.toContain(
      child.id,
    );
    expect(log.at(-1)).toMatchObject({
      type: 'task.deleted',
      entityId: root.id,
      payload: { title: 'doomed', tasks: 2, runs: 1, asks: 2 },
    });

    const fresh = openDb(':memory:');
    replay(fresh, log);
    const rebuilt = tables({ ...c, db: fresh });
    const live = tables(c);
    const strip = (rows: unknown[]) =>
      rows.map((r) => ({
        ...(r as object),
        run_token: '',
        last_signal: null,
        last_signal_at: null,
      }));
    expect({ ...rebuilt, runs: strip(rebuilt.runs) }).toEqual({ ...live, runs: strip(live.runs) });
  });

  test('a child archived with the root and moved out before the delete stays archived', () => {
    const c = makeCore();
    const root = newTask(c, 'root');
    const child = newTask(c, 'child', root.id);
    c.cmd.tasks.archive(c.ctx(), { id: root.id });
    c.cmd.tasks.move(c.ctx(), { id: child.id, expectVersion: 1, newParentId: null });
    c.cmd.tasks.delete(c.ctx(), { id: root.id });
    expect(c.query.tasks.get({ id: child.id }).task.archivedAt).not.toBeNull();
    const fresh = openDb(':memory:');
    replay(fresh, c.query.events.read({ limit: 10_000 }));
    expect(tables({ ...c, db: fresh }).tasks).toEqual(tables(c).tasks);
  });

  test('records a cleanup job for the log files, which the daemon reports on', () => {
    const { c, root } = world();
    const { cleanupJobId } = c.cmd.tasks.delete(c.ctx(), { id: root.id }).result;
    expect(cleanupJobId).not.toBeNull();
    expect(c.query.cleanup.pending().map((j) => j.id)).toEqual([cleanupJobId]);
    const id = cleanupJobId ?? '';
    const failed = c.cmd.cleanup.report(c.ctx(), {
      id,
      results: [{ target: '/logs/r1.log', error: 'EACCES' }],
    });
    expect(failed.result.job.state).toBe('needs_attention');
    expect(failed.events).toEqual([]);
    const ok = c.cmd.cleanup.report(c.ctx(), { id, results: [{ target: '/logs/r1.log' }] });
    expect(ok.result.job).toMatchObject({ state: 'done', items: [{ done: true }] });
    expect(c.query.cleanup.pending()).toEqual([]);
  });

  test('a task without runs needs no cleanup job', () => {
    const c = makeCore();
    const t = newTask(c, 'x');
    expect(c.cmd.tasks.delete(c.ctx(), { id: t.id }).result.cleanupJobId).toBeNull();
    expect(c.query.tasks.tree({}).nodes).toEqual([]);
  });

  test('dry run reports the same summary and changes nothing', () => {
    const { c, root } = world();
    const before = { ...tables(c), seq: c.query.events.lastSeq() };
    const dry = c.cmd.tasks.delete(c.ctx({ dryRun: true }), { id: root.id }).result;
    expect(dry).toMatchObject({ tasks: 2, runs: 1, asks: 2 });
    expect({ ...tables(c), seq: c.query.events.lastSeq() }).toEqual(before);
    expect(c.query.cleanup.pending()).toEqual([]);
  });

  test('refused while a run in the subtree is active', () => {
    const c = makeCore();
    const t = newTask(c, 'x');
    c.cmd.runs.create(c.ctx(), {
      taskId: t.id,
      role: 'worker',
      adapter: 'claude-code',
      model: 'sonnet',
      cwd: '/w',
      runToken: newToken(),
      logPath: '/l',
    });
    expect(() => c.cmd.tasks.delete(c.ctx(), { id: t.id })).toThrow(
      expect.objectContaining({ code: 'forbidden' }),
    );
  });
});
