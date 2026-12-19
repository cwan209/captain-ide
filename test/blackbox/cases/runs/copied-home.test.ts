// A daemon started on a copy of another install's CAPTAIN_HOME (a migration rehearsal, a backup
// restored elsewhere) must not kill that install's agents: the copied database and runs/ record
// their pids and start times, which still match. Only the home that started a run may signal it.
// Rust only: the frozen TS daemon still kills them (docs/proposals/V2-MIGRATION.md §4.2).
import { spawn } from 'node:child_process';
import { cpSync, rmSync } from 'node:fs';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, daemonCommand, IMPL, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

const alive = (pid: number): boolean => {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
};

async function until(what: string, fn: () => Promise<boolean> | boolean, ms = 30_000) {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')('runs: a copied home', () => {
  test("a daemon on a copy leaves the original's agents alone; the original still reaps them", async () => {
    const w = await world({ agents: { worker: 'survives-hup' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Long job'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:working --timeout 30s`;
    const pid = w.agentLog().find((e) => e.t === 'start' && e['runId'] === run.id)?.pid;
    expect(pid).toBeTypeOf('number');
    const agent = pid ?? 0;

    // The original crashes with its agent running; someone copies the home and starts a daemon.
    await w.daemon.kill9();
    const copy = `${w.home}-copy`;
    cpSync(w.home, copy, {
      recursive: true,
      filter: (f) => !f.endsWith('.sock'),
    });
    const env = {
      ...w.env,
      CAPTAIN_HOME: copy,
      CAPTAIN_TEST: '1',
      CAPTAIN_WORKSPACE: w.repo,
      CAPTAIN_CLAUDE_PATH: '/usr/bin/false',
    };
    const [prog, args] = daemonCommand();
    const second = spawn(prog, args, { env, stdio: 'ignore' });
    try {
      await until('the copy daemon to answer', async () => {
        const r = await w.capArgv(['status', '--json'], { CAPTAIN_HOME: copy });
        return r.code === 0 && r.stdout.includes('"ready"');
      });
      const copied = await w.capArgv(['run', 'get', run.id, '--json'], { CAPTAIN_HOME: copy });
      expect(copied.stdout).toContain('"interrupted"');
      expect(alive(agent)).toBe(true);
    } finally {
      second.kill('SIGTERM');
      await new Promise((r) => second.once('exit', r));
      rmSync(copy, { recursive: true, force: true });
    }
    expect(alive(agent)).toBe(true);

    // Its own home still cleans up after the crash.
    await w.daemon.start();
    await until('the original daemon to reap its agent', () => !alive(agent));
  });
});
