// CLI contract (§17.2 "CLI 契约"): envelope, exit codes, --dry-run, --yes, CAS, permissions, as seen
// by a caller of the real capi binary. Runs against the protocol stub until the daemon lands, then
// against both.
import { mkdtempSync, rmSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { shortId } from '@captain/protocol';
import { closeAllWorlds, realDaemonAvailable, tokens, world } from '../../harness.ts';

afterEach(closeAllWorlds);

const daemons = realDaemonAvailable() ? (['stub', 'real'] as const) : (['stub'] as const);

describe.each(daemons)('capi against the %s daemon', (daemon) => {
  test('create, read back, list: {ok, data} envelope and exit 0', async () => {
    const w = await world({ daemon });
    const r = await w.cap`task new ${'Add login page'} --model sonnet --json`;
    expect(r.code).toBe(0);
    expect(r.envelope).toMatchObject({
      ok: true,
      data: { task: { title: 'Add login page', model: 'sonnet' } },
    });

    const { task } = await w.capJson<{ task: { id: string } }>`task new ${'Second'}`;
    const got = await w.capJson<{
      task: { id: string; title: string };
    }>`task get ${shortId(task.id)}`;
    expect(got.task).toMatchObject({ id: task.id, title: 'Second' });
    const tree = await w.capJson<{ nodes: { title: string }[] }>`task tree --fields title`;
    expect(tree.nodes).toEqual([{ title: 'Add login page' }, { title: 'Second' }]);
  });

  test('exit codes: 3 not found, 4 CAS conflict with the current value, 7 invalid, 2 usage', async () => {
    const w = await world({ daemon });
    const missing = await w.cap`task get t_ffffffff --json`;
    expect(missing.code).toBe(3);
    expect(missing.envelope).toMatchObject({ ok: false, error: { code: 'not_found' } });

    const { task } = await w.capJson<{ task: { id: string; version: number } }>`task new T`;
    const ok =
      await w.cap`task set ${task.id} --intent verify --expect-version ${task.version} --json`;
    expect(ok.code).toBe(0);
    const stale =
      await w.cap`task set ${task.id} --intent done --expect-version ${task.version} --json`;
    expect(stale.code).toBe(4);
    expect(stale.envelope).toMatchObject({
      ok: false,
      error: { code: 'conflict', data: { current: { intent: 'verify' } } },
    });

    expect((await w.cap`task set ${task.id} --intent sideways --expect-version 2`).code).toBe(7);
    expect((await w.cap`task set ${task.id} --bogus 1`).code).toBe(2);
  });

  test('--dry-run writes nothing; destructive needs --yes (exit 9)', async () => {
    const w = await world({ daemon });
    await w.cap`task new ${'Only a preview'} --dry-run --json`;
    expect((await w.capJson<{ nodes: unknown[] }>`task tree`).nodes).toHaveLength(0);

    const { task } = await w.capJson<{ task: { id: string } }>`task new Doomed`;
    expect((await w.cap`task delete ${task.id}`).code).toBe(9);
    expect((await w.cap`task delete ${task.id} --dry-run`).code).toBe(0);
    expect((await w.capJson<{ nodes: unknown[] }>`task tree`).nodes).toHaveLength(1);
    expect((await w.cap`task delete ${task.id} --yes`).code).toBe(0);
    expect((await w.capJson<{ nodes: unknown[] }>`task tree`).nodes).toHaveLength(0);
  });

  // They were taken and passed over: the first stopped Captain, the others acted twice.
  test('a dry run or a key that would not be kept is refused', async () => {
    const w = await world({ daemon });
    const stop = await w.cap`daemon stop --dry-run`;
    expect(stop.code).toBe(2);
    expect(stop.stderr).toContain('no dry run');
    expect((await w.cap`whoami`).code).toBe(0);

    const twice = await w.cap`repo create twice --idempotency-key k-2`;
    expect(twice.code).toBe(7);
    expect(twice.stderr).toContain('takes no --idempotency-key');
    expect((await w.cap`repo create --help`).stdout).toContain('no --idempotency-key');
    const raw = await w.cap`call db.backup --idempotency-key k-3`;
    expect(raw.code).toBe(7);
  });

  // §10.3: a retried write with the same key is replayed, not repeated; the stub has no store.
  test.skipIf(daemon === 'stub')(
    '--idempotency-key replays the first result; the same key for another call is exit 4',
    async () => {
      const w = await world({ daemon });
      const first = await w.capJson<{ task: { id: string } }>`task new Once --idempotency-key k-1`;
      const again = await w.capJson<{ task: { id: string } }>`task new Once --idempotency-key k-1`;
      expect(again.task.id).toBe(first.task.id);
      expect((await w.capJson<{ nodes: unknown[] }>`task tree`).nodes).toHaveLength(1);

      const reused = await w.cap`task new Other --idempotency-key k-1 --json`;
      expect(reused.code).toBe(4);
      expect(reused.envelope).toMatchObject({ ok: false, error: { code: 'conflict' } });
      expect((await w.capJson<{ nodes: unknown[] }>`task tree`).nodes).toHaveLength(1);
    },
  );

  test('identity: user key → user; no credential → external, read-only (exit 5)', async () => {
    const w = await world({ daemon });
    expect(await w.capJson<{ actor: string }>`whoami`).toMatchObject({ actor: 'user' });

    // Same daemon, a home without user.key: the caller has no credential at all.
    const bare = mkdtempSync(join(tmpdir(), 'capx-'));
    symlinkSync(join(w.home, 'captaind.sock'), join(bare, 'captaind.sock'));
    const asExternal = { CAPTAIN_HOME: bare };
    const who = await w.capArgv(['whoami', '--json'], asExternal);
    expect(who.envelope).toMatchObject({ ok: true, data: { actor: 'external' } });
    const write = await w.capArgv(['task', 'new', 'Nope', '--json'], asExternal);
    expect(write.code).toBe(5);
    expect(write.envelope).toMatchObject({ ok: false, error: { code: 'forbidden' } });
    expect((await w.capArgv(['task', 'tree', '--json'], asExternal)).code).toBe(0);
    rmSync(bare, { recursive: true, force: true });
  });

  test('daemon down: exit 6 with a hint, for every command', async () => {
    const w = await world({ daemon });
    await w.daemon.kill9();
    const r = await w.cap`task tree --json`;
    expect(r.code).toBe(6);
    expect(r.envelope).toMatchObject({ ok: false, error: { code: 'daemon_unavailable' } });
    expect(r.envelope?.ok === false ? r.envelope.error.hint : '').toMatch(
      /capi daemon (start|run)/,
    );
  });
});

describe('harness', () => {
  test('tokens: literal text splits on spaces, values stay whole and glue to neighbours', () => {
    const id = 'r_42ab';
    const title = 'two words';
    const t = (s: TemplateStringsArray, ...v: unknown[]) => tokens(s, v);
    expect(t`task new ${title} --parent t_1`).toEqual([
      'task',
      'new',
      'two words',
      '--parent',
      't_1',
    ]);
    expect(t`wait --any ${id}:idle --timeout 5s`).toEqual([
      'wait',
      '--any',
      'r_42ab:idle',
      '--timeout',
      '5s',
    ]);
    expect(t`x ${''} ${3}`).toEqual(['x', '', '3']);
  });
});
