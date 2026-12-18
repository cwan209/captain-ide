// Record what the TS core does, so the Rust port (rust/crates/captain-core) can be checked against
// it step by step: every result, error and event, and the tables at the end (TECH_DESIGN §5,
// docs/proposals/V2-RUST.md §6). The TS core is frozen, so these files change only when a
// scenario is added:
//
//   node scripts/core-parity/record.ts
//
// Ids and the clock are deterministic, so both cores make the same ids at the same times.
import { mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { CaptainError, ID_PREFIXES, type IdKind } from '../../packages/protocol/src/index.ts';
import {
  MIGRATIONS,
  createCore,
  openDb,
  type Core,
  type Db,
} from '../../packages/core/src/index.ts';
import { handWritten } from './scenarios.ts';
import { fuzz } from './fuzz.ts';

const OUT = join(
  import.meta.dirname,
  '..',
  '..',
  'rust',
  'crates',
  'captain-core',
  'tests',
  'parity',
);

export interface Step {
  /** `cmd:<domain>.<name>` or `q:<domain>.<name>`. */
  op: string;
  /**
   * Command params, or the query's arguments (an array). `$<step>.<path>` names an earlier result;
   * a function computes them from the core's state (the fuzzer).
   */
  params?: unknown;
  actor?: string;
  dryRun?: boolean;
  key?: string;
}

interface Recorded {
  op: string;
  ctx?: { actor: string; now: string; dryRun?: boolean; idempotencyKey?: string };
  params: unknown;
  expect: unknown;
}

export const BASE_MS = Date.UTC(2026, 11, 18, 0, 0, 0);

export function makeCore(): { core: Core; db: Db } {
  let n = 0x1000;
  let cmd = 0;
  const db = openDb(':memory:');
  const core = createCore(db, {
    newId: (kind: IdKind) => `${ID_PREFIXES[kind]}_${(n++).toString(16).padStart(32, '0')}`,
    newCmdId: () => `cmd-${String(++cmd)}`,
  });
  return { core, db };
}

/** Maps and other non-JSON values become plain JSON. */
export function plain(v: unknown): unknown {
  if (v instanceof Map) return Object.fromEntries([...v].map(([k, x]) => [String(k), plain(x)]));
  if (Array.isArray(v)) return v.map(plain);
  if (typeof v === 'object' && v !== null) {
    return Object.fromEntries(
      Object.entries(v)
        .filter(([, x]) => x !== undefined)
        .map(([k, x]) => [k, plain(x)]),
    );
  }
  return v;
}

function errorOf(e: unknown): unknown {
  if (e instanceof CaptainError) {
    return plain({ code: e.code, message: e.message, hint: e.hint, data: e.data });
  }
  return { code: 'internal', message: e instanceof Error ? e.message : String(e) };
}

function lookup(results: unknown[], ref: string): unknown {
  const m = /^\$(\d+)\.(.+)$/.exec(ref);
  if (m?.[1] === undefined || m[2] === undefined) return ref;
  let at: unknown = results[Number(m[1])];
  for (const k of m[2].split('.')) {
    at = typeof at === 'object' && at !== null ? (at as Record<string, unknown>)[k] : undefined;
  }
  if (at === undefined) throw new Error(`placeholder ${ref} names nothing`);
  return at;
}

function resolve(v: unknown, results: unknown[]): unknown {
  if (typeof v === 'string' && /^\$\d+\.[\w.]+$/.test(v)) return lookup(results, v);
  if (typeof v === 'string') {
    return v.replace(/\$\d+\.[\w.]+/g, (ref) => String(lookup(results, ref)));
  }
  if (Array.isArray(v)) return v.map((x) => resolve(x, results));
  if (typeof v === 'object' && v !== null) {
    return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, resolve(x, results)]));
  }
  return v;
}

type Fn = (...args: unknown[]) => unknown;

function target(core: Core, op: string): Fn {
  const [kind, path] = op.split(':');
  if (path === undefined) throw new Error(`bad op ${op}`);
  const [domain, name] = path.split('.');
  const root = (kind === 'cmd' ? core.cmd : core.query) as unknown as Record<
    string,
    Record<string, Fn>
  >;
  const fn = domain === undefined || name === undefined ? undefined : root[domain]?.[name];
  if (fn === undefined) throw new Error(`no ${op}`);
  return fn;
}

/** Run one step against `core`, returning the result (for placeholders) and what to record. */
export function runStep(
  core: Core,
  s: Step,
  index: number,
  results: unknown[],
): { result: unknown; recorded: Recorded } {
  const raw = typeof s.params === 'function' ? (s.params as (c: Core) => unknown)(core) : s.params;
  const params = resolve(raw ?? (s.op.startsWith('q:') ? [] : {}), results);
  const fn = target(core, s.op);
  if (s.op.startsWith('cmd:')) {
    const ctx = {
      actor: s.actor === undefined ? 'user' : String(resolve(s.actor, results)),
      now: new Date(BASE_MS + index * 1000).toISOString(),
      ...(s.dryRun === true ? { dryRun: true } : {}),
      ...(s.key === undefined ? {} : { idempotencyKey: s.key }),
    };
    try {
      const out = fn(ctx, params) as { result: unknown; events: unknown[]; replayed: boolean };
      return {
        result: out.result,
        recorded: {
          op: s.op,
          ctx,
          params,
          expect: plain({ ok: out.result, events: out.events, replayed: out.replayed }),
        },
      };
    } catch (e) {
      return {
        result: undefined,
        recorded: { op: s.op, ctx, params, expect: { err: errorOf(e) } },
      };
    }
  }
  const args = Array.isArray(params) ? params : [params];
  try {
    const result = fn(...(args as unknown[]));
    return { result, recorded: { op: s.op, params: args, expect: plain({ ok: result }) } };
  } catch (e) {
    return { result: undefined, recorded: { op: s.op, params: args, expect: { err: errorOf(e) } } };
  }
}

/** Every row of every table, in insertion order. */
export function tables(db: Db): Record<string, unknown[]> {
  const names = db
    .prepare(
      "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )
    .pluck()
    .all() as string[];
  return Object.fromEntries(
    names.map((t) => [t, db.prepare(`SELECT * FROM ${t} ORDER BY rowid`).all()]),
  );
}

function record(name: string, steps: Step[]): void {
  const { core, db } = makeCore();
  const results: unknown[] = [];
  const out: Recorded[] = [];
  steps.forEach((s, i) => {
    const { result, recorded } = runStep(core, s, i, results);
    results.push(result);
    out.push(recorded);
  });
  writeGolden(`${name}.json`, { name, steps: out, tables: tables(db) });
}

function writeGolden(file: string, value: unknown): void {
  mkdirSync(OUT, { recursive: true });
  writeFileSync(join(OUT, file), `${JSON.stringify(value)}\n`);
}

/** Schema made by every migration, and an old (v12) database migrated to the latest. */
function migrations(): void {
  const fresh = openDb(':memory:');
  const schema = fresh
    .prepare(
      "SELECT type, name, tbl_name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY name",
    )
    .all();
  const dir = join(tmpdir(), `core-parity-${String(process.pid)}`);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  const path = join(dir, 'v12.db');
  const old = openDb(path, { migrations: MIGRATIONS.slice(0, 12) });
  const seed = [
    "INSERT INTO tasks (id, parent_id, ord, title, phase, intent, version, created_at, updated_at) VALUES ('t_00000000000000000000000000001001', NULL, 1, 'Old task', 'approved', 'todo', 0, '2026-12-01T00:00:00.000Z', '2026-12-01T00:00:00.000Z')",
    ...[1.5, 2.25, 0.75].map(
      (usd, i) =>
        `INSERT INTO runs (id, task_id, role, adapter, model, cwd, session_ref, state, confidence, run_token, log_path, cost_usd, created_at) VALUES ('r_0000000000000000000000000000200${String(i)}', 't_00000000000000000000000000001001', 'worker', 'claude-code', 'opus', '/w', 'sess-1', 'exited', 'certain', 'tok-${String(i)}-0123456789abcdef', '/l/${String(i)}', ${String(usd)}, '2026-12-01T00:0${String(i)}:00.000Z')`,
    ),
    "INSERT INTO runs (id, task_id, role, adapter, model, cwd, session_ref, state, confidence, run_token, log_path, cost_usd, created_at) VALUES ('r_00000000000000000000000000002009', 't_00000000000000000000000000001001', 'worker', 'claude-code', 'opus', '/w', 'sess-2', 'exited', 'certain', 'tok-9-0123456789abcdef', '/l/9', 0.5, '2026-12-01T00:09:00.000Z')",
    "INSERT INTO asks (id, task_id, kind, route_to, author, body, state, created_at) VALUES ('a_00000000000000000000000000003001', 't_00000000000000000000000000001001', 'question', 'user', 'run:r_00000000000000000000000000002000', 'Which way?', 'open', '2026-12-01T00:10:00.000Z')",
  ];
  for (const sql of seed) old.exec(sql);
  old.close();
  const migrated = openDb(path, { backupsDir: join(dir, 'backups'), now: new Date(BASE_MS) });
  writeGolden('migrations.json', {
    schema,
    seed,
    fromVersion: 12,
    tables: tables(migrated),
  });
  migrated.close();
  rmSync(dir, { recursive: true, force: true });
}

for (const [name, steps] of Object.entries(handWritten)) record(name, steps);
for (const seed of [1, 2, 3]) record(`fuzz-${String(seed)}`, fuzz(seed, 220));
migrations();
