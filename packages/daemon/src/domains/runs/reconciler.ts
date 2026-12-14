import { readdir, rm } from 'node:fs/promises';
import { join } from 'node:path';
import type { Logger } from '../../log.ts';
import { killRecorded, readProcRecord } from './procTree.ts';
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
