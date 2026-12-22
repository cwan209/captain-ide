// What `capi` says back (exploratory testing 12/22, X7 and X9–X16): asks that were ignored without
// a word, hints naming options that do not exist, and `--json` that was not the usual envelope.
import { mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'what capi says back',
  { timeout: 120_000 },
  () => {
    test('its version, and an unknown command, field or double brief', async () => {
      const w = await world();
      for (const ask of ['--version', '-V', 'version']) {
        const v = await w.capArgv([ask]);
        expect(v.code).toBe(0);
        expect(v.stdout).toMatch(/^capi (local build|\d+\.\d+\.\d+\S*) \(build \S+\)\n$/);
      }
      const v: unknown = JSON.parse((await w.capArgv(['--version', '--json'])).stdout);
      expect(v).toMatchObject({ ok: true, data: { protocol: expect.any(String) as string } });

      const help = await w.capArgv(['help', 'nope']);
      expect(help.code).toBe(2);
      expect(help.stderr).toContain('unknown command: capi nope');
      const local = await w.capArgv(['help', 'task']);
      expect(local.stdout).toContain('capi task open <task>');

      const { task } = await w.capJson<{ task: Task }>`task new ${'A'} --brief ${'red \u001b[31m'}`;
      const field = await w.capArgv(['task', 'get', task.id, '--fields', 'nope']);
      expect(field.code).toBe(2);
      expect(field.stderr).toContain('task.get has no field nope');
      const some = await w.capArgv(['task', 'tree', '--fields', 'title,nope', '--json']);
      expect(some.code).toBe(0);
      expect(some.stderr).toContain('note: task.tree has no field nope');

      // Raw, the brief's colour code would colour the person's terminal.
      const shown = await w.capArgv(['task', 'get', task.id]);
      expect(shown.stdout).toContain('red \ufffd[31m');
      expect(shown.stdout).not.toContain('\u001b');

      const bin = join(mkdtempSync(join(tmpdir(), 'capw-brief-')), 'b.bin');
      writeFileSync(bin, Buffer.from([0xff, 0xfe, 0x00, 0x80]));
      const notText = await w.capArgv(['task', 'new', 'B', '--brief-file', bin]);
      expect(notText.code).toBe(2);
      expect(notText.stderr).toContain('is not UTF-8 text');
      const both = await w.capArgv(['task', 'new', 'B', '--brief', 'a', '--brief-file', bin]);
      expect(both.code).toBe(2);
      expect(both.stderr).toContain('give either --brief or --brief-file, not both');
    });

    test('--json is one envelope everywhere', async () => {
      const w = await world({ env: { CAPTAIN_WEB_PORT: '0' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'A'}`;
      const json = async (...argv: string[]) => {
        const r = await w.capArgv([...argv, '--json'], { CAPTAIN_EDITOR: '/bin/true' });
        expect(r, r.stdout + r.stderr).toMatchObject({ code: 0 });
        return JSON.parse(r.stdout) as { path?: string; data: { path?: string } };
      };
      expect(await json('daemon', 'status')).toMatchObject({ ok: true, data: { running: true } });
      expect(await json('open', '--print')).toMatchObject({
        ok: true,
        data: { url: expect.stringContaining('/auth?code=') as string, opened: false },
      });
      const opened = await json('task', 'open', task.id, '--print');
      expect(opened).toMatchObject({ ok: true, data: { taskId: task.id, opened: false } });
      // Scripts from before the envelope read the fields at the top.
      expect(opened.path).toBe(opened.data.path);
    });

    test('deleting a running task says how to stop it, with commands that exist', async () => {
      const w = await world({ agents: { worker: 'code-wip' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'A'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
      const refused = await w.capArgv(['task', 'delete', task.id, '--force', '--yes']);
      expect(refused.code).toBe(5);
      expect(refused.stderr).toContain('`capi run stop <run> --yes`');
      await w.capJson`run stop ${run.id} --yes`;
      expect((await w.capArgv(['task', 'delete', task.id, '--force', '--yes'])).code).toBe(0);
    });
  },
);
