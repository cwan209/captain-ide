import { execFile } from 'node:child_process';

/**
 * The daemon's only way to run git (§4.4, §22.5). Agents can write to every worktree, so nothing in
 * a repository may make git execute code for the daemon: hooks and fsmonitor are off, external diff
 * and textconv drivers are off, the system config is not read, and git never prompts.
 */
const SAFE = ['-c', 'core.hooksPath=/dev/null', '-c', 'core.fsmonitor=false'];

export interface GitResult {
  code: number;
  stdout: string;
  stderr: string;
}

export interface GitOptions {
  /** Environment of the daemon's host; HOME is needed for the person's global identity. */
  env?: Readonly<Record<string, string | undefined>>;
  timeoutMs?: number;
}

export class GitError extends Error {
  readonly args: readonly string[];
  readonly result: GitResult;
  constructor(args: readonly string[], result: GitResult) {
    super(`git ${args.join(' ')} failed (${result.code}): ${result.stderr.trim()}`);
    this.args = args;
    this.result = result;
  }
}

/** Arguments every daemon git call starts with; exported for the test that pins them. */
export function safeArgs(args: readonly string[]): string[] {
  return [...SAFE, ...args];
}

export function git(
  cwd: string,
  args: readonly string[],
  opts: GitOptions = {},
): Promise<GitResult> {
  const env: Record<string, string> = {};
  for (const [k, v] of Object.entries(opts.env ?? process.env)) {
    // A caller's GIT_DIR or GIT_WORK_TREE would point every command at another repository.
    if (v !== undefined && !k.startsWith('GIT_')) env[k] = v;
  }
  env['GIT_CONFIG_NOSYSTEM'] = '1';
  env['GIT_TERMINAL_PROMPT'] = '0';
  env['GIT_OPTIONAL_LOCKS'] = '0';
  return new Promise((resolve) => {
    execFile(
      'git',
      safeArgs(args),
      { cwd, env, timeout: opts.timeoutMs ?? 30_000, maxBuffer: 16 * 1024 * 1024 },
      (err, stdout, stderr) => {
        const code =
          err === null ? 0 : typeof err.code === 'number' ? err.code : err.killed ? 124 : 1;
        resolve({ code, stdout, stderr });
      },
    );
  });
}

/** git, throwing GitError on a non-zero exit; returns trimmed stdout. */
export async function gitOk(
  cwd: string,
  args: readonly string[],
  opts: GitOptions = {},
): Promise<string> {
  const r = await git(cwd, args, opts);
  if (r.code !== 0) throw new GitError(args, r);
  return r.stdout.trim();
}
