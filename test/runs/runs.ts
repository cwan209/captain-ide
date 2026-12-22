// Parallel real-machine runs on one Mac (docs/proposals/V2-RUST.md §13). Every run gets an id, and
// everything it touches derives from that id: its Captain home, socket, web ports, worktrees,
// launchd label and report directory. At most six runs hold a slot at once (lock files in
// <root>/slots/; four until Luke raised it on 12/19); a run that needs the desktop (a real terminal window) or launchd also takes that
// exclusive lock, so those run one at a time, first come first served. Test code, not product: TS is fine here.
//
// Layout under <root> (default ~/.captain-runs):
//   <id>/               CAPTAIN_HOME (so the launchd label, derived from its name, carries the id)
//   <id>.x/             the run's own HOME, workspace repo and build output
//   <id>.x/claude/      the run's own Claude config (CLAUDE_CONFIG_DIR), when a token is there
//   claude-oauth-token  a `claude setup-token` token (mode 600) that signs those configs in
//   reports/<id>/       kept after the run
//   slots/slot-N.lock   (N = 1..6) {pid, id, port, …}; a lock whose pid is gone is stale and gets taken over
import { execFile } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import {
  existsSync,
  mkdirSync,
  openSync,
  closeSync,
  readFileSync,
  readdirSync,
  realpathSync,
  renameSync,
  rmSync,
  unlinkSync,
  writeFileSync,
  writeSync,
} from 'node:fs';
import { createServer } from 'node:net';
import { homedir, userInfo } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { promisify } from 'node:util';
import { z } from 'zod';
import { forgetTranscripts } from './transcripts.ts';

export const MAX_SLOTS = 6;
/** Web ports start here (§13); each slot owns ten, the daemon uses two (shell + confirm page). */
export const PORT_BASE = 4900;
const PORTS_PER_SLOT = 10;

const LockSchema = z.object({
  pid: z.number().int(),
  id: z.string(),
  kind: z.string(),
  port: z.number().int().optional(),
  startedAt: z.string(),
});
export type LockInfo = z.infer<typeof LockSchema>;

export type Exclusive = 'desktop' | 'launchd' | 'mac-check';

export interface RunOptions {
  /** What runs, for `list` and the report: smoke, l1-r0, migration… */
  kind: string;
  root?: string;
  /** Take this lock too (one such run at a time): a real window, a launchd registration, a CI check. */
  exclusive?: Exclusive[];
  /** The process that owns the slot; another process's (a shell's $$) when a script asks. */
  pid?: number;
  /** Give up waiting for a slot after this long. Default: wait 2 hours. */
  waitMs?: number;
  log?: (line: string) => void;
}

export interface Run {
  id: string;
  kind: string;
  root: string;
  slot: number;
  /** CAPTAIN_HOME. */
  home: string;
  /** The run's own directory beside it: HOME, workspace, build. */
  side: string;
  fakeHome: string;
  workspace: string;
  reportDir: string;
  /** Web port for the daemon; port + 1 is its confirm page. */
  port: number;
  /** The LaunchAgent label `capi daemon install` gives this home (captain-cli upkeep/launchd.rs). */
  label: string;
  /** Environment for the run's daemon and CLI. Never holds the Claude token: see `claudeEnv`. */
  env: Record<string, string>;
  /**
   * The Claude config agents read and write: the run's own `<side>/claude/.claude.json` when a
   * token is set up, else the person's ~/.claude.json (old behaviour, swept at release).
   */
  claudeJson: string;
  /** The file holding the token for `CLAUDE_CODE_OAUTH_TOKEN`, when the run has its own config. */
  claudeTokenFile: string | undefined;
  /** Kill what was registered, remove the run's files (reports stay) and Claude traces, free the slot. */
  release: () => Promise<void>;
  /** Kill this process group when the run is released (e.g. a daemon started detached). */
  ownProcess: (pid: number) => void;
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
const run = promisify(execFile);

export function defaultRoot(): string {
  return join(homedir(), '.captain-runs');
}

/** Six base-36 characters: short, so agents' socket paths stay under macOS's 104 bytes. */
function newId(): string {
  const alphabet = '0123456789abcdefghijklmnopqrstuvwxyz';
  return [...randomBytes(6)].map((b) => alphabet[b % 36] ?? '0').join('');
}

function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch (e) {
    // EPERM: it exists but is someone else's; still alive.
    return e instanceof Error && 'code' in e && e.code === 'EPERM';
  }
}

export function readLock(path: string): LockInfo | undefined {
  try {
    const parsed = LockSchema.safeParse(JSON.parse(readFileSync(path, 'utf8')));
    return parsed.success ? parsed.data : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Create `path` exclusively. A lock left by a dead process is moved aside and retried, so two runs
 * that see the same stale lock cannot both take it (only one rename succeeds).
 */
function tryLock(path: string, info: LockInfo): boolean {
  for (let attempt = 0; attempt < 2; attempt++) {
    try {
      const fd = openSync(path, 'wx', 0o600);
      writeSync(fd, `${JSON.stringify(info)}\n`);
      closeSync(fd);
      return true;
    } catch (e) {
      if (!(e instanceof Error && 'code' in e && e.code === 'EEXIST')) throw e;
      const held = readLock(path);
      // A lock being written right now has no content yet: treat it as held.
      if (held === undefined || alive(held.pid)) return false;
      try {
        renameSync(path, `${path}.stale.${String(process.pid)}`);
        unlinkSync(`${path}.stale.${String(process.pid)}`);
      } catch {
        return false;
      }
    }
  }
  return false;
}

/**
 * Waiters for an exclusive lock queue up first come, first served: polling alone let a newcomer
 * that happened to poll first take the lock over a run that had waited an hour (12/20). A ticket is
 * a file named by its arrival time; a ticket whose pid is gone no longer holds the line.
 */
function takeTicket(queue: string, info: LockInfo): string {
  mkdirSync(queue, { recursive: true });
  const path = join(queue, `${String(Date.now()).padStart(15, '0')}-${info.id}.json`);
  writeFileSync(path, `${JSON.stringify(info)}\n`, { mode: 0o600 });
  return path;
}

function firstInLine(ticket: string): boolean {
  const queue = dirname(ticket);
  for (const name of readdirSync(queue).sort()) {
    const path = join(queue, name);
    if (path === ticket) return true;
    const waiter = readLock(path);
    if (waiter !== undefined && alive(waiter.pid)) return false;
    // A waiter that died (or a ticket half written long ago) gives up its place.
    if (waiter !== undefined) rmSync(path, { force: true });
  }
  return true;
}

/** How many live processes stand in line for an exclusive lock. */
export function waitingFor(ex: Exclusive, root = defaultRoot()): number {
  const queue = join(resolve(root), 'slots', `${ex}.queue`);
  if (!existsSync(queue)) return 0;
  return readdirSync(queue).filter((name) => {
    const waiter = readLock(join(queue, name));
    return waiter !== undefined && alive(waiter.pid);
  }).length;
}

/** The label captain-cli's upkeep gives a Captain home that is not ~/.captain. */
export function launchdLabel(home: string): string {
  const name =
    home
      .split('/')
      .filter((s) => s !== '')
      .at(-1) ?? '';
  const clean = (name.startsWith('.') ? name.slice(1) : name).replaceAll(/[^A-Za-z0-9_-]/g, '-');
  return `dev.captain.daemon.${clean}`;
}

function portFree(port: number): Promise<boolean> {
  return new Promise((res) => {
    const srv = createServer();
    srv.once('error', () => {
      res(false);
    });
    srv.listen(port, '127.0.0.1', () => {
      srv.close(() => {
        res(true);
      });
    });
  });
}

/** Two free consecutive ports in this slot's range. */
async function pickPort(slot: number): Promise<number> {
  const base = PORT_BASE + (slot - 1) * PORTS_PER_SLOT;
  for (let p = base; p < base + PORTS_PER_SLOT - 1; p++)
    if ((await portFree(p)) && (await portFree(p + 1))) return p;
  throw new Error(`no two free ports in ${String(base)}–${String(base + PORTS_PER_SLOT - 1)}`);
}

/** Where a run looks for its Claude token: $CAPTAIN_RUNS_CLAUDE_TOKEN_FILE, else <root>/claude-oauth-token. */
export function claudeTokenPath(root: string): string {
  return process.env['CAPTAIN_RUNS_CLAUDE_TOKEN_FILE'] ?? join(root, 'claude-oauth-token');
}

/**
 * The run's own Claude config, so its agents never add or drop entries in the person's
 * ~/.claude.json (Claude records every directory it runs in there, and the daemon writes trust
 * there). Claude Code reads its login from the keychain only for the default config directory,
 * so a moved one needs a `claude setup-token` token; without one the run keeps the old behaviour.
 */
function claudeConfig(
  root: string,
  side: string,
  log: (line: string) => void,
): Pick<Run, 'claudeJson' | 'claudeTokenFile'> & { env: Record<string, string> } {
  const tokenFile = claudeTokenPath(root);
  const real = join(homedir(), '.claude.json');
  if (!existsSync(tokenFile) || readFileSync(tokenFile, 'utf8').trim() === '') {
    log(
      `runs: no Claude token at ${tokenFile}: agents use (and add entries to) ${real}. ` +
        'Run `claude setup-token` and save the token there (chmod 600) to keep runs out of it.',
    );
    return { claudeJson: real, claudeTokenFile: undefined, env: {} };
  }
  const dir = join(side, 'claude');
  mkdirSync(dir, { recursive: true, mode: 0o700 });
  const claudeJson = join(dir, '.claude.json');
  // Without it a fresh config opens on the theme and login screens.
  writeFileSync(claudeJson, `${JSON.stringify({ hasCompletedOnboarding: true }, null, 2)}\n`, {
    mode: 0o600,
  });
  return { claudeJson, claudeTokenFile: tokenFile, env: { CLAUDE_CONFIG_DIR: dir } };
}

/** `CLAUDE_CODE_OAUTH_TOKEN` for a run with its own Claude config; nothing for one without. */
export function claudeTokenEnv(r: Pick<Run, 'claudeTokenFile'>): Record<string, string> {
  if (r.claudeTokenFile === undefined) return {};
  return { CLAUDE_CODE_OAUTH_TOKEN: readFileSync(r.claudeTokenFile, 'utf8').trim() };
}

/** Remove the Claude trust entries under `prefix` that a daemon wrote into ~/.claude.json (§8.2). */
export function forgetTrust(prefix: string, claudeJson = join(homedir(), '.claude.json')): string {
  if (!existsSync(claudeJson)) return 'no ~/.claude.json';
  const parsed = z
    .object({ projects: z.record(z.string(), z.unknown()).optional() })
    .loose()
    .safeParse(JSON.parse(readFileSync(claudeJson, 'utf8')));
  if (!parsed.success || parsed.data.projects === undefined) return 'no projects in ~/.claude.json';
  const gone = Object.keys(parsed.data.projects).filter(
    (p) => p === prefix || p.startsWith(`${prefix}/`),
  );
  if (gone.length === 0) return `no entries under ${prefix} in ~/.claude.json`;
  const projects = Object.fromEntries(
    Object.entries(parsed.data.projects).filter(([p]) => !gone.includes(p)),
  );
  const tmp = `${claudeJson}.captain-runs.${String(process.pid)}`;
  writeFileSync(tmp, JSON.stringify({ ...parsed.data, projects }, null, 2), { mode: 0o600 });
  renameSync(tmp, claudeJson);
  return `removed ${String(gone.length)} entries under ${prefix} from ~/.claude.json`;
}

/**
 * Accept Claude Code's trust dialog for `dir`, as the person would for their own repository. The
 * daemon only trusts directories it made (its worktrees, §8.2), so a run's workspace (Captain's own
 * working directory) needs this; the run's release removes the entry with the rest of its prefix.
 */
export function grantTrust(dir: string, claudeJson = join(homedir(), '.claude.json')): string {
  const key = realpathSync(dir);
  const raw: unknown = existsSync(claudeJson) ? JSON.parse(readFileSync(claudeJson, 'utf8')) : {};
  const parsed = z
    .object({ projects: z.record(z.string(), z.record(z.string(), z.unknown())).optional() })
    .loose()
    .safeParse(raw);
  if (!parsed.success) throw new Error(`${claudeJson} is not shaped as expected; not touching it`);
  const projects = parsed.data.projects ?? {};
  const projectsNext = {
    ...projects,
    [key]: { ...(projects[key] ?? {}), hasTrustDialogAccepted: true },
  };
  const tmp = `${claudeJson}.captain-runs.${String(process.pid)}`;
  writeFileSync(tmp, JSON.stringify({ ...parsed.data, projects: projectsNext }, null, 2), {
    mode: 0o600,
  });
  renameSync(tmp, claudeJson);
  return `trusted ${key} in ~/.claude.json`;
}

async function bootout(label: string): Promise<void> {
  if (process.platform !== 'darwin') return;
  await run('launchctl', ['bootout', `gui/${String(userInfo().uid)}/${label}`]).catch(
    () => undefined,
  );
  rmSync(join(homedir(), 'Library', 'LaunchAgents', `${label}.plist`), { force: true });
}

function killGroup(pid: number, signal: NodeJS.Signals): void {
  try {
    process.kill(-pid, signal);
  } catch {
    try {
      process.kill(pid, signal);
    } catch {
      // already gone
    }
  }
}

/**
 * Stop the run's own daemon, if one still runs in the foreground (a `--keep` run whose script has
 * exited, #491): the pid in `<home>/captaind.pid`, which the daemon writes once it owns its
 * socket. Only that pid's group, and only while its command line is still `… daemon run`, so a
 * reused pid is never signalled. SIGTERM, up to `graceMs` for it to stop its agents, then SIGKILL.
 */
export async function stopRunDaemon(home: string, graceMs = 15_000): Promise<string> {
  let pid: number;
  try {
    pid = Number(readFileSync(join(home, 'captaind.pid'), 'utf8').trim());
  } catch {
    return 'no daemon pid file';
  }
  if (!Number.isInteger(pid) || pid <= 1) return 'no daemon pid file';
  const isDaemon = async (): Promise<boolean> => {
    const r = await run('ps', ['-o', 'command=', '-p', String(pid)]).catch(() => ({ stdout: '' }));
    return /\bdaemon run\b/.test(r.stdout);
  };
  if (!(await isDaemon())) return `daemon (pid ${String(pid)}) not running`;
  killGroup(pid, 'SIGTERM');
  const end = Date.now() + graceMs;
  while (Date.now() < end) {
    if (!(await isDaemon())) return `stopped daemon (pid ${String(pid)})`;
    await sleep(200);
  }
  killGroup(pid, 'SIGKILL');
  return `daemon (pid ${String(pid)}) ignored SIGTERM for ${String(graceMs / 1000)} s: killed`;
}

/** Wait in line for an exclusive lock; returns the lock file, which the caller removes. */
async function waitForLock(
  slots: string,
  ex: Exclusive,
  info: LockInfo,
  deadline: number,
  log: (line: string) => void,
): Promise<string> {
  const path = join(slots, `${ex}.lock`);
  const ticket = takeTicket(join(slots, `${ex}.queue`), info);
  let waited = false;
  try {
    while (!(firstInLine(ticket) && tryLock(path, info))) {
      if (Date.now() > deadline) throw new Error(`gave up waiting for the ${ex} lock`);
      if (!waited) log(`runs: waiting for the ${ex} lock (${readLock(path)?.id ?? '?'})`);
      waited = true;
      await sleep(2000);
    }
  } finally {
    rmSync(ticket, { force: true });
  }
  return path;
}

/**
 * Take one more exclusive lock for a step of a run that already holds a slot. A second `acquireRun`
 * would need a second slot, and with all six busy it would hold the lock while it waits for one
 * (12/22). Returns what frees the lock.
 */
export async function lockForRun(
  r: Pick<Run, 'id' | 'kind' | 'root'>,
  ex: Exclusive,
  opts: Pick<RunOptions, 'waitMs' | 'log'> = {},
): Promise<() => void> {
  const path = await waitForLock(
    join(r.root, 'slots'),
    ex,
    { pid: process.pid, id: r.id, kind: r.kind, startedAt: new Date().toISOString() },
    Date.now() + (opts.waitMs ?? 2 * 3600_000),
    opts.log ?? (() => undefined),
  );
  return () => {
    rmSync(path, { force: true });
  };
}

/** Wait for a slot (and any exclusive locks), then lay out the run's directories. */
export async function acquireRun(opts: RunOptions): Promise<Run> {
  const root = resolve(opts.root ?? defaultRoot());
  const log = opts.log ?? (() => undefined);
  const pid = opts.pid ?? process.pid;
  const slots = join(root, 'slots');
  mkdirSync(slots, { recursive: true });
  const id = newId();
  const info = (port?: number): LockInfo => ({
    pid,
    id,
    kind: opts.kind,
    ...(port === undefined ? {} : { port }),
    startedAt: new Date().toISOString(),
  });
  const deadline = Date.now() + (opts.waitMs ?? 2 * 3600_000);

  const held: string[] = [];
  const unlock = () => {
    for (const p of held.splice(0)) rmSync(p, { force: true });
  };
  let waited = false;
  try {
    // Exclusive locks first: a run waiting for the desktop should not sit on a slot meanwhile.
    for (const ex of opts.exclusive ?? []) {
      held.push(await waitForLock(slots, ex, info(), deadline, log));
    }
    let slot = 0;
    for (;;) {
      for (let n = 1; n <= MAX_SLOTS && slot === 0; n++)
        if (tryLock(join(slots, `slot-${String(n)}.lock`), info())) slot = n;
      if (slot !== 0) break;
      if (Date.now() > deadline) throw new Error('gave up waiting for a run slot');
      if (!waited) log(`runs: all ${String(MAX_SLOTS)} slots busy; waiting`);
      waited = true;
      await sleep(2000);
    }
    const slotPath = join(slots, `slot-${String(slot)}.lock`);
    held.push(slotPath);
    const port = await pickPort(slot);
    writeFileSync(slotPath, `${JSON.stringify(info(port))}\n`);

    const home = join(root, id);
    const side = join(root, `${id}.x`);
    const fakeHome = join(side, 'home');
    const workspace = join(side, 'workspace');
    const reportDir = join(root, 'reports', id);
    for (const d of [home, fakeHome, workspace, reportDir]) mkdirSync(d, { recursive: true });
    if (`${home}/runs/r_${'0'.repeat(32)}/inbox.sock`.length > 103)
      throw new Error(`${root} is too long for the agents' socket paths; pick a shorter root`);

    const claude = claudeConfig(root, side, log);
    const label = launchdLabel(home);
    const own = new Set<number>();
    let released = false;
    const release = async () => {
      if (released) return;
      released = true;
      for (const p of own) killGroup(p, 'SIGTERM');
      await sleep(own.size > 0 ? 3000 : 0);
      for (const p of own) killGroup(p, 'SIGKILL');
      await bootout(label);
      rmSync(home, { recursive: true, force: true });
      rmSync(side, { recursive: true, force: true });
      // Agents killed late can still write their session stats to ~/.claude.json, re-adding an
      // entry: the caller sweeps again later if it waits; this is the first sweep.
      log(`runs: ${forgetTrust(home)}; ${forgetTrust(side)}; ${forgetTranscripts(home)}`);
      unlock();
    };
    log(`runs: run ${id} (${opts.kind}) slot ${String(slot)} port ${String(port)} home ${home}`);
    return {
      id,
      kind: opts.kind,
      root,
      slot,
      home,
      side,
      fakeHome,
      workspace,
      reportDir,
      port,
      label,
      env: {
        CAPTAIN_RUN_SLOT_ID: id,
        CAPTAIN_HOME: home,
        CAPTAIN_WEB_PORT: String(port),
        CAPTAIN_WORKSPACE: workspace,
        ...claude.env,
      },
      claudeJson: claude.claudeJson,
      claudeTokenFile: claude.claudeTokenFile,
      release,
      ownProcess: (p) => own.add(p),
    };
  } catch (e) {
    unlock();
    throw e;
  }
}

export interface RunListing {
  slot: string;
  lock: LockInfo | undefined;
  alive: boolean;
}

export function listRuns(root = defaultRoot()): RunListing[] {
  const slots = join(resolve(root), 'slots');
  if (!existsSync(slots)) return [];
  return readdirSync(slots)
    .filter((f) => f.endsWith('.lock'))
    .sort()
    .map((f) => {
      const lock = readLock(join(slots, f));
      return { slot: f.replace(/\.lock$/, ''), lock, alive: lock !== undefined && alive(lock.pid) };
    });
}

/**
 * Clean up after runs that died without releasing: their stale locks, their homes and side
 * directories, their launchd agents, trust entries and transcripts. Live runs are left alone.
 */
export async function collectGarbage(
  root = defaultRoot(),
  log: (line: string) => void = () => undefined,
): Promise<void> {
  const r = resolve(root);
  if (!existsSync(r)) return;
  const live = new Set(
    listRuns(r)
      .filter((l) => l.alive)
      .map((l) => l.lock?.id),
  );
  for (const l of listRuns(r))
    if (!l.alive) {
      rmSync(join(r, 'slots', `${l.slot}.lock`), { force: true });
      log(`runs: removed stale lock ${l.slot} (${l.lock?.id ?? '?'})`);
    }
  for (const name of readdirSync(r)) {
    const id = name.replace(/\.x$/, '');
    if (!/^[0-9a-z]{6}$/.test(id) || live.has(id)) continue;
    const home = join(r, id);
    if (name === id) log(`runs: ${id}: ${await stopRunDaemon(home)}`);
    await bootout(launchdLabel(home));
    rmSync(join(r, name), { recursive: true, force: true });
    log(`runs: removed ${name}; ${forgetTrust(join(r, name))}; ${forgetTranscripts(home)}`);
  }
}
