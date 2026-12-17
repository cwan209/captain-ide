import { CaptainError, ERROR_EXIT_CODES, METHODS, type MethodDef } from '@captain/protocol';
import { describe, expect, test } from 'vitest';
import { main } from '../src/main.ts';
import { capture } from './support.ts';

const envelope = (s: string): unknown => JSON.parse(s.trim());

describe('capi main', () => {
  test('success prints {ok, data} and exits 0', async () => {
    const c = capture(['task', 'get', 't_9c1d', '--json'], () => ({ task: { id: 't_x' } }));
    expect(await main(c.io)).toBe(0);
    expect(envelope(c.stdout())).toEqual({ ok: true, data: { task: { id: 't_x' } } });
    expect(c.calls).toEqual([{ method: 'task.get', params: { id: 't_9c1d' }, opts: {} }]);
  });

  test.each(Object.entries(ERROR_EXIT_CODES))(
    'daemon error %s exits %i with the envelope',
    async (code, exit) => {
      const c = capture(['task', 'get', 't_9c1d', '--json'], () => {
        throw new CaptainError(code as keyof typeof ERROR_EXIT_CODES, 'boom', 'try again', {
          current: 1,
        });
      });
      expect(await main(c.io)).toBe(exit);
      expect(envelope(c.stdout())).toEqual({
        ok: false,
        error: { code, message: 'boom', hint: 'try again', data: { current: 1 } },
      });
    },
  );

  test('a wait that times out exits 8 and still returns the cursor', async () => {
    const c = capture(['wait', '--any', 'r_42ab:idle', '--json'], () => ({
      outcome: 'timeout',
      index: null,
      cursor: 41,
    }));
    expect(await main(c.io)).toBe(8);
    expect(envelope(c.stdout())).toMatchObject({ ok: true, data: { cursor: 41 } });
  });

  test('destructive without --yes exits 9 before contacting the daemon; --yes sends confirmed', async () => {
    const no = capture(['task', 'delete', 't_7f3a', '--json']);
    expect(await main(no.io)).toBe(9);
    expect(no.calls).toHaveLength(0);
    expect(envelope(no.stdout())).toMatchObject({ ok: false, error: { code: 'confirm_required' } });

    const yes = capture(['task', 'delete', 't_7f3a', '--yes']);
    expect(await main(yes.io)).toBe(0);
    expect(yes.calls[0]?.opts).toEqual({ confirmed: true });
  });

  test('--dry-run and --idempotency-key reach the daemon for mutating methods only', async () => {
    const c = capture(['task', 'delete', 't_7f3a', '--dry-run', '--idempotency-key', 'k1']);
    expect(await main(c.io)).toBe(0);
    expect(c.calls[0]?.opts).toEqual({ dryRun: true, idempotencyKey: 'k1' });
    expect(await main(capture(['task', 'get', 't_7f3a', '--dry-run']).io)).toBe(2);
  });

  test('usage errors exit 2, validation errors exit 7, both on stderr without --json', async () => {
    const usage = capture(['task', 'new']);
    expect(await main(usage.io)).toBe(7);
    expect(usage.stderr()).toMatch(/title/);
    const unknown = capture(['task', 'frobnicate']);
    expect(await main(unknown.io)).toBe(2);
    expect(unknown.stderr()).toMatch(/task commands: .*new/);
  });

  test('a command guessed by its method name or a synonym runs the real one, with a note', async () => {
    const dep = capture(['task', 'addDep', 't_1111', 't_2222', '--json'], () => ({ dep: {} }));
    expect(await main(dep.io)).toBe(0);
    expect(dep.calls[0]).toMatchObject({
      method: 'task.addDep',
      params: { blockerId: 't_1111', blockedId: 't_2222' },
    });
    expect(envelope(dep.stdout())).toMatchObject({ ok: true });
    expect(dep.stderr()).toContain('`capi task block <blockerId> <blockedId>`');
    for (const verb of ['update', 'edit']) {
      const up = capture(
        ['task', verb, 't_9c1d', '--intent', 'verify', '--expect-version', '3'],
        () => ({
          task: {},
        }),
      );
      expect(await main(up.io)).toBe(0);
      expect(up.calls[0]).toMatchObject({
        method: 'task.update',
        params: { id: 't_9c1d', expectVersion: 3, patch: { intent: 'verify' } },
      });
    }
    const dash = capture(['task', 'add-dep', 't_1111', 't_2222'], () => ({ dep: {} }));
    expect(await main(dash.io)).toBe(0);
    expect(dash.calls[0]?.method).toBe('task.addDep');
  });

  test('--fields keeps only the named fields of listed objects', async () => {
    const c = capture(['task', 'tree', '--json', '--fields', 'id,title'], () => ({
      nodes: [{ id: 't_1', title: 'A', intent: 'todo' }],
      deps: [],
    }));
    await main(c.io);
    expect(envelope(c.stdout())).toEqual({
      ok: true,
      data: { nodes: [{ id: 't_1', title: 'A' }], deps: [] },
    });
  });

  test('capi call reaches any method with JSON params', async () => {
    const c = capture(['call', 'task.get', '--params', '{"id":"t_9c1d"}', '--json'], () => ({
      ok: 1,
    }));
    expect(await main(c.io)).toBe(0);
    expect(c.calls[0]).toMatchObject({ method: 'task.get', params: { id: 't_9c1d' } });
    expect(await main(capture(['call', 'nope.nope']).io)).toBe(2);
  });

  test('help, --help and schema work without a daemon', async () => {
    const h = capture(['help', '--json']);
    expect(await main(h.io)).toBe(0);
    const commands = (envelope(h.stdout()) as { data: { commands: { method: string | null }[] } })
      .data.commands;
    for (const m of Object.values(METHODS) as MethodDef[]) {
      // Hidden methods are plumbing (run.signal behind `capi hook`), not commands.
      if (m.cli.hidden === true) expect(commands.map((c) => c.method)).not.toContain(m.name);
      else expect(commands.map((c) => c.method)).toContain(m.name);
    }

    const one = capture(['task', 'new', '--help']);
    expect(await main(one.io)).toBe(0);
    expect(one.stdout()).toMatch(/--brief-file <path\|->/);
    expect(one.stdout()).toMatch(/capi task new "Add login page"/);

    // A local command prints its usage and does nothing (no LaunchAgent written).
    for (const words of [
      ['daemon', 'install', '--help'],
      ['uninstall', '--help'],
      ['self-update', '--help'],
    ]) {
      const l = capture(words);
      expect(await main(l.io)).toBe(0);
      expect(l.stdout()).toMatch(/Usage: capi /);
    }

    const s = capture(['schema', 'task']);
    expect(await main(s.io)).toBe(0);
    const methods = (envelope(s.stdout()) as { data: { methods: Record<string, unknown> } }).data
      .methods;
    expect(Object.keys(methods).every((n) => n.startsWith('task.'))).toBe(true);
    expect(methods['task.create']).toMatchObject({
      params: { type: 'object', required: ['title'] },
    });
    expect(h.calls).toHaveLength(0);
  });

  test('credentials: run token from env, else user.key, else none; half a run credential is refused', async () => {
    const runId = `r_${'1'.repeat(32)}`;
    const run = capture(['task', 'get', 't_1234'], undefined, {
      CAPTAIN_RUN_ID: runId,
      CAPTAIN_RUN_TOKEN: 'x'.repeat(32),
    });
    await main(run.io);
    expect(run.connectOpts()?.credential).toEqual({ kind: 'run', runId, token: 'x'.repeat(32) });

    const user = capture(
      ['task', 'get', 't_1234'],
      undefined,
      {},
      {
        '/nonexistent-captain-home/user.key': `${'k'.repeat(32)}\n`,
      },
    );
    await main(user.io);
    expect(user.connectOpts()?.credential).toEqual({ kind: 'user', key: 'k'.repeat(32) });

    const ext = capture(['task', 'get', 't_1234']);
    await main(ext.io);
    expect(ext.connectOpts()?.credential).toBeUndefined();

    const half = capture(['task', 'get', 't_1234', '--json'], undefined, { CAPTAIN_RUN_ID: runId });
    expect(await main(half.io)).toBe(5);
    expect(half.calls).toHaveLength(0);
  });
});
