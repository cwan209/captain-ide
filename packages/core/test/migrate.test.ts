import { CaptainError } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { MIGRATIONS, migrate, openDb, schemaVersion } from '../src/index.ts';

describe('migrations', () => {
  test('a fresh database ends at the latest version, and migrating again is a no-op', () => {
    const db = openDb(':memory:');
    const latest = MIGRATIONS.at(-1)?.version;
    expect(schemaVersion(db)).toBe(latest);
    expect(migrate(db)).toEqual({ from: latest, to: latest });
  });

  test('versions are 1..n with no gaps', () => {
    expect(MIGRATIONS.map((m) => m.version)).toEqual(MIGRATIONS.map((_, i) => i + 1));
  });

  test('a database from a newer build is refused, not guessed at', () => {
    const db = openDb(':memory:');
    db.pragma('user_version = 999');
    expect(() => migrate(db)).toThrow(CaptainError);
  });

  test("0015 turns stored session totals into each run's own spend", () => {
    const db = openDb(':memory:', { migrations: MIGRATIONS.filter((m) => m.version < 15) });
    const insert = db.prepare(
      `INSERT INTO runs (id, role, adapter, model, cwd, session_ref, state, confidence, taken_over,
         run_token, log_path, tokens_in, tokens_out, cost_usd, cost_is_estimate, created_at)
       VALUES (?, 'captain', 'claude-code', 'haiku', '/tmp', ?, 'exited', 'certain', 0, ?, '/x', 0, 0, ?, 0, ?)`,
    );
    insert.run('run_a', 's1', 'tok-a-0123456789', 1.0, '2026-12-17T01:00:00.000Z');
    insert.run('run_b', 's1', 'tok-b-0123456789', 1.5, '2026-12-17T02:00:00.000Z');
    insert.run('run_c', 's1', 'tok-c-0123456789', 2.25, '2026-12-17T03:00:00.000Z');
    insert.run('run_d', 's2', 'tok-d-0123456789', 0.4, '2026-12-17T01:00:00.000Z');
    // Not restored: lower than the session's earlier total, so it counted from 0.
    insert.run('run_e', 's2', 'tok-e-0123456789', 0.1, '2026-12-17T02:00:00.000Z');
    migrate(db);
    const rows = db.prepare('SELECT id, cost_usd, cost_base_usd FROM runs ORDER BY id').all();
    expect(rows).toEqual([
      { id: 'run_a', cost_usd: 1, cost_base_usd: null },
      { id: 'run_b', cost_usd: 0.5, cost_base_usd: 1 },
      { id: 'run_c', cost_usd: 0.75, cost_base_usd: 1.5 },
      { id: 'run_d', cost_usd: 0.4, cost_base_usd: null },
      { id: 'run_e', cost_usd: 0.1, cost_base_usd: null },
    ]);
  });

  test('a failing migration leaves the previous version intact', () => {
    const db = openDb(':memory:');
    const v = schemaVersion(db);
    const broken = [
      ...MIGRATIONS,
      { version: v + 1, name: 'broken', sql: 'CREATE TABLE x (a); SELEC nonsense;' },
    ];
    expect(() => migrate(db, broken)).toThrow();
    expect(schemaVersion(db)).toBe(v);
    expect(db.prepare("SELECT name FROM sqlite_master WHERE name = 'x'").get()).toBeUndefined();
  });
});
