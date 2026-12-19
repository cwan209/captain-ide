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
