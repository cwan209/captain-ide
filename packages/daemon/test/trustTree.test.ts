// Mac mini 12/17: the leader's claude, starting, wrote back the ~/.claude.json it had read, which
// dropped the trust entry the daemon had just written for the first worker; the worker sat at the
// trust dialog, was killed (exit 143) with no reason recorded and started again as an unrelated
// run, and Captain was told "ended: killed (exit 143)".
import {
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { join } from 'node:path';
import type { AgentEventEnvelope, Run, TaskId } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { endedForRestart, RESTARTED_AT_TRUST } from '../src/domains/runs/index.ts';
import { claudeTrust, grantClaudeTrust } from '../src/domains/runs/trust.ts';
import { quietLog, startTest, tmpHome, tmpRepo, until } from './helpers.ts';

const cleanups: (() => Promise<void> | void)[] = [];
afterEach(async () => {
  for (const c of cleanups.splice(0).reverse()) await c();
});

function userHome(): string {
  const home = tmpHome();
  writeFileSync(join(home, '.claude.json'), JSON.stringify({ numStartups: 3, projects: {} }), {
    mode: 0o600,
  });
  cleanups.push(() => {
    rmSync(home, { recursive: true, force: true });
  });
  return home;
}

const projectsOf = (home: string): Record<string, { hasTrustDialogAccepted?: boolean }> =>
  (
    JSON.parse(readFileSync(join(home, '.claude.json'), 'utf8')) as {
      projects: Record<string, { hasTrustDialogAccepted?: boolean }>;
    }
  ).projects;

const now = () => new Date().toISOString();

describe('trust for a whole tree, in one write', () => {
  test('several dirs, made or not, in one write and one backup', async () => {
    const home = userHome();
    const backupDir = join(home, 'backups');
    const made = join(home, 'wt', 'a');
    mkdirSync(made, { recursive: true });
    const notYet = join(home, 'wt', 'b');
    const r = await grantClaudeTrust([made, notYet], { home, backupDir, log: quietLog });
    expect(r).toMatchObject({ granted: true });
    expect(readdirSync(backupDir)).toHaveLength(1);
    expect(await claudeTrust(made, home)).toBe('trusted');
    // Trusted before it exists: once made, Claude finds its entry.
    mkdirSync(notYet);
    expect(await claudeTrust(notYet, home)).toBe('trusted');
    expect(await grantClaudeTrust([made, notYet], { home, backupDir, log: quietLog })).toEqual({
      granted: true,
      backup: null,
    });
  });

  test('a stale write-back keeps entries written before the writer read the file', async () => {
    // The race in miniature: a claude reads the file at its start and later writes its copy back.
    const home = userHome();
    const opts = { home, backupDir: join(home, 'backups'), log: quietLog };
    const leaderWt = join(home, 'wt', 'leader');
    const workerWt = join(home, 'wt', 'worker');
    const file = join(home, '.claude.json');

    // Before: one entry per spawn, the worker's after the leader's claude read the file.
    await grantClaudeTrust(leaderWt, opts);
    let copy = readFileSync(file, 'utf8');
    await grantClaudeTrust(workerWt, opts);
    writeFileSync(file, copy);
    expect(Object.keys(projectsOf(home))).toEqual([leaderWt]);

    // Now: the tree in one write, before its first claude reads the file.
    await grantClaudeTrust([leaderWt, workerWt], opts);
    copy = readFileSync(file, 'utf8');
    await grantClaudeTrust(workerWt, opts);
    writeFileSync(file, copy);
    expect(Object.keys(projectsOf(home)).sort()).toEqual([leaderWt, workerWt].sort());
  });

  test("a leader's start trusts the worktrees of the tree's unfinished tasks", async () => {
    const home = userHome();
    const workspace = tmpRepo();
    cleanups.push(() => {
      rmSync(workspace, { recursive: true, force: true });
    });
    const t = await startTest(undefined, {
      workspace,
      hostEnv: { HOME: home },
      runs: { trust: (dir) => claudeTrust(dir, home) },
    });
    cleanups.push(() => t.cleanup());
    const cmd = t.daemon.core.cmd.tasks;
    const root = cmd.create({ actor: 'user', now: now() }, { title: 'Shop' }).result.task;
    const kid = (title: string) =>
      cmd.create({ actor: 'user', now: now() }, { title, parentId: root.id }).result.task;
    const a = kid('API');
    const b = kid('Docs');
    const done = kid('Done already');
    cmd.update(
      { actor: 'user', now: now() },
      { id: done.id, expectVersion: done.version, patch: { intent: 'done' } },
    );
    const wt = (id: TaskId) => join(t.config.worktreesDir, id);

    const svc = t.daemon.runs.service;
    const leader = await svc.startRun({
      taskId: root.id,
      role: 'leader',
      brief: 'lead',
      model: 'opus',
    });
    expect(leader.cwd).toBe(wt(root.id));
    const trusted = Object.entries(projectsOf(home))
      .filter(([, v]) => v.hasTrustDialogAccepted === true)
      .map(([k]) => k)
      .sort();
    // Trust keys are real paths: on macOS a temp dir under /tmp is /private/tmp.
    const real = (id: TaskId) => join(realpathSync(t.config.worktreesDir), id);
    expect(trusted).toEqual([real(root.id), real(a.id), real(b.id)].sort());
    // One write for the tree.
    expect(
      readdirSync(t.config.backupsDir).filter((n) => n.startsWith('claude.json.')),
    ).toHaveLength(1);

    await until(() => svc.get(leader.id).state === 'idle', 8000, 'leader idle');
    const worker = await svc.startRun({ taskId: a.id, role: 'worker', brief: 'w', model: 'opus' });
    expect(worker.state).toBe('starting');
    // Nothing was missing, so nothing was written: no write for a claude to race with.
    expect(
      readdirSync(t.config.backupsDir).filter((n) => n.startsWith('claude.json.')),
    ).toHaveLength(1);
    await svc.stopRun(worker.id, { force: true });
    await svc.stopRun(leader.id, { force: true });
  }, 30_000);
});

describe('a run stopped at the trust dialog of its worktree (#173)', () => {
  test('ends with its reason, and the new run carries it on', async () => {
    const home = userHome();
    // The run's entry is found missing when the dialog shows (a claude dropped it), and is
    // there again for the new start.
    let droppedOnce = false;
    const t = await startTest(undefined, {
      hostEnv: { HOME: home },
      runs: {
        trust: () => {
          if (!droppedOnce) return Promise.resolve('trusted');
          droppedOnce = false;
          return Promise.resolve('untrusted');
        },
      },
    });
    cleanups.push(() => t.cleanup());
    const events: AgentEventEnvelope[] = [];
    let seen = false;
    const cwd = join(t.config.worktreesDir, 'w1');
    mkdirSync(cwd, { recursive: true });
    writeFileSync(join(cwd, '.fake-untrusted'), '');
    t.daemon.bus.on('run.agent_event', (e) => {
      events.push(e);
      if (e.event.t === 'blocked' && !seen) {
        seen = true;
        droppedOnce = true;
        // The new start finds its dialog gone, as with its entry written again.
        rmSync(join(cwd, '.fake-untrusted'));
      }
    });
    const notes: string[] = [];
    t.daemon.bus.on('core.events', (evs) => {
      for (const e of evs) if (e.type === 'run.ended') notes.push(e.entityId);
    });
    const svc = t.daemon.runs.service;
    const { task } = t.daemon.core.cmd.tasks.create(
      { actor: 'user', now: now() },
      { title: 'a task' },
    ).result;
    const first = await svc.startRun({
      taskId: task.id,
      role: 'worker',
      brief: 'first task',
      model: 'opus',
      cwd,
    });
    // Sent before the session started: it must reach the run that carries on.
    expect(await svc.sendToRun(first.id, 'after the restart', 'user')).toBe('queued');

    const fresh = await until(
      () => svc.list({ taskId: task.id }).items.find((r: Run) => r.id !== first.id),
      // Under the full parallel suite on a Mac mini the restart alone took close to 10 s.
      25_000,
      'restarted run',
    );
    const ended = svc.get(first.id);
    expect(ended).toMatchObject({ state: 'killed', lastSignal: RESTARTED_AT_TRUST });
    expect(endedForRestart(ended)).toBe(true);
    expect(notes).toContain(first.id);
    expect(fresh.resumedFrom).toBe(first.id);
    expect(fresh.sessionRef).not.toBe(ended.sessionRef);
    const log = join(t.config.runsDir, fresh.id, 'output.log');
    await until(
      () => existsSync(log) && readFileSync(log, 'utf8').includes('working on: after the restart'),
      25_000,
      'queued message delivered to the new run',
    );
    // Nobody is asked: the daemon handled it.
    const open = t.daemon.core.query.asks
      .list({ state: 'open' })
      .items.filter((a) => a.runId === first.id || a.runId === fresh.id);
    expect(open).toEqual([]);
    expect(events.filter((e) => e.runId === fresh.id && e.event.t === 'blocked')).toEqual([]);
    await svc.stopRun(fresh.id, { force: true });
  }, 60_000);

  test('a run ended for any other reason is news', () => {
    expect(endedForRestart({ state: 'killed', lastSignal: 'process:exit' })).toBe(false);
    expect(endedForRestart({ state: 'stuck', lastSignal: RESTARTED_AT_TRUST })).toBe(false);
  });
});
