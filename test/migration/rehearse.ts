// Migration rehearsal (docs/proposals/V2-MIGRATION.md, V2-RUST §7 step 4). Runs the TS and the Rust
// daemon on copies of a real CAPTAIN_HOME and diffs what each serves, without ever touching the
// original: the database is copied with VACUUM INTO from a read-only connection, the person's
// running agents are made unreachable (pids dropped, proc.json left behind), and every process the
// daemons start goes through shims (claude = fake agent, git = read-only guard, gh = refused).
//
//   node test/migration/rehearse.ts --from ~/.captain --out ~/.captain-runs/mig-HHMM [--plist <LaunchAgent>]
//     [--impl ts,rust,rollback] [--settle 15] [--keep-pids-unsafe]
//
// Output in --out: base/ (the snapshot), <impl>/ (each daemon's copy, its log and query dump),
// report.md (diff summary). Exit 0 when the dumps match after normalisation, 1 otherwise.
import { execFileSync, spawn, spawnSync, type ChildProcess } from 'node:child_process';
import {
  chmodSync,
  cpSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from 'node:fs';
import { homedir } from 'node:os';
import { dirname, join, relative, resolve } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { parseArgs } from 'node:util';
import { z } from 'zod';

const REPO_ROOT = resolve(import.meta.dirname, '../..');
const RUST_CAPI =
  process.env['CAPTAIN_REHEARSAL_RUST_CAPI'] ?? join(REPO_ROOT, 'rust/target/debug/capi');
const TS_DAEMON = join(REPO_ROOT, 'packages/daemon/src/main.ts');
const TS_CAPI = join(REPO_ROOT, 'packages/cli/dist/capi.mjs');
const FAKE_AGENT = join(REPO_ROOT, 'test/fake-agent/main.ts');

const { values } = parseArgs({
  options: {
    from: { type: 'string', default: join(homedir(), '.captain') },
    out: { type: 'string' },
    plist: { type: 'string' },
    workspace: { type: 'string' },
    'trust-workspace': { type: 'boolean', default: false },
    impl: { type: 'string', default: 'ts,rust,rollback' },
    settle: { type: 'string', default: '30' },
    'keep-pids-unsafe': { type: 'boolean', default: false },
  },
});

const log = (line: string): void => {
  process.stdout.write(`${line}\n`);
};
const die = (msg: string): never => {
  process.stderr.write(`rehearse: ${msg}\n`);
  process.exit(2);
};

const FROM = resolve(values.from);
const OUT = resolve(values.out ?? die('--out is required'));
if (!existsSync(join(FROM, 'captain.db'))) die(`no captain.db in ${FROM}`);
if (OUT === FROM || OUT.startsWith(`${FROM}/`) || FROM.startsWith(`${OUT}/`)) {
  die('--out must be outside --from');
}
if (existsSync(OUT) && readdirSync(OUT).length > 0) die(`${OUT} is not empty`);
// Each copy's runs/<id>/inbox.sock must fit a unix socket path (103 bytes on macOS); the Rust
// daemon refuses longer ones up front, which would show up as a bogus TS/Rust difference.
const sockLen = Buffer.byteLength(
  join(OUT, 'rollback/home/runs', `r_${'0'.repeat(32)}`, 'inbox.sock'),
);
if (sockLen > 103)
  die(`--out is too long: socket paths would be ${String(sockLen)} bytes (max 103)`);

/** What a copy takes from the original. Not taken: secrets/ (OAuth refresh tokens rotate: a copy
 * refreshing one would sign the real install out), user.key, web sessions, worktrees (their .git
 * points back into the real repos), backups, installed binaries, logs, the live socket and spool. */
const COPY = [
  'config.json',
  'connectors.json',
  'skills',
  'captain',
  'captain-resume.json',
  'sources.seeded',
  'snapshots',
  'runs',
];

// ---- snapshot ---------------------------------------------------------------------------------

function snapshot(base: string): void {
  mkdirSync(base, { recursive: true });
  const src = new DatabaseSync(join(FROM, 'captain.db'), { readOnly: true });
  // One read transaction: a consistent copy while the live daemon keeps writing (WAL).
  src.exec(`VACUUM INTO '${join(base, 'captain.db').replaceAll("'", "''")}'`);
  src.close();
  for (const name of COPY) {
    const p = join(FROM, name);
    if (!existsSync(p)) continue;
    cpSync(p, join(base, name), {
      recursive: true,
      // A proc.json names live processes of the real install; the copy's reconcile would kill them.
      filter: (f) => !f.endsWith('/proc.json') && !f.endsWith('.sock'),
    });
  }
}

const rowsOf = (db: DatabaseSync, sql: string): Record<string, unknown>[] => db.prepare(sql).all();

function tables(db: DatabaseSync): string[] {
  return rowsOf(
    db,
    "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
  )
    .map((r) => String(r['name']))
    .sort();
}

/** Every id and uuid in the snapshot, to tell old rows from ones a copy made. */
function knownIds(path: string): { ids: Set<string>; uuids: Set<string> } {
  const db = new DatabaseSync(path, { readOnly: true });
  const ids = new Set<string>();
  const uuids = new Set<string>();
  for (const t of tables(db)) {
    for (const row of rowsOf(db, `SELECT * FROM "${t}"`)) {
      for (const cell of Object.values(row)) {
        if (typeof cell !== 'string') continue;
        for (const m of cell.matchAll(ID)) ids.add(m[0]);
        for (const m of cell.matchAll(UUID)) uuids.add(m[0]);
      }
    }
  }
  db.close();
  return { ids, uuids };
}

function dbFacts(path: string): Record<string, unknown> {
  const db = new DatabaseSync(path, { readOnly: true });
  const counts: Record<string, number> = {};
  for (const t of tables(db)) {
    counts[t] = Number(rowsOf(db, `SELECT count(*) AS n FROM "${t}"`)[0]?.['n'] ?? 0);
  }
  const userVersion = rowsOf(db, 'PRAGMA user_version')[0]?.['user_version'];
  const meta = Object.fromEntries(
    rowsOf(db, 'SELECT k, v FROM meta').map((r) => [String(r['k']), r['v']]),
  );
  const schema = rowsOf(
    db,
    'SELECT name, sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY name',
  )
    .map((r) => `${String(r['name'])}: ${String(r['sql'])}`)
    .join('\n');
  const maxSeq = Number(rowsOf(db, 'SELECT max(seq) AS s FROM events')[0]?.['s'] ?? 0);
  db.close();
  return { counts, userVersion, meta, schema, maxSeq };
}

/** Point the copy at itself: every text cell naming the original home names the copy instead. */
function retarget(home: string): void {
  const db = new DatabaseSync(join(home, 'captain.db'));
  for (const t of tables(db)) {
    const cols = rowsOf(db, `PRAGMA table_info("${t}")`)
      .filter((c) => String(c['type']).toUpperCase() === 'TEXT')
      .map((c) => String(c['name']));
    for (const c of cols) {
      db.prepare(`UPDATE "${t}" SET "${c}" = replace("${c}", ?, ?) WHERE instr("${c}", ?) > 0`).run(
        FROM,
        home,
        FROM,
      );
    }
  }
  if (!values['keep-pids-unsafe']) {
    // The runs the real daemon calls live are the person's agents, running right now.
    db.exec('UPDATE runs SET pid = NULL, pgid = NULL, pid_start = NULL');
  }
  db.close();
}

// ---- shims ------------------------------------------------------------------------------------

const READ_ONLY_GIT = [
  'rev-parse',
  'status',
  'log',
  'diff',
  'show',
  'ls-files',
  'cat-file',
  'merge-base',
  'for-each-ref',
  'symbolic-ref',
  'config',
  'remote',
  'rev-list',
  'show-ref',
  'grep',
  'ls-tree',
  'describe',
  'var',
  'check-ignore',
  'name-rev',
  'blame',
  'diff-tree',
  'diff-index',
  'diff-files',
  'version',
  '--version',
];

function writeShims(bin: string, logDir: string): void {
  mkdirSync(bin, { recursive: true });
  const realGit = execFileSync('sh', ['-c', 'command -v git']).toString().trim();
  const sh = (name: string, body: string): void => {
    writeFileSync(join(bin, name), `#!/bin/sh\n${body}\n`);
    chmodSync(join(bin, name), 0o755);
  };
  // Read-only git only; anything else is logged and refused. `worktree list` and `branch --list`
  // read, the rest of those subcommands write.
  sh(
    'git',
    [
      `printf '%s\\t%s\\n' "$PWD" "$*" >> '${logDir}/git.log'`,
      'sub=""; for a in "$@"; do case "$a" in -C|-c) skip=1; continue;; esac;',
      '  if [ -n "$skip" ]; then skip=""; continue; fi; case "$a" in -*) continue;; esac; sub="$a"; break; done',
      `case "$sub" in ${READ_ONLY_GIT.join('|')}) exec '${realGit}' "$@";; esac`,
      `case "$*" in *"worktree list"*|*"branch --list"*|*"branch --show-current"*) exec '${realGit}' "$@";; esac`,
      `printf 'REFUSED\\t%s\\t%s\\n' "$PWD" "$*" >> '${logDir}/git.log'`,
      'echo "rehearsal: git $sub refused (read-only copy)" >&2; exit 1',
    ].join('\n'),
  );
  sh(
    'gh',
    `printf '%s\\t%s\\n' "$PWD" "$*" >> '${logDir}/gh.log'\necho 'rehearsal: gh refused' >&2\nexit 1`,
  );
  // claude = the fake agent idling, with its argv and cwd recorded: what each daemon would resume.
  sh(
    'claude',
    [
      `printf '%s\\t%s\\n' "$PWD" "$*" >> '${logDir}/claude.log'`,
      `exec '${process.execPath}' '${FAKE_AGENT}' --script idle "$@"`,
    ].join('\n'),
  );
}

// ---- daemons ----------------------------------------------------------------------------------

type Impl = 'ts' | 'rust' | 'rollback';

function plistEnv(): Record<string, string> {
  const p = values.plist;
  if (p === undefined) return {};
  const json = execFileSync('plutil', ['-convert', 'json', '-o', '-', p]).toString();
  const parsed = z
    .object({
      EnvironmentVariables: z.record(z.string(), z.string()).optional(),
      WorkingDirectory: z.string().optional(),
    })
    .parse(JSON.parse(json));
  const env = { ...parsed.EnvironmentVariables };
  if (env['CAPTAIN_WORKSPACE'] === undefined && parsed.WorkingDirectory !== undefined) {
    env['CAPTAIN_WORKSPACE'] = parsed.WorkingDirectory;
  }
  return env;
}

/** Only Claude's workspace trust carries over to the fake HOME, nothing else from ~/.claude.json. */
function fakeUserHome(userHome: string): void {
  mkdirSync(userHome, { recursive: true });
  const real = join(homedir(), '.claude.json');
  const projects: Record<string, unknown> = {};
  if (existsSync(real)) {
    const parsed = z
      .object({ projects: z.record(z.string(), z.unknown()).optional() })
      .safeParse(JSON.parse(readFileSync(real, 'utf8')));
    if (parsed.success) {
      for (const [dir, v] of Object.entries(parsed.data.projects ?? {})) {
        const trusted = z.object({ hasTrustDialogAccepted: z.literal(true) }).safeParse(v);
        if (trusted.success) projects[dir] = { hasTrustDialogAccepted: true };
      }
    }
  }
  writeFileSync(join(userHome, '.claude.json'), JSON.stringify({ projects }, null, 2));
}

/** Only for a source without the real ~/.claude.json (seed.ts): trust as the person would have. */
function trust(userHome: string, dir: string): void {
  const p = join(userHome, '.claude.json');
  const cur = z
    .object({ projects: z.record(z.string(), z.unknown()) })
    .parse(JSON.parse(readFileSync(p, 'utf8')));
  cur.projects[dir] = { hasTrustDialogAccepted: true };
  writeFileSync(p, JSON.stringify(cur, null, 2));
}

interface World {
  impl: Impl;
  dir: string;
  home: string;
  userHome: string;
  logs: string;
  env: Record<string, string>;
}

function makeWorld(impl: Impl, base: string, reuseHomeOf?: World): World {
  const dir = join(OUT, impl);
  const home = reuseHomeOf?.home ?? join(dir, 'home');
  const userHome = join(dir, 'user');
  const logs = join(dir, 'logs');
  const bin = join(dir, 'bin');
  mkdirSync(logs, { recursive: true });
  if (reuseHomeOf === undefined) {
    cpSync(base, home, { recursive: true });
    retarget(home);
  }
  fakeUserHome(userHome);
  writeShims(bin, logs);
  const capPath = impl === 'rust' ? RUST_CAPI : join(bin, 'capi');
  if (impl !== 'rust') {
    writeFileSync(join(bin, 'capi'), `#!/bin/sh\nexec '${process.execPath}' '${TS_CAPI}' "$@"\n`);
    chmodSync(join(bin, 'capi'), 0o755);
  }
  const fromPlist = plistEnv();
  const env: Record<string, string> = {
    ...Object.fromEntries(Object.entries(fromPlist).filter(([k]) => !k.startsWith('GIT_'))),
    PATH: `${bin}:${dirname(process.execPath)}:/usr/bin:/bin:/usr/sbin:/sbin`,
    HOME: userHome,
    CAPTAIN_HOME: home,
    CAPTAIN_CLAUDE_PATH: join(bin, 'claude'),
    CAPTAIN_CAP_PATH: capPath,
    CAPTAIN_WEB_PORT: 'off',
    // Nothing new starts: only what the switch itself does (reconcile, resume) is compared.
    CAPTAIN_SCHEDULER: '0',
    CAPTAIN_AUTO_PR: '0',
    CAPTAIN_AUTO_VERIFY: '0',
    CAPTAIN_DB_BACKUP: '0',
    CAPTAIN_GITHUB_WATCH: '0',
    FAKE_AGENT_LOG_DIR: logs,
    LANG: 'en_US.UTF-8',
  };
  if (values.workspace !== undefined) env['CAPTAIN_WORKSPACE'] = resolve(values.workspace);
  env['CAPTAIN_WORKSPACE'] ??= dir;
  if (values['trust-workspace']) trust(userHome, env['CAPTAIN_WORKSPACE']);
  return { impl, dir, home, userHome, logs, env };
}

function capi(w: World, args: string[]): { code: number; out: string } {
  const r = spawnSync(RUST_CAPI, args, { env: w.env, encoding: 'utf8', timeout: 60_000 });
  return { code: r.status ?? -1, out: `${r.stdout}${r.stderr}` };
}

const Envelope = z.union([
  z.object({ ok: z.literal(true), data: z.unknown() }),
  z.object({ ok: z.literal(false), error: z.unknown() }),
]);

function call(w: World, method: string, params: Record<string, unknown> = {}): unknown {
  const r = capi(w, ['call', method, '--params', JSON.stringify(params), '--json']);
  try {
    const env = Envelope.parse(JSON.parse(r.out));
    return env.ok ? env.data : { error: env.error };
  } catch {
    return { error: r.out.trim().slice(0, 500), exit: r.code };
  }
}

async function startDaemon(w: World): Promise<ChildProcess> {
  const [prog, args] =
    w.impl === 'rust' ? [RUST_CAPI, ['daemon', 'run']] : [process.execPath, [TS_DAEMON]];
  const out = join(w.logs, 'daemon.log');
  writeFileSync(out, '');
  const child = spawn(prog, args, { env: w.env, cwd: w.env['CAPTAIN_WORKSPACE'], stdio: 'pipe' });
  const append = (d: Buffer): void => {
    writeFileSync(out, d, { flag: 'a' });
  };
  child.stdout.on('data', append);
  child.stderr.on('data', append);
  const deadline = Date.now() + 60_000;
  for (;;) {
    const s = call(w, 'system.status');
    const phase = z.object({ phase: z.string() }).safeParse(s);
    if (phase.success && phase.data.phase !== 'starting') {
      log(`  ${w.impl}: daemon up, phase ${phase.data.phase}`);
      return child;
    }
    if (child.exitCode !== null || Date.now() > deadline) {
      die(`${w.impl} daemon did not come up; see ${out}`);
    }
    await new Promise((r) => setTimeout(r, 250));
  }
}

async function stopDaemon(child: ChildProcess): Promise<void> {
  if (child.exitCode !== null) return;
  const done = new Promise((r) => child.once('exit', r));
  child.kill('SIGTERM');
  const t = setTimeout(() => child.kill('SIGKILL'), 15_000);
  await done;
  clearTimeout(t);
}

// ---- queries ----------------------------------------------------------------------------------

const Ids = z.object({ id: z.string() });

function collectIds(v: unknown, out: Set<string>): void {
  if (Array.isArray(v)) for (const x of v) collectIds(x, out);
  else if (v !== null && typeof v === 'object') {
    const id = Ids.safeParse(v);
    if (id.success && id.data.id.startsWith('t_')) out.add(id.data.id);
    for (const x of Object.values(v)) collectIds(x, out);
  }
}

function paged(w: World, method: string, params: Record<string, unknown>): unknown[] {
  const items: unknown[] = [];
  let cursor: string | undefined;
  for (let i = 0; i < 200; i++) {
    const r = call(w, method, { ...params, limit: 500, ...(cursor ? { cursor } : {}) });
    const p = z
      .object({ items: z.array(z.unknown()), nextCursor: z.string().nullish() })
      .safeParse(r);
    if (!p.success) return [r];
    items.push(...p.data.items);
    if (!p.data.nextCursor) break;
    cursor = p.data.nextCursor;
  }
  return items;
}

function dump(w: World, baseMaxSeq: number): Record<string, unknown> {
  const d: Record<string, unknown> = {};
  for (const m of [
    'system.status',
    'system.repos',
    'system.orphans',
    'captain.status',
    'captain.prime',
    'source.list',
    'watch.list',
    'connector.list',
    'db.backups',
    'ask.trees',
  ]) {
    d[m] = call(w, m);
  }
  d['captain.history'] = paged(w, 'captain.history', {});
  for (const state of ['open', 'answered', 'dismissed']) {
    d[`ask.list ${state}`] = paged(w, 'ask.list', { state });
  }
  const tree = call(w, 'task.tree', { includeArchived: true });
  d['task.tree'] = tree;
  const ids = new Set<string>();
  collectIds(tree, ids);
  for (const id of [...ids].sort()) {
    d[`task.get ${id}`] = call(w, 'task.get', { id });
    d[`task.brief ${id}`] = call(w, 'task.brief', { id });
    d[`task.commits ${id}`] = call(w, 'task.commits', { id });
    d[`task.history ${id}`] = paged(w, 'task.history', { id });
    d[`verdict.list ${id}`] = call(w, 'verdict.list', { taskId: id });
    d[`run.cost ${id}`] = call(w, 'run.cost', { taskId: id });
    d[`plan.get ${id}`] = call(w, 'plan.get', { id });
    d[`comment.list ${id}`] = call(w, 'comment.list', { rootId: id });
  }
  const runs = paged(w, 'run.list', {});
  d['run.list'] = runs;
  for (const r of runs) {
    const id = Ids.safeParse(r);
    if (id.success) d[`run.get ${id.data.id}`] = call(w, 'run.get', { id: id.data.id });
  }
  // History as it was at the snapshot: the copy's own startup events come after it.
  const events: unknown[] = [];
  let since = 0;
  while (since < baseMaxSeq) {
    const r = call(w, 'events.tail', { since, limit: 1000 });
    const p = z.object({ events: z.array(z.looseObject({ seq: z.number() })) }).safeParse(r);
    if (!p.success || p.data.events.length === 0) break;
    for (const e of p.data.events) if (e.seq <= baseMaxSeq) events.push(e);
    since = p.data.events.at(-1)?.seq ?? baseMaxSeq;
  }
  d['events.tail (snapshot)'] = events;
  return d;
}

const ID = /\b([a-z]{1,2})_([0-9a-f]{32})\b/g;
const SHORT = /\b([a-z]{1,2})_([0-9a-f]{8})\b/g;
const ISO = /\b\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z\b/g;
const STAMP = /\b\d{8}T\d{6}Z\b/g;
const UUID = /\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/g;

/** Rows the copy created after the snapshot get fresh ids and times in each copy; numbering them
 * in order of appearance keeps what they are and drops what they happen to be called. */
interface Renames {
  known: Set<string>;
  map: Map<string, string>;
  snapshotAt: string;
  uuids: Set<string>;
}

/** Same data, different copy: home paths and per-start values say nothing about the migration. */
function normalise(v: unknown, w: World, r: Renames): unknown {
  if (typeof v === 'string') {
    const fresh = (full: string, prefix: string): string => {
      if (r.known.has(full)) return full;
      let n = r.map.get(full);
      if (n === undefined) {
        n = `<new ${prefix}${String(r.map.size + 1)}>`;
        r.map.set(full, n);
      }
      return n;
    };
    let s = v
      .replaceAll(w.home, '<HOME>')
      .replaceAll(w.userHome, '<USER>')
      .replaceAll(w.dir, '<DIR>');
    s = s.replace(ID, (full, p: string) => fresh(full, p));
    s = s.replace(SHORT, (full, p: string, hex: string) => {
      for (const [k, n] of r.map) if (k.startsWith(`${p}_`) && k.endsWith(hex)) return n;
      return full;
    });
    s = s.replace(UUID, (u) => (r.uuids.has(u) ? u : '<new uuid>'));
    const compact = r.snapshotAt.replace(/[-:]/g, '').replace(/\.\d+Z$/, 'Z');
    s = s.replace(STAMP, (t) => (t > compact ? '<after snapshot>' : t));
    return s.replace(ISO, (t) => (t > r.snapshotAt ? '<after snapshot>' : t));
  }
  if (Array.isArray(v)) return v.map((x) => normalise(x, w, r));
  if (v !== null && typeof v === 'object') {
    const o: Record<string, unknown> = {};
    for (const [k, x] of Object.entries(v)) {
      if (['pid', 'startedAt', 'daemonEpoch', 'buildHash'].includes(k)) continue;
      o[String(normalise(k, w, r))] = normalise(x, w, r);
    }
    return o;
  }
  return v;
}

function diff(a: unknown, b: unknown, path: string, out: string[]): void {
  if (out.length > 400) return;
  if (JSON.stringify(a) === JSON.stringify(b)) return;
  const isObj = (x: unknown): x is Record<string, unknown> =>
    x !== null && typeof x === 'object' && !Array.isArray(x);
  if (isObj(a) && isObj(b)) {
    for (const k of new Set([...Object.keys(a), ...Object.keys(b)]))
      diff(a[k], b[k], `${path}.${k}`, out);
    return;
  }
  if (Array.isArray(a) && Array.isArray(b) && a.length === b.length) {
    a.forEach((x, i) => {
      diff(x, b[i], `${path}[${String(i)}]`, out);
    });
    return;
  }
  const show = (x: unknown): string =>
    x === undefined ? '(missing)' : JSON.stringify(x).slice(0, 300);
  out.push(`- \`${path}\`: ${show(a)} → ${show(b)}`);
}

// ---- main -------------------------------------------------------------------------------------

async function main(): Promise<number> {
  if (!existsSync(RUST_CAPI)) die(`no Rust capi at ${RUST_CAPI} (cargo build -p captain-cli)`);
  if (!existsSync(TS_CAPI)) die(`no TS capi bundle at ${TS_CAPI} (pnpm -C packages/cli build)`);
  const impls = values.impl.split(',') as Impl[];
  const settle = Number(values.settle) * 1000;
  const base = join(OUT, 'base');
  log(`snapshot ${FROM} -> ${base}`);
  snapshot(base);
  const before = dbFacts(join(base, 'captain.db'));
  writeFileSync(join(OUT, 'base-facts.json'), JSON.stringify(before, null, 2));
  const maxSeq = Number(before['maxSeq']);
  const snapshotAt = new Date().toISOString();
  const known = knownIds(join(base, 'captain.db'));

  const worlds = new Map<Impl, World>();
  const dumps = new Map<Impl, unknown>();
  for (const impl of impls) {
    const w =
      impl === 'rollback'
        ? makeWorld('rollback', base, worlds.get('rust') ?? die('rollback needs rust first'))
        : makeWorld(impl, base);
    // rollback = the TS daemon on the copy the Rust daemon just ran on.
    const daemonImpl: Impl = impl === 'rollback' ? 'ts' : impl;
    const child = await startDaemon({ ...w, impl: daemonImpl });
    await new Promise((r) => setTimeout(r, settle));
    const renames: Renames = { known: known.ids, uuids: known.uuids, map: new Map(), snapshotAt };
    const d = normalise(dump(w, maxSeq), w, renames);
    writeFileSync(join(w.dir, 'dump.json'), JSON.stringify(d, null, 2));
    await stopDaemon(child);
    writeFileSync(
      join(w.dir, 'db-facts.json'),
      JSON.stringify(dbFacts(join(w.home, 'captain.db')), null, 2),
    );
    worlds.set(impl, w);
    dumps.set(impl, d);
    log(`  ${impl}: ${Object.keys(d as object).length} queries dumped`);
  }

  const lines = [
    '# Migration rehearsal',
    '',
    `From \`${FROM}\` at ${new Date().toISOString()}.`,
    '',
  ];
  lines.push('## Snapshot', '', '```json', JSON.stringify(before['counts'], null, 2), '```', '');
  let differing = 0;
  const pairs: [Impl, Impl][] = [
    ['ts', 'rust'],
    ['ts', 'rollback'],
  ];
  for (const [a, b] of pairs) {
    if (!dumps.has(a) || !dumps.has(b)) continue;
    const out: string[] = [];
    diff(dumps.get(a), dumps.get(b), '', out);
    differing += out.length;
    lines.push(
      `## ${a} vs ${b}: ${out.length === 0 ? 'identical' : `${out.length} differences`}`,
      '',
      ...out,
      '',
    );
  }
  for (const [impl, w] of worlds) {
    const facts = JSON.parse(readFileSync(join(w.dir, 'db-facts.json'), 'utf8')) as Record<
      string,
      unknown
    >;
    lines.push(`## ${impl}: database after`, '');
    lines.push(
      `- user_version ${String(facts['userVersion'])} (snapshot ${String(before['userVersion'])}), schema ${facts['schema'] === before['schema'] ? 'unchanged' : 'CHANGED'}`,
    );
    lines.push(`- rows: ${JSON.stringify(facts['counts'])}`);
    const daemonLog = readFileSync(join(w.logs, 'daemon.log'), 'utf8')
      .split('\n')
      .filter((l) => /"level":"(warn|error|WARN|ERROR)"/.test(l))
      .map((l) => l.replaceAll(w.home, '<HOME>').slice(0, 400));
    lines.push(`- daemon warnings/errors: ${String(daemonLog.length)}`);
    if (daemonLog.length > 0) lines.push('', '```', ...daemonLog.slice(0, 40), '```');
    for (const f of ['git.log', 'gh.log', 'claude.log']) {
      const p = join(w.logs, f);
      const body = existsSync(p) ? readFileSync(p, 'utf8').replaceAll(w.home, '<HOME>').trim() : '';
      lines.push(`- ${f}: ${body === '' ? 'nothing' : ''}`);
      if (body !== '') lines.push('', '```', body.split('\n').slice(0, 60).join('\n'), '```');
    }
    lines.push('');
  }
  lines.push(`Sizes: base ${du(base)}.`);
  writeFileSync(join(OUT, 'report.md'), `${lines.join('\n')}\n`);
  log(`report: ${join(OUT, 'report.md')} (${differing} differences)`);
  return differing === 0 ? 0 : 1;
}

function du(p: string): string {
  let n = 0;
  const walk = (q: string): void => {
    const s = statSync(q);
    if (s.isDirectory()) for (const e of readdirSync(q)) walk(join(q, e));
    else n += s.size;
  };
  walk(p);
  return `${(n / 1e6).toFixed(1)} MB in ${relative(OUT, p)}`;
}

main().then(
  (code) => process.exit(code),
  (e: unknown) => {
    process.stderr.write(`rehearse: ${e instanceof Error ? (e.stack ?? e.message) : String(e)}\n`);
    process.exit(1);
  },
);
