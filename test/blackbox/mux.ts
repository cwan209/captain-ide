// Finds and stops a `capi tui` mux server by the pid it records beside its socket.
//
// Never by matching command lines (`pkill -f`): on the shared Mac mini a loose pattern once
// killed the owner's own apps, so tests stop only processes they can name by pid.

import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

/**
 * The pid of the mux server listening on `socket`, or undefined when none runs. The recorded pid
 * is checked against that process's own command line, because a stale file can name a pid the
 * OS has since reused.
 */
export function muxServerPid(socket: string): number | undefined {
  let pid: number;
  try {
    pid = Number.parseInt(readFileSync(join(dirname(socket), 'server.pid'), 'utf8').trim(), 10);
  } catch {
    return undefined;
  }
  if (!Number.isInteger(pid) || pid <= 1) return undefined;
  let cmd: string;
  try {
    cmd = execFileSync('ps', ['-p', String(pid), '-o', 'command='], { encoding: 'utf8' });
  } catch {
    return undefined;
  }
  return cmd.includes(`--mux-server ${socket}`) ? pid : undefined;
}

/**
 * The mux server on `socket` and its direct children (the panes' programs), server first. Each
 * pane runs in its own process group, so stopping the server's group alone leaves them running.
 * Children are found by parent pid, which names only processes this server started.
 */
export function muxProcesses(socket: string): number[] {
  const server = muxServerPid(socket);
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

/** Sends SIGTERM to the mux server on `socket` and its panes. Returns whether it found one. */
export function stopMuxServer(socket: string): boolean {
  const pids = muxProcesses(socket);
  for (const pid of pids) {
    try {
      process.kill(pid, 'SIGTERM');
    } catch {
      // already gone
    }
  }
  return pids.length > 0;
}
