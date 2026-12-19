import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

/**
 * Stops the `capi tui` mux server on `sock` by the pid it wrote next to the socket. Never by name
 * or pattern (pkill -f and the like): the suite also runs on a desktop Mac that people use.
 */
export function stopMuxServer(sock: string): void {
  let pid: number;
  try {
    pid = Number(readFileSync(join(dirname(sock), 'server.pid'), 'utf8').trim());
  } catch {
    return; // never started, or already gone
  }
  if (!Number.isInteger(pid) || pid <= 1) return;
  // A recycled pid is someone else's process: stop it only while it is still this server.
  let args: string;
  try {
    args = execFileSync('ps', ['-p', String(pid), '-o', 'args='], { encoding: 'utf8' });
  } catch {
    return;
  }
  if (!args.includes(`--mux-server ${sock}`)) return;
  try {
    process.kill(pid, 'SIGTERM');
  } catch {
    // already gone
  }
}

/**
 * The pid of the mux server on `sock`, checked against that process's own command line (a stale
 * file can name a recycled pid), or undefined when none runs.
 */
export function muxServerPid(sock: string): number | undefined {
  let pid: number;
  try {
    pid = Number(readFileSync(join(dirname(sock), 'server.pid'), 'utf8').trim());
  } catch {
    return undefined;
  }
  if (!Number.isInteger(pid) || pid <= 1) return undefined;
  try {
    const args = execFileSync('ps', ['-p', String(pid), '-o', 'args='], { encoding: 'utf8' });
    return args.includes(`--mux-server ${sock}`) ? pid : undefined;
  } catch {
    return undefined;
  }
}

/**
 * The mux server on `sock` and its direct children (the panes' programs), server first. Each pane
 * runs in its own process group, so stopping the server's group alone can leave them running.
 * Children are found by parent pid, which names only processes this server started.
 */
export function muxProcesses(sock: string): number[] {
  const server = muxServerPid(sock);
  if (server === undefined) return [];
  let table: string;
  try {
    table = execFileSync('ps', ['-axo', 'pid=,ppid='], { encoding: 'utf8' });
  } catch {
    return [server];
  }
  const children = table
    .split('\n')
    .map((line) => line.trim().split(/\s+/).map(Number))
    .filter(([pid, ppid]) => ppid === server && pid !== undefined && pid > 1)
    .map(([pid]) => pid ?? 0);
  return [server, ...children];
}
