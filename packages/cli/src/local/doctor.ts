import { execFile } from 'node:child_process';
import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { createRequire } from 'node:module';
import { homedir, userInfo } from 'node:os';
import { delimiter, dirname, join } from 'node:path';
import { type DaemonStatus, METHODS, type ResultOf } from '@captain/protocol';
import type { GlobalOpts } from '../args.ts';
import { connect } from '../client.ts';
import { buildHash, credential, type Env, socketPath } from '../env.ts';
import { printResult } from '../output.ts';
import { labelFor, plistEnvValue, plistPath, plistProgram, probeDaemon } from './daemon.ts';
import type { LocalIo } from './io.ts';
import { CLI_NAME, installedBuild, installLayout, isOurShim, LEGACY_CLI_NAMES } from './layout.ts';

export type CheckStatus = 'ok' | 'warn' | 'fail' | 'skip';

export interface Check {
  id: string;
  status: CheckStatus;
  summary: string;
  /** What to run or change, when it is not ok. */
  fix?: string;
}

export interface ExecResult {
  code: number;
  stdout: string;
  stderr: string;
}

/** Everything doctor touches outside the file system, so tests can stand in for it. */
export interface DoctorDeps {
  env: Env;
  platform: NodeJS.Platform;
  /** Directory of the running CLI, to find a checkout around it. */
  here: string;
  exec(file: string, args: readonly string[], timeoutMs?: number): Promise<ExecResult>;
  probe(socket: string): Promise<boolean>;
  status(): Promise<DaemonStatus>;
  /** `db.backups`; absent or rejecting (a daemon from before protocol 1.4) skips the check. */
  backups?(): Promise<ResultOf<'db.backups'>>;
  nowMs?(): number;
}

const HOUR_MS = 3_600_000;

function age(ms: number): string {
  const h = ms / HOUR_MS;
  return h < 1
    ? 'under an hour'
    : h < 48
      ? `${String(Math.floor(h))}h`
      : `${String(Math.floor(h / 24))}d`;
}

/** How old the newest daily DB backup is (§5.7): a schedule that stopped working warns. */
export function dbBackupCheck(r: ResultOf<'db.backups'>, nowMs: number): Check {
  const last = r.items.find((b) => b.kind === 'daily');
  const fix = `${CLI_NAME} db backup`;
  const schedule = r.auto.enabled ? '' : ' (daily backups are off: CAPTAIN_DB_BACKUP=0)';
  if (last === undefined) {
    return {
      id: 'db-backup',
      status: 'warn',
      summary: `no DB backup in ${r.dir} yet${schedule}`,
      fix,
    };
  }
  const ms = nowMs - Date.parse(last.at);
  // Two intervals: one missed run (a sleeping laptop) is normal, two is not.
  const stale = ms > 2 * r.auto.intervalMinutes * 60_000;
  return {
    id: 'db-backup',
    status: stale ? 'warn' : 'ok',
    summary: `last DB backup ${age(ms)} ago: ${last.path}${schedule}`,
    ...(stale ? { fix } : {}),
  };
}

export const DOCTOR_USAGE = `${CLI_NAME} doctor [--json]`;

/** The modules every Captain install needs to load natively (§2). */
const NATIVE = ['node-pty', 'better-sqlite3'] as const;

/** Where captaind's code and native modules come from: an install or a checkout. */
interface Source {
  kind: 'installed' | 'checkout';
  root: string;
  /** Node that runs captaind. */
  node: string;
  /** Resolves a native module's directory the way captaind would. */
  moduleDir(name: (typeof NATIVE)[number]): string | null;
  hash: string;
}

export function findCheckout(here: string): string | null {
  for (let dir = here; ; dir = dirname(dir)) {
    if (existsSync(join(dir, 'packages', 'daemon', 'package.json'))) return dir;
    if (dirname(dir) === dir) return null;
  }
}

function source(d: DoctorDeps): Source | null {
  const l = installLayout(d.env);
  const inst = installedBuild(l);
  const checkout = findCheckout(d.here);
  // A CLI run from a checkout checks the checkout, even when a release is installed too.
  if (checkout !== null) {
    const reqDaemon = createRequire(join(checkout, 'packages', 'daemon', 'package.json'));
    const reqCore = createRequire(join(checkout, 'packages', 'core', 'package.json'));
    return {
      kind: 'checkout',
      root: checkout,
      node: process.execPath,
      hash: buildHash(d.env),
      moduleDir: (name) => {
        try {
          const req = name === 'better-sqlite3' ? reqCore : reqDaemon;
          return dirname(req.resolve(`${name}/package.json`));
        } catch {
          return null;
        }
      },
    };
  }
  if (inst === null) return null;
  return {
    kind: 'installed',
    root: inst.dir,
    node: existsSync(join(inst.dir, 'node')) ? join(inst.dir, 'node') : process.execPath,
    hash: inst.hash,
    moduleDir: (name) => {
      const p = join(inst.dir, 'node_modules', name);
      return existsSync(p) ? p : null;
    },
  };
}

/** node-pty's helper binaries; a missing exec bit breaks every pty with "posix_spawnp failed". */
export function spawnHelpers(ptyDir: string): string[] {
  const out: string[] = [];
  const pre = join(ptyDir, 'prebuilds');
  if (existsSync(pre)) {
    for (const d of readdirSync(pre)) {
      const p = join(pre, d, 'spawn-helper');
      if (existsSync(p)) out.push(p);
    }
  }
  const built = join(ptyDir, 'build', 'Release', 'spawn-helper');
  if (existsSync(built)) out.push(built);
  return out;
}

const isExecutable = (p: string) => (statSync(p).mode & 0o111) === 0o111;

/** Every file named `name` on PATH, in order, without duplicates. */
export function onPath(name: string, pathVar: string | undefined): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const dir of (pathVar ?? '').split(delimiter)) {
    if (dir === '' || seen.has(dir)) continue;
    seen.add(dir);
    const p = join(dir, name);
    try {
      if (statSync(p).isFile() && isExecutable(p)) out.push(p);
    } catch {
      // not there
    }
  }
  return out;
}

/**
 * Hooks from the person's own Claude Code settings. Claude merges them into every session it starts,
 * Captain's agents included, so a global Stop or PermissionRequest hook can block or answer for them.
 */
export function globalClaudeHooks(
  claudeDir: string,
): { file: string; event: string; command: string }[] {
  const out: { file: string; event: string; command: string }[] = [];
  for (const name of ['settings.json', 'settings.local.json']) {
    const file = join(claudeDir, name);
    let parsed: unknown;
    try {
      parsed = JSON.parse(readFileSync(file, 'utf8'));
    } catch {
      continue;
    }
    const hooks = isRecord(parsed) ? parsed['hooks'] : undefined;
    if (!isRecord(hooks)) continue;
    for (const [event, groups] of Object.entries(hooks)) {
      if (!Array.isArray(groups)) continue;
      for (const g of groups) {
        const list = isRecord(g) ? g['hooks'] : undefined;
        if (!Array.isArray(list)) continue;
        for (const h of list) {
          const cmd = isRecord(h) ? h['command'] : undefined;
          out.push({ file, event, command: typeof cmd === 'string' ? cmd : '(non-command hook)' });
        }
      }
    }
  }
  return out;
}

function isRecord(v: unknown): v is Record<string, unknown> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

const short = (s: string, n = 70) => (s.length > n ? `${s.slice(0, n - 1)}…` : s);

/** Runs every check; never throws. Order is roughly "can it start" → "is it running" → "is it clean". */
export async function runChecks(d: DoctorDeps): Promise<Check[]> {
  const checks: Check[] = [];
  const add = (c: Check) => {
    checks.push(c);
  };
  const l = installLayout(d.env);
  const home = homedir();
  const src = source(d);
  const label = labelFor(l.home);
  const plistFile = plistPath(label);
  const plist =
    d.platform === 'darwin' && existsSync(plistFile) ? readFileSync(plistFile, 'utf8') : '';

  // 1. Install
  if (src === null) {
    add({
      id: 'install',
      status: 'fail',
      summary: `no installed build under ${l.daemonDir} and not run from a checkout`,
      fix: 'install with install.sh (see README)',
    });
  } else {
    add({
      id: 'install',
      status: 'ok',
      summary:
        src.kind === 'installed'
          ? `build ${src.hash} in ${src.root}`
          : `checkout ${src.root} (dev build)`,
    });
  }

  // 2. Native modules, node-pty's spawn-helper, a real pty
  if (src !== null) {
    const ptyDir = src.moduleDir('node-pty');
    const missing = NATIVE.filter((m) => src.moduleDir(m) === null);
    if (missing.length > 0) {
      add({
        id: 'native-modules',
        status: 'fail',
        summary: `missing ${missing.join(', ')}`,
        fix: src.kind === 'checkout' ? 'pnpm install' : 'run install.sh again',
      });
    }
    if (ptyDir !== null) {
      const helpers = spawnHelpers(ptyDir);
      const bad = helpers.filter((p) => !isExecutable(p));
      if (helpers.length === 0) {
        add({
          id: 'spawn-helper',
          status: d.platform === 'darwin' ? 'fail' : 'skip',
          summary: `no spawn-helper in ${ptyDir}`,
        });
      } else if (bad.length > 0) {
        add({
          id: 'spawn-helper',
          status: 'fail',
          summary: `not executable: ${bad.join(', ')} (every pty fails with posix_spawnp)`,
          fix: `chmod 755 ${bad.map((p) => `'${p}'`).join(' ')}`,
        });
      } else {
        add({ id: 'spawn-helper', status: 'ok', summary: `${String(helpers.length)} executable` });
      }
      if (d.platform === 'darwin') {
        const nodes = NATIVE.flatMap((m) => {
          const dir = src.moduleDir(m);
          return dir === null ? [] : nativeBinaries(dir);
        });
        const unsigned: string[] = [];
        for (const f of [...nodes, ...helpers]) {
          if ((await d.exec('codesign', ['--verify', f])).code !== 0) unsigned.push(f);
        }
        add(
          unsigned.length === 0
            ? {
                id: 'codesign',
                status: 'ok',
                summary: `${String(nodes.length + helpers.length)} binaries signed`,
              }
            : {
                id: 'codesign',
                status: 'fail',
                summary: `Apple Silicon refuses unsigned native code: ${unsigned.map((f) => short(f, 60)).join(', ')}`,
                fix: `codesign -s - -f ${unsigned.map((f) => `'${f}'`).join(' ')}`,
              },
        );
      }
    }
    if (missing.length === 0) {
      const r = await d.exec(
        src.node,
        ['-e', PTY_PROBE, src.moduleDir('node-pty') ?? '', src.moduleDir('better-sqlite3') ?? ''],
        15_000,
      );
      add(
        r.code === 0 && r.stdout.includes('PTY_OK') && r.stdout.includes('SQLITE_OK')
          ? {
              id: 'pty',
              status: 'ok',
              summary: `node ${r.stdout.split('\n')[0] ?? ''} loads both modules and opens a pty`,
            }
          : {
              id: 'pty',
              status: 'fail',
              summary: `loading native modules or opening a pty failed: ${short(probeError(r.stderr || r.stdout), 120)}`,
              fix: 'fix the checks above; if they pass, an endpoint security tool may block posix_spawn (ask IT)',
            },
      );
    }
  }

  // 3. Daemon
  const sock = socketPath(d.env);
  if (await d.probe(sock)) {
    try {
      const st = await d.status();
      const cliHash = src?.hash ?? buildHash(d.env);
      if (st.phase === 'safe_mode') {
        add({
          id: 'daemon',
          status: 'fail',
          summary: 'running in safe mode after repeated crashes: nothing is resumed or scheduled',
          fix: `read ${join(l.home, 'logs', 'captaind.err.log')}, then ${CLI_NAME} daemon restart`,
        });
      } else if (st.buildHash !== cliHash) {
        add({
          id: 'daemon',
          status: 'warn',
          summary: `running build ${st.buildHash}, but this ${CLI_NAME} is ${cliHash}`,
          fix: `${CLI_NAME} daemon restart (once no run is working)`,
        });
      } else {
        add({
          id: 'daemon',
          status: 'ok',
          summary: `running (${st.phase}, pid ${String(st.pid)}, ${String(st.liveRuns)} live runs)`,
        });
      }
      if (d.backups !== undefined) {
        const r = await d.backups().catch(() => null);
        if (r !== null) add(dbBackupCheck(r, d.nowMs?.() ?? Date.now()));
      }
    } catch (e) {
      add({ id: 'daemon', status: 'warn', summary: `answers but status failed: ${String(e)}` });
    }
  } else {
    add({
      id: 'daemon',
      status: 'fail',
      summary: `not running (${sock})`,
      fix:
        d.platform === 'darwin'
          ? plist
            ? `${CLI_NAME} daemon start; if it stops again, read ${join(l.home, 'logs', 'captaind.err.log')}`
            : `${CLI_NAME} daemon install`
          : `run it in the foreground: node ${src?.kind === 'installed' ? join(src.root, 'captaind.mjs') : 'packages/daemon/src/main.ts'} run`,
    });
  }

  // 4. LaunchAgent
  if (d.platform === 'darwin') {
    if (!plist) {
      add({
        id: 'launchd',
        status: 'warn',
        summary: `no LaunchAgent (${plistFile}): the daemon will not start at login`,
        fix: `${CLI_NAME} daemon install`,
      });
    } else {
      const [node, entry] = plistProgram(plist);
      const gone = [node, entry].filter((p) => p !== undefined && !existsSync(p));
      const loaded =
        (await d.exec('launchctl', ['print', `gui/${String(userInfo().uid)}/${label}`])).code === 0;
      if (gone.length > 0) {
        add({
          id: 'launchd',
          status: 'fail',
          summary: `LaunchAgent points at files that are gone: ${gone.join(', ')}`,
          fix: `${CLI_NAME} daemon install (from the install you want to use)`,
        });
      } else if (!loaded) {
        add({
          id: 'launchd',
          status: 'warn',
          summary: `${label} is not loaded`,
          fix: `${CLI_NAME} daemon install`,
        });
      } else {
        add({ id: 'launchd', status: 'ok', summary: `${label} loaded, runs ${entry ?? '?'}` });
      }
    }
  }

  // 5. PATH: our command first, nothing else with its name; leftovers of the old name
  const pathVar = d.env['PATH'];
  const hits = onPath(CLI_NAME, pathVar);
  const [first] = hits;
  const others = hits.filter((p) => !isOurShim(p));
  if (first === undefined) {
    add({
      id: 'path',
      status: src?.kind === 'checkout' ? 'warn' : 'fail',
      summary: `${CLI_NAME} is not on PATH`,
      fix:
        src?.kind === 'checkout'
          ? `from a checkout, run ${join(src.root, 'packages', 'cli', 'bin', CLI_NAME)} or put that directory on PATH`
          : (pathVar ?? '').split(delimiter).includes(l.binDir)
            ? 'run install.sh again'
            : `add ${l.binDir} to PATH: echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc`,
    });
  } else if (!isOurShim(first) && src?.kind === 'installed') {
    add({
      id: 'path',
      status: 'fail',
      summary: `${first} comes first on PATH and is not Captain's (${String(hits.length)} ${CLI_NAME} on PATH)`,
      fix: `put ${l.binDir} earlier in PATH, or remove ${first} if it is stale`,
    });
  } else if (others.length > 0 && src?.kind === 'installed') {
    add({
      id: 'path',
      status: 'warn',
      summary: `other ${CLI_NAME} on PATH, shadowed by ours: ${others.join(', ')}`,
    });
  } else {
    add({ id: 'path', status: 'ok', summary: `${CLI_NAME} → ${first}` });
  }
  for (const old of LEGACY_CLI_NAMES) {
    const ours = onPath(old, pathVar).filter((p) => isOurShim(p));
    if (ours.length > 0) {
      add({
        id: `path-${old}`,
        status: 'warn',
        summary: `old ${old} shim from an earlier install: ${ours.join(', ')} (the command is ${CLI_NAME} now)`,
        fix: `rm ${ours.map((p) => `'${p}'`).join(' ')}`,
      });
    }
  }

  // 6. Claude Code, on the PATH the daemon gives agents
  const agentPath = plistEnvValue(plist, 'PATH') ?? pathVar;
  const [claude] = onPath('claude', agentPath);
  if (claude === undefined) {
    add({
      id: 'claude',
      status: 'fail',
      summary: `claude is not on the daemon's PATH${plist ? ' (from the LaunchAgent)' : ''}`,
      fix: plist
        ? `${CLI_NAME} daemon install from a shell where \`which claude\` works (it records PATH)`
        : 'install Claude Code',
    });
  } else {
    const v = await d.exec(claude, ['--version'], 10_000);
    add(
      v.code === 0
        ? {
            id: 'claude',
            status: 'ok',
            summary: `${claude} ${v.stdout.trim().split('\n')[0] ?? ''}`,
          }
        : {
            id: 'claude',
            status: 'fail',
            summary: `${claude} --version failed: ${short(v.stderr.trim())}`,
          },
    );
  }

  // 7. Global Claude hooks that also run inside agents
  const hooks = globalClaudeHooks(join(home, '.claude'));
  if (hooks.length === 0) {
    add({ id: 'claude-hooks', status: 'ok', summary: 'no global Claude Code hooks' });
  } else {
    const events = [...new Set(hooks.map((h) => h.event))];
    add({
      id: 'claude-hooks',
      status: 'warn',
      summary: `${String(hooks.length)} global hook(s) also run in every Captain agent (${events.join(', ')}): ${hooks
        .slice(0, 3)
        .map((h) => `${h.event}: ${short(h.command, 50)}`)
        .join('; ')}`,
      fix: 'make them exit early when CAPTAIN_RUN_ID is set, or move them to project settings',
    });
  }

  // 7b. ~/.claude.json, where the daemon records workspace trust for its worktrees (§8.2)
  add(claudeTrustFile(join(home, '.claude.json')));

  // 8. Electron (checkout only; an install uses the browser version)
  if (src?.kind === 'checkout') {
    let dir: string | null;
    try {
      dir = dirname(
        createRequire(join(src.root, 'packages', 'desktop', 'package.json')).resolve(
          'electron/package.json',
        ),
      );
    } catch {
      dir = null;
    }
    const ok = dir !== null && existsSync(join(dir, 'path.txt')) && existsSync(join(dir, 'dist'));
    add(
      ok
        ? { id: 'electron', status: 'ok', summary: `binary in ${join(dir ?? '', 'dist')}` }
        : {
            id: 'electron',
            status: 'warn',
            summary:
              'Electron binary not downloaded (blocked github.com, or ELECTRON_SKIP_BINARY_DOWNLOAD)',
            fix: `ELECTRON_MIRROR=<your mirror>/electron/ node ${join(dir ?? 'node_modules/electron', 'install.js')}; or use the browser version: ${CLI_NAME} open`,
          },
    );
  } else if (src !== null) {
    add({
      id: 'electron',
      status: 'skip',
      summary: `installed builds use the browser version (${CLI_NAME} open)`,
    });
  }

  // 9. Workspace
  const ws = plistEnvValue(plist, 'CAPTAIN_WORKSPACE') ?? d.env['CAPTAIN_WORKSPACE'];
  if (ws === undefined || ws === '') {
    add({
      id: 'workspace',
      status: 'warn',
      summary: 'no workspace set: the daemon works in its own directory',
      fix: `install.sh --workspace <repo>, or set CAPTAIN_WORKSPACE and ${CLI_NAME} daemon install`,
    });
  } else if (!existsSync(join(ws, '.git'))) {
    add({
      id: 'workspace',
      status: 'fail',
      summary: `${ws} is not a git repository`,
      fix: 'point --workspace at the repository Captain works in',
    });
  } else {
    add({ id: 'workspace', status: 'ok', summary: ws });
  }

  // 10. Data directory permissions: the DB and user.key live there
  if (existsSync(l.home)) {
    const mode = statSync(l.home).mode & 0o777;
    add(
      (mode & 0o077) === 0
        ? { id: 'home', status: 'ok', summary: `${l.home} (0${mode.toString(8)})` }
        : {
            id: 'home',
            status: 'warn',
            summary: `${l.home} is readable by others (0${mode.toString(8)})`,
            fix: `chmod 700 '${l.home}'`,
          },
    );
  }
  return checks;
}

/**
 * The daemon writes `projects[<worktree>].hasTrustDialogAccepted` here and refuses when it cannot
 * parse the file; agents in new worktrees then stop at Claude's trust prompt (§8.2).
 */
export function claudeTrustFile(file: string): Check {
  let text: string;
  try {
    text = readFileSync(file, 'utf8');
  } catch {
    return {
      id: 'claude-trust',
      status: 'ok',
      summary: `${file} not there yet (claude creates it)`,
    };
  }
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    return {
      id: 'claude-trust',
      status: 'warn',
      summary: `${file} is not valid JSON: Captain will not record worktree trust, agents stop at the trust prompt`,
      fix: 'start claude once so it rewrites the file, or fix it by hand',
    };
  }
  const projects = isRecord(parsed) ? parsed['projects'] : undefined;
  if (projects !== undefined && !isRecord(projects)) {
    return {
      id: 'claude-trust',
      status: 'warn',
      summary: `${file} has an unexpected "projects" shape: Captain will not record worktree trust`,
    };
  }
  return { id: 'claude-trust', status: 'ok', summary: `${file} readable` };
}

/**
 * The useful line of a failed probe. An uncaught error ends with "Node.js v22…", so the last line
 * says nothing; the first `…Error: …` line holds the cause (e.g. posix_spawnp failed).
 */
export function probeError(output: string): string {
  const lines = output.trim().split('\n');
  return (
    lines.find((l) => /\b\w*Error\b:/.test(l)) ??
    lines.find((l) => l.trim() !== '') ??
    ''
  ).trim();
}

function nativeBinaries(dir: string): string[] {
  const out: string[] = [];
  const walk = (d: string, depth: number) => {
    if (depth > 3 || !existsSync(d)) return;
    for (const e of readdirSync(d, { withFileTypes: true })) {
      const p = join(d, e.name);
      if (e.isDirectory()) walk(p, depth + 1);
      else if (e.name.endsWith('.node')) out.push(p);
    }
  };
  walk(join(dir, 'prebuilds'), 0);
  walk(join(dir, 'build', 'Release'), 0);
  return out;
}

/** Loads both native modules from the given directories and opens a pty, in a child Node. */
const PTY_PROBE = `
const [ptyDir, sqlDir] = process.argv.slice(1);
console.log(process.version);
const Database = require(sqlDir);
new Database(':memory:').prepare('select 1').get();
console.log('SQLITE_OK');
const pty = require(ptyDir);
const p = pty.spawn('/bin/sh', ['-c', 'echo PTY_OK'], { cols: 80, rows: 24, env: { PATH: '/usr/bin:/bin' } });
let out = '';
p.onData((d) => { out += d; });
p.onExit(() => { console.log(out.includes('PTY_OK') ? 'PTY_OK' : 'PTY_NO_OUTPUT ' + JSON.stringify(out)); });
setTimeout(() => { console.error('pty timed out'); process.exit(1); }, 10000).unref();
`;

const MARK: Record<CheckStatus, string> = { ok: '✓', warn: '!', fail: '✗', skip: '-' };

export async function runDoctor(
  args: readonly string[],
  io: LocalIo,
  globals: GlobalOpts,
  deps?: Partial<DoctorDeps>,
): Promise<number> {
  if (args.length > 0) {
    io.stderr(`usage: ${DOCTOR_USAGE}\n`);
    return 2;
  }
  const d: DoctorDeps = {
    env: io.env,
    platform: process.platform,
    here: import.meta.dirname,
    exec: realExec,
    probe: (s) => probeDaemon(s),
    status: async () =>
      METHODS['system.status'].result.parse(await callDaemon(io, 'system.status')),
    backups: async () => METHODS['db.backups'].result.parse(await callDaemon(io, 'db.backups')),
    ...deps,
  };
  const checks = await runChecks(d);
  const failed = checks.filter((c) => c.status === 'fail').length;
  const warned = checks.filter((c) => c.status === 'warn').length;
  if (globals.json) {
    printResult(io, { ok: failed === 0, checks }, true);
  } else {
    const w = Math.max(...checks.map((c) => c.id.length));
    for (const c of checks) {
      io.stdout(`${MARK[c.status]} ${c.id.padEnd(w)}  ${c.summary}\n`);
      if (c.fix !== undefined && c.status !== 'ok')
        io.stdout(`  ${' '.repeat(w)}  fix: ${c.fix}\n`);
    }
    io.stdout(
      failed === 0 && warned === 0
        ? 'all good\n'
        : `${String(failed)} problem(s), ${String(warned)} warning(s)\n`,
    );
  }
  return failed === 0 ? 0 : 1;
}

async function callDaemon(io: LocalIo, method: 'system.status' | 'db.backups'): Promise<unknown> {
  const conn = await connect({
    socketPath: socketPath(io.env),
    buildHash: buildHash(io.env),
    clientVersion: buildHash(io.env),
    credential: credential(io.env, (p) => io.readFile(p)),
  });
  try {
    return await conn.call(method, {}, {});
  } finally {
    conn.close();
  }
}

function realExec(file: string, args: readonly string[], timeoutMs = 5000): Promise<ExecResult> {
  return new Promise((resolve) => {
    execFile(file, [...args], { timeout: timeoutMs, encoding: 'utf8' }, (err, stdout, stderr) => {
      const code = err === null ? 0 : typeof err.code === 'number' ? err.code : 1;
      resolve({ code, stdout, stderr: stderr || (err?.message ?? '') });
    });
  });
}

/** The real exec, for the one test that runs the checks against this checkout. */
export const realExecForTests = realExec;
