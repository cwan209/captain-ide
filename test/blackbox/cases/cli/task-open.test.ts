// `capi task open` (Luke 12/21): a task's code in the person's editor. The daemon says where the
// code is (`code.dir`, 1.30.0); capi starts the editor. CAPTAIN_EDITOR stands in for the editor: a
// script that writes its argv, so nothing real opens. Rust only (the TS daemon has no code.dir).
import {
  chmodSync,
  existsSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => boolean, ms = 10_000): Promise<void> {
  const end = Date.now() + ms;
  while (!fn()) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

/** An "editor" that writes its arguments, one per line, to `out`. */
function fakeEditor(): { program: string; out: string } {
  const dir = mkdtempSync(join(tmpdir(), 'capw-editor-'));
  const out = join(dir, 'argv');
  const program = join(dir, 'my editor');
  writeFileSync(program, `#!/bin/sh\nprintf '%s\\n' "$@" > '${out}'\n`);
  chmodSync(program, 0o755);
  return { program, out };
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'capi task open',
  { timeout: 120_000 },
  () => {
    test('opens the repository before a run, then the worktree at a file and line', async () => {
      const w = await world({ agents: { worker: 'code-wip' } });
      const ed = fakeEditor();
      const env = { CAPTAIN_EDITOR: ed.program };
      const { task } = await w.capJson<{ task: Task }>`task new ${'WIP'}`;

      const before = await w.capArgv(['task', 'open', task.id], env);
      expect(before.code).toBe(0);
      expect(before.stdout).toContain('note: it has not run yet');
      await until('the editor', () => existsSync(ed.out));
      expect(realpathSync(readFileSync(ed.out, 'utf8').trim())).toBe(realpathSync(w.repo));

      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
      const dir = await w.capJson<{ path: string; kind: string }>`code dir ${task.id}`;
      expect(dir.kind).toBe('worktree');

      // --print launches nothing and shows the command (the path has a space: quoted).
      const printed = await w.capArgv(
        ['task', 'open', task.id, '--file', 'README.md', '--line', '2', '--print'],
        env,
      );
      expect(printed.stdout).toBe(
        `${dir.path}\ncommand: '${ed.program}' ${dir.path} ${dir.path}/README.md\nnote: my editor can't jump to a line\n`,
      );

      // --json: the same facts as one object, nothing launched with --print.
      const asJson = await w.capArgv(
        ['task', 'open', task.id, '--file', 'README.md', '--print', '--json'],
        env,
      );
      expect(asJson.code).toBe(0);
      expect(JSON.parse(asJson.stdout)).toMatchObject({
        path: dir.path,
        kind: 'worktree',
        taskId: task.id,
        opened: false,
        command: [ed.program, dir.path, `${dir.path}/README.md`],
      });

      const opened = await w.capArgv(['task', 'open', task.id, '--file', 'README.md'], env);
      expect(opened.code).toBe(0);
      expect(opened.stdout).toContain('opened in my editor');
      await until('the editor again', () => readFileSync(ed.out, 'utf8').includes('README.md'));
      expect(readFileSync(ed.out, 'utf8')).toBe(`${dir.path}\n${dir.path}/README.md\n`);
    });

    test('usage errors and an unknown task', async () => {
      const w = await world();
      expect((await w.capArgv(['task', 'open'])).code).toBe(2);
      expect((await w.capArgv(['task', 'open', 't_1234', '--line', '3'])).code).toBe(2);
      // Not an id at all: said plainly, not "invalid code.dir params".
      const typo = await w.capArgv(['task', 'open', 'fix-login']);
      expect(typo.code).toBe(2);
      expect(typo.stderr).toContain('"fix-login" is not a task id');
      const missing = await w.capArgv(['task', 'open', 't_ffffffff', '--print']);
      expect(missing.code).toBe(3);
    });
  },
);
