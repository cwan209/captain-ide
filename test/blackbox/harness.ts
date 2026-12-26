// Black-box harness (docs/TECH_DESIGN.md §17.2). Each world is isolated: temp CAPTAIN_HOME, a real
// daemon process, the fake agent, a temp git repo with a bare remote. Tests drive it only through
// `capi` and assert only on what is visible from outside. Imports: protocol and node only.
import { execFile, execFileSync, spawn, type ChildProcess } from 'node:child_process';
import {
  chmodSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { CaptainError, ErrorBodySchema } from '@captain/protocol';
import { z } from 'zod';
import { locked, writeState, type FakePr } from '../fake-gh/state.ts';
import { startStubDaemon, type StubDaemon } from './stub-daemon.ts';

export const REPO_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '../..');
export const FAKE_AGENT = join(REPO_ROOT, 'test/fake-agent/main.ts');

/** The one binary: `capi` is the CLI and `capi daemon run` the daemon. */
export const RUST_CAPI =
  process.env['CAPTAIN_BLACKBOX_RUST_CAPI'] ?? join(REPO_ROOT, 'rust/target/debug/capi');

/** The program and leading args that run `capi`. */
export function capiCommand(): [string, string[]] {
  return [RUST_CAPI, []];
}

/** The program and args that run the daemon in the foreground. */
export function daemonCommand(): [string, string[]] {
  return [RUST_CAPI, ['daemon', 'run']];
}

const built = (): boolean => existsSync(RUST_CAPI);
export const FAKE_AGENT_SCRIPTS = join(REPO_ROOT, 'test/fake-agent/scripts');
export const FAKE_GH = join(REPO_ROOT, 'test/fake-gh/main.ts');

/**
 * Real-daemon cases need CAPTAIN_BLACKBOX_REAL=1. CI sets it (#21); locally it stays opt-in because
 * those cases spawn real processes and take several seconds each.
 */
export function realDaemonAvailable(): boolean {
  return process.env['CAPTAIN_BLACKBOX_REAL'] === '1' && built();
}

const EnvelopeSchema = z.union([
  z.object({ ok: z.literal(true), data: z.unknown() }),
  z.object({ ok: z.literal(false), error: ErrorBodySchema }),
]);
export type Envelope = z.infer<typeof EnvelopeSchema>;

export interface CapResult {
  code: number;
  stdout: string;
  stderr: string;
  /** Parsed `--json` envelope, or null if stdout was not one. */
  envelope: Envelope | null;
}

export interface WorldOptions {
  /**
   * `real`: spawn captaind (default once it exists). `stub`: the in-process protocol stub, for CLI
   * contract tests that must run before the daemon does.
   */
  daemon?: 'real' | 'stub';
  /** Fake-agent script per role, e.g. `{ worker: 'complete-task' }`. */
  agents?: Readonly<Record<string, string>>;
  /** Extra env for the daemon. */
  env?: Readonly<Record<string, string>>;
  /** Put a fake `gh` on PATH that answers from `w.github.set(…)` (as login `viewer`). */
  github?: { viewer: string };
}

export interface FakeGitHub {
  /**
   * What GitHub shows from now on; the next poll sees it. `as`: another login ('' = logged out).
   * `gone`: repositories it no longer finds. `renamed`: what acme/app is called from now on.
   */
  set(
    prs: readonly FakePr[],
    opts?: { as?: string; gone?: readonly string[]; renamed?: string },
  ): void;
  /** argv of every gh call so far. */
  calls(): string[][];
}

export interface World {
  readonly home: string;
  /** Working clone; its `origin` is `remote`. */
  readonly repo: string;
  readonly remote: string;
  /** Environment every capi call runs with (as the user unless overridden). */
  readonly env: Readonly<Record<string, string>>;
  /** What the daemon was started with, so a check knows which features are on. */
  readonly daemonEnv: Readonly<Record<string, string>>;
  /** `await w.cap\`task new ${title} --parent ${id}\``: literal text splits on spaces, values never do. */
  cap(strings: TemplateStringsArray, ...values: unknown[]): Promise<CapResult>;
  /** Same, with --json added; returns `data` or throws the CaptainError. */
  capJson<T = unknown>(strings: TemplateStringsArray, ...values: unknown[]): Promise<T>;
  /** Run the capi CLI with explicit argv and env overrides (e.g. as an agent). */
  capArgv(argv: readonly string[], env?: Readonly<Record<string, string>>): Promise<CapResult>;
  readonly daemon: DaemonHandle;
  readonly clock: { advance(duration: string): Promise<void> };
  /** Everything every fake agent in this world logged, in order. */
  agentLog(): AgentLogEntry[];
  /** Removes what the fake agent keeps of session `ref`, as if Claude no longer had it. */
  forgetSession(ref: string): void;
  /** Present when the world was built with `github`. */
  readonly github: FakeGitHub | null;
  close(): Promise<void>;
}

export interface DaemonHandle {
  readonly kind: 'real' | 'stub';
  pid(): number | null;
  /** SIGKILL, as the chaos tests do; `start()` brings it back (launchd's job in production). */
  kill9(): Promise<void>;
  /** `env`: changes from this start on, as a restart with other settings. */
  start(env?: Readonly<Record<string, string>>): Promise<void>;
  stop(): Promise<void>;
  /** Daemon stdout/stderr so far, for failure messages. */
  output(): string;
}

export interface AgentLogEntry {
  ts: number;
  pid: number;
  t: string;
  [key: string]: unknown;
}

const worlds = new Set<World>();

/** Build an isolated world. Close it (or let `closeAllWorlds` in afterEach do it). */
export async function world(opts: WorldOptions = {}): Promise<World> {
  const kind = opts.daemon ?? 'real';
  if (kind === 'real' && !realDaemonAvailable()) {
    throw new Error(
      `no daemon at ${RUST_CAPI} (cargo build in rust/) or CAPTAIN_BLACKBOX_REAL is not 1; use { daemon: 'stub' } or skipIf(!realDaemonAvailable())`,
    );
  }
  if (!built()) throw new Error('capi is not built: run cargo build in rust/');

  // macOS's tmpdir() (/var/folders/…) is long enough to push a run's inbox socket over the 104-byte
  // Unix socket path limit; /tmp is short on both platforms.
  const root = mkdtempSync(join(process.platform === 'darwin' ? '/tmp' : tmpdir(), 'capw-'));
  const home = join(root, 'h');
  const bin = join(root, 'bin');
  const logs = join(root, 'agent-logs');
  mkdirSync(home, { mode: 0o700 });
  mkdirSync(bin);
  mkdirSync(logs);

  // A `capi` on PATH, as installed next to the daemon (§10.6): agents and hooks call it by name.
  const capShim = join(bin, 'capi');
  const [capProg, capArgs] = capiCommand();
  writeFileSync(
    capShim,
    `#!/bin/sh\nexec ${[capProg, ...capArgs].map((a) => `"${a}"`).join(' ')} "$@"\n`,
  );
  chmodSync(capShim, 0o755);

  let github: FakeGitHub | null = null;
  const ghEnv: Record<string, string> = {};
  if (opts.github !== undefined) {
    const stateFile = join(root, 'github.json');
    const callsFile = join(root, 'gh-calls.jsonl');
    let viewer = opts.github.viewer;
    github = {
      set(prs, { as, gone = [], renamed } = {}) {
        viewer = as ?? viewer;
        locked(stateFile, () => {
          writeState(stateFile, { viewer, prs, gone, renamed });
        });
      },
      calls: () =>
        existsSync(callsFile)
          ? readFileSync(callsFile, 'utf8')
              .split('\n')
              .filter((l) => l !== '')
              .map((l) => z.array(z.string()).parse(JSON.parse(l)))
          : [],
    };
    github.set([]);
    const ghShim = join(bin, 'gh');
    writeFileSync(ghShim, `#!/bin/sh\nexec "${process.execPath}" "${FAKE_GH}" "$@"\n`);
    chmodSync(ghShim, 0o755);
    Object.assign(ghEnv, { FAKE_GH_STATE: stateFile, FAKE_GH_CALLS: callsFile });
  }

  const { repo, remote } = makeRepo(root);
  const userKey = 'u'.repeat(16) + Math.random().toString(16).slice(2).padEnd(16, '0');
  writeFileSync(join(home, 'user.key'), userKey, { mode: 0o600 });

  const baseEnv: Record<string, string> = {
    PATH: `${bin}:${process.env['PATH'] ?? '/usr/bin:/bin'}`,
    HOME: root,
    CAPTAIN_HOME: home,
    CAPTAIN_BUILD_HASH: 'dev',
    LANG: 'C.UTF-8',
    ...gitIdentity(),
  };
  const daemonEnv: Record<string, string> = {
    ...baseEnv,
    CAPTAIN_TEST: '1',
    // Runs work in this world's repo, never in whatever directory the test runner started in.
    CAPTAIN_WORKSPACE: repo,
    CAPTAIN_CAP_PATH: capShim,
    // Fake adapter contract: the daemon runs FAKE_AGENT instead of claude, with the script for the role.
    CAPTAIN_TEST_FAKE_AGENT: FAKE_AGENT,
    FAKE_AGENT_SCRIPTS_DIR: FAKE_AGENT_SCRIPTS,
    FAKE_AGENT_LOG_DIR: logs,
    // Claude-shaped transcripts under this world's HOME, for task.report.
    FAKE_AGENT_CLAUDE_LOG: '1',
    ...Object.fromEntries(
      Object.entries(opts.agents ?? {}).map(([role, script]) => [
        `FAKE_AGENT_SCRIPT_${role.toUpperCase()}`,
        script,
      ]),
    ),
    ...ghEnv,
    // The Rust daemon runs Captain as interactive Claude in a pty (V2-RUST §5), which test mode
    // turns off unless asked. Test what ships; a case that still needs the old dock sets it to 0.
    CAPTAIN_CAPTAIN_TERMINAL: '1',
    ...opts.env,
  };

  const daemon = kind === 'stub' ? stubHandle(home, userKey) : realHandle(daemonEnv, repo);

  const capArgv = (
    argv: readonly string[],
    env: Readonly<Record<string, string>> = {},
  ): Promise<CapResult> => runCap(argv, { ...baseEnv, ...env }, repo);

  const w: World = {
    home,
    repo,
    remote,
    env: baseEnv,
    daemonEnv,
    capArgv,
    cap: (strings, ...values) => capArgv(tokens(strings, values)),
    async capJson<T>(strings: TemplateStringsArray, ...values: unknown[]): Promise<T> {
      const argv = tokens(strings, values);
      const r = await capArgv([...argv, '--json']);
      if (r.envelope === null)
        throw new Error(`capi printed no JSON envelope (exit ${r.code}): ${r.stdout}${r.stderr}`);
      if (!r.envelope.ok) throw CaptainError.fromBody(r.envelope.error);
      // A `wait` that runs out still exits 0. Unchecked, it hid waits for states that never came:
      // each cost its whole timeout and proved nothing (12/19: 11 of them, ~5 min of the suite).
      // A case that expects the timeout reads it through `cap`.
      if (argv[0] === 'wait' && isTimeout(r.envelope.data))
        throw new Error(`timed out: capi ${argv.join(' ')}`);
      return r.envelope.data as T;
    },
    daemon,
    clock: {
      // Test-build-only method (§17.2): the daemon's timers run on a clock the test moves.
      async advance(duration) {
        const r = await capArgv([
          'call',
          'system.clockAdvance',
          '--params',
          JSON.stringify({ by: duration }),
          '--json',
        ]);
        if (r.code !== 0) {
          throw new Error(
            `clock.advance needs the test-only system.clockAdvance method in the daemon: ${r.stdout}${r.stderr}`,
          );
        }
      },
    },
    agentLog: () => readAgentLogs(logs),
    forgetSession: (ref) => {
      rmSync(join(logs, 'transcripts', `${ref}.jsonl`));
    },
    github,
    async close() {
      worlds.delete(w);
      await daemon.stop();
      await killAgents(logs);
      try {
        rmSync(root, { recursive: true, force: true });
      } catch (e) {
        // Something wrote into the world while it was being deleted (#179 had a hook spooling
        // here). Name the files and the processes still using the world, so the race can be found.
        throw new Error(`${String(e)}\n${leftovers(root)}`, { cause: e });
      }
    },
  };
  worlds.add(w);
  await daemon.start();
  return w;
}

function leftovers(root: string): string {
  const run = (cmd: string, args: string[]): string => {
    try {
      return execFileSync(cmd, args, { encoding: 'utf8', timeout: 5_000 });
    } catch (e) {
      return `(${cmd} failed: ${String(e)})`;
    }
  };
  return [
    'left in the world:',
    run('find', [root, '-printf', '%TT %p\\n']),
    'processes naming it:',
    run('sh', [
      '-c',
      `ps -eo pid,pgid,ppid,etime,args | grep -F ${JSON.stringify(root)} | grep -v grep || true`,
    ]),
  ].join('\n');
}

export async function closeAllWorlds(): Promise<void> {
  await Promise.all([...worlds].map((w) => w.close()));
}

/** The branch Captain makes for a task whose title is plain English and names no ticket. */
export function branchOf(task: { id: string; title: string }): string {
  const words = task.title.toLowerCase().match(/[a-z0-9]+/g) ?? [];
  return ['quoll/', words.filter((w) => w !== 'try').join('-'), '-', task.id.slice(-4)].join('');
}

/** The branch `repo` has for the task `id`; empty when it has none. */
export function branchIn(repo: string, id: string): string {
  const all = `refs/heads/quoll/*-${id.slice(-4)}`;
  const args = ['for-each-ref', '--format=%(refname:short)', all];
  return execFileSync('git', args, { cwd: repo, encoding: 'utf8' }).trim();
}

/**
 * Tagged-template argv: whitespace in the literal text separates words; an interpolated value is
 * never split and glues to adjacent literal text (`${run.id}:idle` is one word).
 */
export function tokens(strings: TemplateStringsArray, values: readonly unknown[]): string[] {
  const out: string[] = [];
  let cur: string | null = null;
  for (let i = 0; i < strings.length; i++) {
    for (const ch of strings[i] ?? '') {
      if (/\s/.test(ch)) {
        if (cur !== null) out.push(cur);
        cur = null;
      } else {
        cur = (cur ?? '') + ch;
      }
    }
    if (i < values.length) {
      const v = values[i];
      cur = (cur ?? '') + (typeof v === 'string' ? v : JSON.stringify(v));
    }
  }
  if (cur !== null) out.push(cur);
  return out;
}

function runCap(
  argv: readonly string[],
  env: Readonly<Record<string, string>>,
  cwd: string,
): Promise<CapResult> {
  return new Promise((resolvePromise) => {
    const [prog, lead] = capiCommand();
    execFile(prog, [...lead, ...argv], { env, cwd, timeout: 120_000 }, (err, stdout, stderr) => {
      const code = err === null ? 0 : typeof err.code === 'number' ? err.code : 1;
      let envelope: Envelope | null = null;
      try {
        const parsed = EnvelopeSchema.safeParse(JSON.parse(stdout.trim().split('\n').pop() ?? ''));
        if (parsed.success) envelope = parsed.data;
      } catch {
        envelope = null;
      }
      resolvePromise({ code, stdout, stderr, envelope });
    });
  });
}

function stubHandle(home: string, userKey: string): DaemonHandle {
  let stub: StubDaemon | null = null;
  return {
    kind: 'stub',
    pid: () => (stub ? process.pid : null),
    async start() {
      stub ??= await startStubDaemon(join(home, 'captaind.sock'), userKey);
    },
    async stop() {
      await stub?.close();
      stub = null;
    },
    async kill9() {
      await stub?.close();
      stub = null;
    },
    output: () => '',
  };
}

function realHandle(env: Readonly<Record<string, string>>, cwd: string): DaemonHandle {
  let child: ChildProcess | null = null;
  let output = '';
  const exited = (c: ChildProcess): Promise<void> =>
    c.exitCode !== null || c.signalCode !== null
      ? Promise.resolve()
      : new Promise((r) =>
          c.once('exit', () => {
            r();
          }),
        );

  return {
    kind: 'real',
    pid: () => child?.pid ?? null,
    output: () => output,
    async start(change = {}) {
      env = { ...env, ...change };
      const [prog, args] = daemonCommand();
      const c = spawn(prog, args, {
        env,
        cwd,
        stdio: ['ignore', 'pipe', 'pipe'],
      });
      child = c;
      const collect = (d: Buffer): void => {
        output += d.toString();
      };
      c.stdout.on('data', collect);
      c.stderr.on('data', collect);
      // Ready = the handshake succeeds; nothing else is visible from outside.
      // A CI machine stood still for longer than 15 s, and all three daemons it was starting were
      // called broken (12/25). One that exits is noticed at once.
      const deadline = Date.now() + 45_000;
      for (;;) {
        const r = await runCap(['whoami', '--json'], env, env['HOME'] ?? tmpdir());
        if (r.code === 0) return;
        if (c.exitCode !== null || Date.now() > deadline) {
          throw new Error(
            `captaind did not become ready (exit ${String(c.exitCode)}):\n${output}\n${r.stdout}${r.stderr}`,
          );
        }
        await new Promise((res) => setTimeout(res, 50));
      }
    },
    async stop() {
      const c = child;
      if (!c) return;
      child = null;
      c.kill('SIGTERM');
      const timer = setTimeout(() => c.kill('SIGKILL'), 5000);
      await exited(c);
      clearTimeout(timer);
    },
    async kill9() {
      const c = child;
      if (!c) return;
      child = null;
      c.kill('SIGKILL');
      await exited(c);
    },
  };
}

function makeRepo(root: string): { repo: string; remote: string } {
  const remote = join(root, 'remote.git');
  const repo = join(root, 'repo');
  const env = { ...process.env, ...gitIdentity(), HOME: root };
  const git = (cwd: string, ...args: string[]): void => {
    execFileSync('git', args, { cwd, env, stdio: ['ignore', 'ignore', 'pipe'] });
  };
  mkdirSync(repo);
  git(root, 'init', '-q', '--bare', '-b', 'main', remote);
  git(repo, 'init', '-q', '-b', 'main');
  writeFileSync(join(repo, 'README.md'), '# test repo\n');
  git(repo, 'add', '-A');
  git(repo, 'commit', '-q', '-m', 'initial');
  git(repo, 'remote', 'add', 'origin', remote);
  git(repo, 'push', '-q', '-u', 'origin', 'main');
  return { repo, remote };
}

function gitIdentity(): Record<string, string> {
  return {
    GIT_AUTHOR_NAME: 'Quoll Test',
    GIT_AUTHOR_EMAIL: 'test@captain.invalid',
    GIT_COMMITTER_NAME: 'Quoll Test',
    GIT_COMMITTER_EMAIL: 'test@captain.invalid',
    GIT_CONFIG_NOSYSTEM: '1',
  };
}

function readAgentLogs(dir: string): AgentLogEntry[] {
  if (!existsSync(dir)) return [];
  const entries: AgentLogEntry[] = [];
  for (const f of readdirSync(dir)) {
    if (!f.endsWith('.jsonl')) continue; // `transcripts`
    // An agent may be appending while this reads: the text after the last newline can be half a
    // line. Complete lines only; the rest is there on the next read.
    const lines = readFileSync(join(dir, f), 'utf8').split('\n');
    lines.pop();
    for (const line of lines) {
      if (line.trim()) entries.push(JSON.parse(line) as AgentLogEntry);
    }
  }
  return entries.sort((a, b) => a.ts - b.ts);
}

/**
 * Last resort so a failing test doesn't leak fake agents into the next one: kill every agent and
 * everything it started, and wait until they are gone. Killing the agent alone left its children
 * running: a `capi hook` it had just started found the daemon gone and spooled the event into the
 * world's home while the world was being deleted (ENOTEMPTY, #179). Agents and hooks lead their
 * own process groups, so a group kill misses the rest.
 *
 * Only processes that are still this world's are signalled. A process is this world's when its
 * environment names the world's agent log directory, which every fake agent and everything it
 * starts inherits; pids from the agent log are not used (most are long gone, and a pid the system
 * has handed out again can be another world's agent: pid_max is 32768 on many Linux hosts). Nor
 * are logged groups enough: an agent killed between spawning a hook and logging that hook's group
 * left the hook running, and it spooled into the world being deleted (ENOTEMPTY in CI after #319).
 */
async function killAgents(logDir: string): Promise<void> {
  const mark = `FAKE_AGENT_LOG_DIR=${logDir}`;
  const end = Date.now() + 5_000;
  for (;;) {
    const left = worldProcesses(mark).filter((pid) => pid !== process.pid);
    if (left.length === 0 || Date.now() > end) return;
    for (const pid of left) {
      try {
        process.kill(pid, 'SIGKILL');
      } catch {
        // already gone
      }
    }
    await new Promise((r) => setTimeout(r, 20));
  }
}

/** Pids of every process whose environment contains `mark` (this user's, as far as readable). */
function worldProcesses(mark: string): number[] {
  if (process.platform === 'linux') {
    return readdirSync('/proc').flatMap((name) => {
      const pid = Number(name);
      if (!Number.isInteger(pid) || pid <= 1) return [];
      try {
        return readFileSync(`/proc/${name}/environ`, 'latin1').split('\0').includes(mark)
          ? [pid]
          : [];
      } catch {
        return [];
      }
    });
  }
  // BSD ps: -E appends the environment to the command, for processes of this user.
  const out = execFileSync('ps', ['-A', '-E', '-ww', '-o', 'pid=,command='], {
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
  });
  return out.split('\n').flatMap((line) => {
    const m = /^\s*(\d+)\s/.exec(line);
    return m?.[1] !== undefined && line.split(' ').includes(mark) ? [Number(m[1])] : [];
  });
}

/**
 * Run a shell line as Captain itself (its run's identity, so tasks it creates are Captain's), through
 * the `captain-exec` fake agent: the world needs `agents: { captain: 'captain-exec' }`. Resolves once
 * Captain's turn has run it.
 */
export async function asCaptain(w: World, sh: string, ms = 30_000): Promise<void> {
  const ran = async () => {
    const { items } = await w.capJson<{ items: { body: string }[] }>`captain history`;
    return items.filter((m) => m.body.includes('ran it')).length;
  };
  const before = await ran();
  await w.capJson`captain send ${`RUN ${sh}`}`;
  const end = Date.now() + ms;
  while ((await ran()) <= before) {
    if (Date.now() > end) throw new Error(`Quoll did not run: ${sh}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

function isTimeout(data: unknown): boolean {
  return z.object({ outcome: z.literal('timeout') }).safeParse(data).success;
}
