import { execFileSync } from 'node:child_process';
import { rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createCore, openDb } from '@captain/core';
import { RunIdSchema, type Run, type TaskId } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { Bus } from '../src/bus.ts';
import { Worktrees } from '../src/domains/git/index.ts';
import {
  Integration,
  MAX_CONFLICT_FIXES,
  type ConflictRunRequest,
} from '../src/domains/git/integration.ts';
import { quietLog, tmpHome, tmpRepo } from './helpers.ts';

const dirs: string[] = [];
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});

async function until(what: string, fn: () => boolean, ms = 5_000): Promise<void> {
  const end = Date.now() + ms;
  while (!fn()) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 20));
  }
}

function setup() {
  const repo = tmpRepo();
  const home = tmpHome();
  dirs.push(repo, home);
  const core = createCore(openDb(':memory:'));
  const ctx = () => ({ actor: 'user' as const, now: new Date().toISOString() });
  const wts = new Worktrees({
    core,
    workspace: repo,
    worktreesDir: join(home, 'worktrees'),
    log: quietLog,
  });
  const started: ConflictRunRequest[] = [];
  const integration = new Integration({
    core: () => core,
    worktrees: wts,
    bus: new Bus(),
    log: quietLog,
    now: () => new Date().toISOString(),
    routeFor: () => 'user',
    startRun: (req) => {
      started.push(req);
      // Only the request matters here; nothing reads the returned run.
      return Promise.resolve({ id: RunIdSchema.parse(`r_${'0'.repeat(32)}`) } as Run);
    },
    defaultModel: 'haiku',
    stopWaitMs: 0,
  });
  const git = (cwd: string, ...args: string[]) =>
    execFileSync('git', args, { cwd, stdio: 'pipe' }).toString().trim();
  const task = (title: string, parentId?: TaskId): TaskId =>
    core.cmd.tasks.create(ctx(), { title, ...(parentId === undefined ? {} : { parentId }) }).result
      .task.id;
  const done = (id: TaskId) => {
    for (const intent of ['verify', 'done'] as const) {
      const v = core.query.tasks.get({ id }).task.version;
      core.cmd.tasks.update(ctx(), { id, expectVersion: v, patch: { intent } });
    }
  };
  const commit = (cwd: string, text: string) => {
    writeFileSync(join(cwd, 'README.md'), text);
    git(cwd, 'add', '-A');
    git(cwd, '-c', 'user.name=t', '-c', 'user.email=t@e', 'commit', '-q', '-m', text.trim());
  };
  const stuck = () =>
    core.query.asks.list({ state: 'open', limit: 50 }).items.filter((a) => a.kind === 'stuck');
  return { core, wts, integration, started, task, done, commit, stuck };
}

describe('a subtask that conflicts with its parent branch (12/17)', () => {
  test('goes back to a worker with the merge to do; after the last try it becomes an ask', async () => {
    const { core, wts, integration, started, task, done, commit, stuck } = setup();
    expect(integration).toBeDefined();
    const root = task('root');
    const a = task('a', root);
    const b = task('b', root);
    const [wa, wb] = [await wts.ensure(a), await wts.ensure(b)];
    commit(wa.path, 'from a\n');
    commit(wb.path, 'from b\n');
    done(a);
    done(b);

    for (let i = 1; i <= MAX_CONFLICT_FIXES; i++) {
      await wts.integrate(root);
      await until(`send-back ${i}`, () => started.length === i);
      expect(core.query.tasks.get({ id: b }).task.intent).toBe('todo');
      expect(started[i - 1]).toMatchObject({ taskId: b, role: 'worker', model: 'haiku' });
      expect(started[i - 1]?.brief).toContain(`git merge captain/${root}`);
      expect(stuck()).toEqual([]);
      // The fix that did not take: another edit that still conflicts.
      commit(wb.path, `from b, try ${i}\n`);
      done(b);
    }

    await wts.integrate(root);
    await until('stuck ask', () => stuck().length === 1);
    expect(started).toHaveLength(MAX_CONFLICT_FIXES);
    expect(stuck()[0]?.body).toContain(`tried to resolve it ${MAX_CONFLICT_FIXES} time(s)`);
    expect(core.query.tasks.get({ id: b }).task.intent).toBe('done');
  });
});
