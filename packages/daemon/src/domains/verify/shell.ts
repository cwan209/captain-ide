import { spawn } from 'node:child_process';

export interface CommandResult {
  command: string;
  ok: boolean;
  /** Tail of stdout and stderr together. */
  output: string;
}

export type RunCommand = (
  command: string,
  cwd: string,
  timeoutMs: number,
) => Promise<CommandResult>;

const OUTPUT_TAIL = 3000;

/**
 * The workspace's `verify.commands` (§4.10, §15): commands the person wrote in config.json, run by
 * the daemon in a task's worktree (§22.5: the daemon runs only what the person configured). The
 * only spawner outside git/ and the runs Supervisor, so it stays this small.
 */
export function shellCommand(
  command: string,
  cwd: string,
  timeoutMs: number,
): Promise<CommandResult> {
  return new Promise((resolve) => {
    const child = spawn('sh', ['-c', command], {
      cwd,
      detached: true,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let out = '';
    const take = (b: Buffer) => {
      out = (out + b.toString('utf8')).slice(-OUTPUT_TAIL);
    };
    child.stdout.on('data', take);
    child.stderr.on('data', take);
    let timedOut = false;
    const timer = setTimeout(() => {
      timedOut = true;
      try {
        if (child.pid !== undefined) process.kill(-child.pid, 'SIGKILL');
      } catch {
        // Already gone.
      }
    }, timeoutMs);
    const done = (ok: boolean, extra = '') => {
      clearTimeout(timer);
      resolve({ command, ok, output: (out + extra).trim() });
    };
    child.on('error', (err) => {
      done(false, `\n${err.message}`);
    });
    child.on('close', (code) => {
      // A silent failure (`test -f x`) would otherwise reach the person as an empty body.
      const why = timedOut
        ? `\n(timed out after ${timeoutMs / 1000} s)`
        : code === 0
          ? ''
          : `\n(exit code ${code ?? 'none'})`;
      done(code === 0 && !timedOut, why);
    });
  });
}
