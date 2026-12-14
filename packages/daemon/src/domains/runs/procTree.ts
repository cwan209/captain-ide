import { readFile, rename, writeFile } from 'node:fs/promises';

/** A process and its start time; the start time guards against pid reuse. */
export interface ProcRef {
  pid: number;
  start: string;
}

export interface ProcRow extends ProcRef {
  ppid: number;
  pgid: number;
}

/** What `<runDir>/proc.json` records (§6.2): enough to clean up after a daemon crash. */
export interface ProcRecord {
  runId: string;
  root: ProcRef;
  pgid: number;
  tree: ProcRef[];
  updatedAt: string;
}

/** Parse `ps -A -o pid=,ppid=,pgid=,lstart=`; lstart has a fixed format on macOS and Linux procps. */
export function parsePs(stdout: string): ProcRow[] {
  const rows: ProcRow[] = [];
  for (const line of stdout.split('\n')) {
    const m = /^\s*(\d+)\s+(\d+)\s+(\d+)\s+(.+?)\s*$/.exec(line);
    if (m?.[1] === undefined || m[2] === undefined || m[3] === undefined || m[4] === undefined)
      continue;
    rows.push({ pid: Number(m[1]), ppid: Number(m[2]), pgid: Number(m[3]), start: m[4] });
  }
  return rows;
}

export type ListProcesses = () => Promise<ProcRow[]>;

/**
 * The root, its descendants, and anything still in its process group. Descendants that left the
 * group (nohup, a dev server that setsid'd) are found through ppid while their parent lives, which
 * is why the record is refreshed every 30 s.
 */
export function collectTree(rows: readonly ProcRow[], rootPid: number, pgid: number): ProcRow[] {
  const byParent = new Map<number, ProcRow[]>();
  for (const r of rows) {
    const list = byParent.get(r.ppid) ?? [];
    list.push(r);
    byParent.set(r.ppid, list);
  }
  const out = new Map<number, ProcRow>();
  const root = rows.find((r) => r.pid === rootPid);
  const stack = root === undefined ? [] : [root];
  for (const r of rows) if (r.pgid === pgid && pgid > 1) stack.push(r);
  while (stack.length > 0) {
    const r = stack.pop();
    if (r === undefined || out.has(r.pid)) continue;
    out.set(r.pid, r);
    for (const c of byParent.get(r.pid) ?? []) stack.push(c);
  }
  return [...out.values()];
}

export async function writeProcRecord(path: string, rec: ProcRecord): Promise<void> {
  // Write then rename: a crash mid-write must not leave a half record the reconciler can't read.
  const tmp = `${path}.tmp`;
  await writeFile(tmp, JSON.stringify(rec), { mode: 0o600 });
  await rename(tmp, path);
}

export async function readProcRecord(path: string): Promise<ProcRecord | null> {
  try {
    const parsed: unknown = JSON.parse(await readFile(path, 'utf8'));
    if (typeof parsed !== 'object' || parsed === null) return null;
    const rec = parsed as Partial<ProcRecord>;
    if (
      typeof rec.runId !== 'string' ||
      typeof rec.pgid !== 'number' ||
      rec.root === undefined ||
      !Array.isArray(rec.tree)
    ) {
      return null;
    }
    return rec as ProcRecord;
  } catch {
    return null;
  }
}

function signal(pid: number, sig: NodeJS.Signals): void {
  try {
    process.kill(pid, sig);
  } catch {
    /* already gone, or not ours */
  }
}

/**
 * Kill recorded processes that are still the same processes (pid and start time match).
 * SIGTERM, wait, then SIGKILL whatever is left. Returns the pids that were still alive.
 */
export async function killRecorded(
  refs: readonly ProcRef[],
  opts: { graceMs: number; list: ListProcesses },
): Promise<number[]> {
  const list = opts.list;
  const alive = async () => {
    const rows = await list();
    const byPid = new Map(rows.map((r) => [r.pid, r.start]));
    return refs.filter((r) => byPid.get(r.pid) === r.start).map((r) => r.pid);
  };
  const first = await alive();
  for (const pid of first) signal(pid, 'SIGTERM');
  if (first.length === 0) return [];
  await new Promise((r) => setTimeout(r, opts.graceMs));
  for (const pid of await alive()) signal(pid, 'SIGKILL');
  return first;
}

/** Signal a whole process group (pty children are session and group leaders). */
export function signalGroup(pgid: number, sig: NodeJS.Signals): void {
  if (pgid > 1) signal(-pgid, sig);
}
