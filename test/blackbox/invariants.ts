// Invariants every black-box and chaos run must end with (docs/TECH_DESIGN.md §17.5). Checked only
// through the capi CLI and the fake agents' own logs: the test never opens the database.
import { spawnSync } from 'node:child_process';
import {
  canTransition,
  isLive,
  RunStateSchema,
  type Event,
  type Run,
  type RunState,
} from '@captain/protocol';
import { type AgentLogEntry, type World } from './harness.ts';
import { stalledTasks } from './stalls.ts';

export interface InvariantReport {
  violations: string[];
  /** Invariants that could not be checked yet, and why. Reported so nobody mistakes silence for a pass. */
  unchecked: string[];
}

/** What `ps` says about a process: a red run on CI leaves nothing else to find the cause by. */
function shown(pid: number): string {
  const ps = spawnSync('ps', ['-ww', '-o', 'stat=,ppid=,lstart=,args=', '-p', String(pid)]);
  return ps.stdout.toString().trim() || 'gone by now';
}

/** How long the process of a run that is over may take to be gone: the daemon kills one that does
 * not listen after 5 s, and a machine may be busy. */
const GONE_MS = 10_000;

export async function checkInvariants(w: World): Promise<InvariantReport> {
  const violations: string[] = [];
  const unchecked: string[] = [];
  // Read the agent log before asking the daemon. A run's row exists before its process starts and a
  // hook is recorded before the agent logs it delivered, so everything in this log is then covered
  // by the snapshots below. The other order raced the daemon's own work (a fresh run started after
  // a failed resume) and reported processes and hooks newer than the snapshot as violations.
  const log = w.agentLog();
  const runs = (await w.capJson<{ items: Run[] }>`run list --limit 500`).items;
  const events = await allEvents(w);

  // 1. Every run's state is a known state, and its recorded transitions follow the table.
  for (const r of runs) {
    if (!RunStateSchema.safeParse(r.state).success)
      violations.push(`run ${r.id} has unknown state ${r.state}`);
  }
  for (const e of events) {
    if (e.type !== 'run.state_changed') continue;
    const from = e.payload['from'];
    const to = e.payload['to'];
    if (isState(from) && isState(to) && !canTransition(from, to)) {
      violations.push(`run ${e.entityId}: illegal transition ${from} → ${to} (event ${e.seq})`);
    }
  }

  // 2. No orphans: a living fake agent (or a process it detached) belongs to a live run. A `queued`
  // row owns its process too: the spawn happens before the row records it.
  const live = new Set(
    runs.filter((r) => isLive(r.state) || r.state === 'queued').map((r) => r.id),
  );
  const runOfPid = new Map<number, string | null>();
  for (const e of log) {
    if (e.t === 'start') runOfPid.set(e.pid, typeof e['runId'] === 'string' ? e['runId'] : null);
  }
  for (const e of log) {
    if (e.t !== 'spawned' || typeof e.pid !== 'number') continue;
    runOfPid.set(e.pid, runOfPid.get(e.pid) ?? null);
  }
  // A run is recorded as over just before its process is gone; an orphan stays.
  const end = Date.now() + GONE_MS;
  for (const [pid, runId] of runOfPid) {
    if (runId !== null && live.has(runId as Run['id'])) continue;
    while (alive(pid) && Date.now() < end) await new Promise((r) => setTimeout(r, 50));
    if (alive(pid)) {
      const run = runs.find((r) => r.id === runId);
      const what = `${run?.role ?? 'unknown role'}, ${run?.state ?? 'no row'}, ended ${run?.endedAt ?? 'never'}`;
      violations.push(
        `orphan process ${pid} (run ${runId ?? 'unknown'} is not live: ${what}; ${shown(pid)})`,
      );
    }
  }

  // 3. Every hook a fake agent delivered reached the event log.
  const delivered = log.filter(
    (e): e is AgentLogEntry & { event: string } =>
      e.t === 'hook' &&
      e['command'] !== null &&
      e['exitCode'] === 0 &&
      typeof e['event'] === 'string',
  );
  if (delivered.length > 0 && !events.some(isHookEvent)) {
    unchecked.push('hooks → events: the daemon records no hook events yet (#15 defines them)');
  } else {
    for (const runId of new Set(delivered.map((e) => runIdOf(log, e.pid)))) {
      if (runId === null) continue;
      const sent = delivered.filter((e) => runIdOf(log, e.pid) === runId).length;
      const seen = events.filter((e) => isHookEvent(e) && e.entityId === runId).length;
      if (seen < sent)
        violations.push(`run ${runId}: fake agent delivered ${sent} hooks, events show ${seen}`);
    }
  }

  unchecked.push('deliveries settled: subscriptions arrive in M2');
  unchecked.push('one lease holder per branch: leases arrive in M2');
  // 4. The database file is sound and its event log rebuilds its state tables (§5.1, §17.5).
  const s = await w.capJson<StateCheck>`call system.checkState`;
  for (const line of s.integrity) violations.push(`integrity_check: ${line}`);
  for (const line of s.replay) violations.push(`replay ≠ tables: ${line}`);
  for (const line of s.known) unchecked.push(`replay ≠ tables, known gap: ${line}`);
  // 5. No task stands still in silence. Last: it may wait for work that is still settling. The
  // frozen TS daemon has the gaps the Rust one fixed.
  violations.push(...(await stalledTasks(w)));
  return { violations, unchecked };
}

/** `system.checkState` (test builds of the Rust daemon). */
interface StateCheck {
  integrity: string[];
  replay: string[];
  known: string[];
}

async function allEvents(w: World): Promise<Event[]> {
  const out: Event[] = [];
  let since = 0;
  for (;;) {
    const page = await w.capJson<{
      events: Event[];
      nextSince: number;
    }>`events tail --since ${since} --limit 1000`;
    out.push(...page.events);
    if (page.events.length === 0 || page.nextSince === since) return out;
    since = page.nextSince;
  }
}

// Hook events are whatever the daemon records from `run.signal`; match loosely until #15 settles the shape.
function isHookEvent(e: Event): boolean {
  return (
    e.entity === 'run' &&
    (typeof e.payload['hook'] === 'string' || typeof e.payload['signal'] === 'string')
  );
}

function runIdOf(log: readonly AgentLogEntry[], pid: number): string | null {
  const start = log.find((e) => e.t === 'start' && e.pid === pid);
  return start && typeof start['runId'] === 'string' ? start['runId'] : null;
}

function isState(v: unknown): v is RunState {
  return RunStateSchema.safeParse(v).success;
}

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}
