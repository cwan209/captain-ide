import { readdir, rm } from 'node:fs/promises';
import { join } from 'node:path';
import type { Logger } from '../../log.ts';
import { killRecorded, readProcRecord, signalGroup } from './procTree.ts';
import type { RunRepo } from './repo.ts';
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
): Promise<{ runId: string; killed: number[] }[]> {
  let entries: string[];
  try {
    entries = await readdir(runsDir);
  } catch {
    return [];
  }
  const out: { runId: string; killed: number[] }[] = [];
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
    out.push({ runId: rec.runId, killed });
    await rm(path, { force: true });
  }
  return out;
}

/**
 * Runs the DB still calls live all belong to an earlier daemon (§7.3): this one has spawned
 * nothing yet. Their pty masters died with that daemon, so whatever survives is killed (pid and
 * start time checked) and the run is marked `interrupted`. Resuming them (§7.5) comes later; for
 * now each gets an ask so nothing is silently dropped.
 */
export async function interruptPreviousRuns(
  repo: RunRepo,
  log: Logger,
  opts: { graceMs: number },
): Promise<number> {
  const stale = repo.active();
  let interrupted = 0;
  for (const run of stale) {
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
    if (repo.transition(run.id, 'interrupted', 'certain', 'reconciler:daemon_restart') !== null) {
      // Captain resumes itself once the daemon is ready (captain/service recover); an ask for it
      // would sit in Needs you after it is already back.
      if (run.role !== 'captain') {
        repo.ask({
          body: `Run ${run.id} was ${run.state} when the daemon stopped; its process is gone. Start it again (its session can be resumed).`,
          kind: 'interrupted',
          runId: run.id,
          taskId: run.taskId,
        });
      }
      log.warn('run interrupted by daemon restart', { runId: run.id, was: run.state });
    }
    interrupted++;
  }
  return interrupted;
}
