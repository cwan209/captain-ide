import { spawn } from 'node:child_process';

/**
 * The daemon's only way to run `gh` (§4.4). It uses the person's own `gh` login (§14.2), never a
 * token Captain stores. Besides the github-pr source's GraphQL queries, the only write is a
 * finished tree's draft PR (ship.ts, Luke 12/17).
 */
export interface GhResult {
  code: number;
  stdout: string;
  stderr: string;
}

export interface GhOptions {
  /** Request body on stdin (`gh api graphql --input -`). */
  input?: string;
  env?: Readonly<Record<string, string | undefined>>;
  timeoutMs?: number;
  /** The repository `gh pr` commands act on is the one this directory is in. */
  cwd?: string;
}

export function runGh(args: readonly string[], opts: GhOptions = {}): Promise<GhResult> {
  const env: Record<string, string> = {};
  for (const [k, v] of Object.entries(opts.env ?? process.env)) {
    if (v !== undefined) env[k] = v;
  }
  // Never prompt, never page, never open a browser from a background daemon.
  env['GH_PROMPT_DISABLED'] = '1';
  env['GH_NO_UPDATE_NOTIFIER'] = '1';
  env['GH_PAGER'] = 'cat';
  return new Promise((resolve) => {
    let stdout = '';
    let stderr = '';
    let settled = false;
    const done = (r: GhResult) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(r);
    };
    const child = spawn('gh', [...args], {
      env,
      stdio: ['pipe', 'pipe', 'pipe'],
      ...(opts.cwd === undefined ? {} : { cwd: opts.cwd }),
    });
    const timer = setTimeout(() => {
      child.kill('SIGKILL');
      done({ code: 124, stdout, stderr: `${stderr}\ngh timed out` });
    }, opts.timeoutMs ?? 30_000);
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', (c: string) => (stdout += c));
    child.stderr.on('data', (c: string) => (stderr += c));
    child.on('error', (err) => {
      done({ code: 127, stdout, stderr: err.message });
    });
    child.on('close', (code) => {
      done({ code: code ?? 1, stdout, stderr });
    });
    child.stdin.on('error', () => undefined);
    child.stdin.end(opts.input ?? '');
  });
}
