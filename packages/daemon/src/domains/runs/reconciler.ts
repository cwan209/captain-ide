import { readdir, rm } from 'node:fs/promises';
import { join } from 'node:path';
import type { Logger } from '../../log.ts';
import { killRecorded, readProcRecord, signalGroup } from './procTree.ts';
import type { RunRepo } from './repo.ts';
import type { InterruptedRun } from './service.ts';
import { listProcesses } from './supervisor.ts';

/**
 * Startup cleanup without the DB (§7.3 step 3): a proc.json left in a run directory belongs to a
 * previous daemon, because this one has not spawned anything yet. Its processes lost their pty
 * master with that daemon and cannot be re-attached, so whatever is still alive (checked by pid and
 * start time) is killed. Marking those runs `interrupted` and resuming them (§7.5) needs core.
 */
export async function reapOrphans(
  runsDir: string,
  log: Logger,
  opts: { graceMs: number } = { graceMs: 5000 },
): Promise<{ runId: string; rootPid: number; killed: number[] }[]> {
  let entries: string[];
  try {
    entries = await readdir(runsDir);
  } catch {
    return [];
  }
  const out: { runId: string; rootPid: number; killed: number[] }[] = [];
  for (const name of entries) {
    const path = join(runsDir, name, 'proc.json');
    const rec = await readProcRecord(path);
    if (rec === null) continue;
    const killed = await killRecorded([rec.root, ...rec.tree], {
      graceMs: opts.graceMs,
      list: listProcesses,
    });
    if (killed.length > 0)
      log.warn('killed orphaned run processes', { runId: rec.runId, pids: killed });
    out.push({ runId: rec.runId, rootPid: rec.root.pid, killed });
    await rm(path, { force: true });
  }
  return out;
}

/**
 * Runs the DB still calls live all belong to an earlier daemon (§7.3): this one has spawned
 * nothing yet. Their pty masters died with that daemon, so whatever survives is killed (pid and
 * start time checked) and the run is marked `interrupted`. What happens next (resume, §7.5) is the
 * service's call; this returns each run with the state it was in.
 */
export async function interruptPreviousRuns(
  repo: RunRepo,
  log: Logger,
  opts: { graceMs: number },
): Promise<InterruptedRun[]> {
  const out: InterruptedRun[] = [];
  for (const run of repo.active()) {
    if (run.state === 'queued') {
      // Never spawned (the daemon stopped between the row and the spawn): nothing to resume.
      repo.transition(run.id, 'killed', 'certain', 'reconciler:never_started');
      log.warn('queued run dropped at daemon restart', { runId: run.id });
      continue;
    }
    if (run.pid !== null && run.pidStart !== null) {
      signalGroup(run.pgid ?? run.pid, 'SIGTERM');
      await killRecorded([{ pid: run.pid, start: run.pidStart }], {
        graceMs: opts.graceMs,
        list: listProcesses,
      });
    }
    const after = repo.transition(run.id, 'interrupted', 'certain', 'reconciler:daemon_restart');
    if (after !== null) {
      out.push({ run: after, was: run.state });
      log.warn('run interrupted by daemon restart', { runId: run.id, was: run.state });
    }
  }
  return out;
}
