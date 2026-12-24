// Exploratory X1 and X2 (12/22): what changes while a task is being verified counts. A subtask added
// during its parent's check ran, passed and stayed on the parent's branch, because the parent had
// passed and landed on main without it; a task set back to todo during its check became done and
// landed. Rust only: the TS daemon is frozen.
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { child, node, setIntent, sleep, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const start = (worker: string) =>
  world({
    agents: { worker, verifier: 'verify-gated', leader: 'idle' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1', CAPTAIN_SCHEDULER: '1' },
  });

function open(w: World, gate: string): void {
  const gates = join(dirname(w.home), 'gates');
  mkdirSync(gates, { recursive: true });
  writeFileSync(join(gates, gate), '');
}

/** The daemon's first `git status` for a check waits until `end`; HEAD was read before it. */
function slowLook(w: World) {
  const [begun, go] = [join(w.home, 'look-begun'), join(w.home, 'look-go')];
  const git = execFileSync('sh', ['-c', 'command -v git'], { encoding: 'utf8' }).trim();
  writeFileSync(
    join((w.env['PATH'] ?? '').split(':')[0] ?? '', 'git'),
    `#!/bin/sh
case "$*" in *"status --porcelain --untracked-files=all") if mkdir "${begun}" 2>/dev/null; then
  i=0; while [ ! -e "${go}" ] && [ $i -lt 600 ]; do sleep 0.1; i=$((i+1)); done
fi ;; esac
exec "${git}" "$@"
`,
    { mode: 0o755 },
  );
  return {
    begun: () => existsSync(begun),
    end: () => {
      writeFileSync(go, '');
    },
  };
}

const runs = async (w: World, id: string, role: Run['role']) =>
  (await w.capJson<{ items: Run[] }>`run list --limit 200`).items.filter(
    (r) => r.taskId === id && r.role === role,
  );
const intent = async (w: World, id: string) => (await node(w, id)).intent;
const onMain = (w: World) =>
  execFileSync('git', ['ls-tree', '--name-only', 'main'], { cwd: w.repo, encoding: 'utf8' });

async function running(w: World, title: string): Promise<string> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${title} --phase approved --brief ${'write a file'} --acceptance ${'file exists'}`;
  await w.capJson<{ run: Run }>`run start ${task.id}`;
  return task.id;
}

const checked = (w: World, id: string, n = 1) =>
  until(`${id} being checked`, async () => (await runs(w, id, 'verifier')).length === n, 60_000);

/** The whole tree is verified again after its new subtask, and both land. */
async function landsWhole(w: World, id: string, kid: string, checks: number): Promise<void> {
  await checked(w, kid);
  expect(await intent(w, id)).toBe('todo');
  expect(onMain(w)).not.toContain(`${id}.txt`);
  open(w, `verify-${kid}`);
  await until('the subtask to be done', async () => (await intent(w, kid)) === 'done');
  open(w, `verify-${id}`);
  await until('the tree to be done', async () => (await intent(w, id)) === 'done', 60_000);
  await until('the tree to land', () => Promise.resolve(onMain(w).includes(`${id}.txt`)));
  expect(onMain(w)).toContain(`${kid}.txt`);
  expect(await runs(w, id, 'verifier')).toHaveLength(checks);
  expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
  expect((await checkInvariants(w)).violations).toEqual([]);
}

describe.skipIf(!realDaemonAvailable())(
  'a task that changes while it is verified',
  { timeout: 180_000 },
  () => {
    test('a subtask added during the check lands with its parent', async () => {
      const w = await start('commit-task');
      const id = await running(w, 'Parent');
      await checked(w, id);
      const kid = (await child(w, id, 'Late')).id;
      expect(await intent(w, id)).toBe('todo');
      await landsWhole(w, id, kid, 2);
    });

    test('a subtask added while the worker finishes lands with its parent', async () => {
      const w = await start('gated-commit');
      const id = await running(w, 'Parent');
      await until(
        'the commit',
        async () =>
          (await w.capJson<{ items: unknown[] }>`task commits ${id}`).items.length > 0 ||
          (await runs(w, id, 'worker')).some((r) => r.state === 'working'),
      );
      await sleep(1500);
      const kid = (await child(w, id, 'Late')).id;
      open(w, id);
      open(w, kid);
      await landsWhole(w, id, kid, 1);
    });

    // Exploratory G2 (12/22): the daemon took a person's edits for the verifier's, reverted them and
    // deleted their new files; only daemon.log said so.
    test('what a person edits during the check is kept, and they are told', async () => {
      const w = await start('commit-task');
      const id = await running(w, 'Edited');
      await checked(w, id);
      const dir = join(w.home, 'worktrees', id);
      writeFileSync(join(dir, 'README.md'), 'my edit\n');
      writeFileSync(join(dir, 'person-notes.md'), 'my notes\n');
      open(w, `verify-${id}`);
      await until('it to land', () => Promise.resolve(onMain(w).includes(`${id}.txt`)));
      // Checked and landed without what nobody had checked.
      expect(await runs(w, id, 'verifier')).toHaveLength(2);
      expect(onMain(w)).not.toContain('person-notes.md');
      const { items } = await w.capJson<{ items: Ask[] }>`ask list --state open`;
      expect(items).toEqual([expect.objectContaining({ kind: 'event', routeTo: 'user' })]);
      const body = items[0]?.body ?? '';
      expect(body).toMatch(/README\.md.*person-notes\.md/);
      const branch = /quoll\/\S+-saved-[0-9a-f]+/.exec(body)?.[0] ?? '';
      const kept = (f: string) =>
        execFileSync('git', ['show', `${branch}:${f}`], { cwd: w.repo, encoding: 'utf8' });
      expect(kept('README.md')).toBe('my edit\n');
      expect(kept('person-notes.md')).toBe('my notes\n');
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    // Real Claude (12/23): the check was void and the person was asked to press "verify again".
    // The same card came when the turn ended while the check was still reading the worktree (12/24).
    test.each(['after the check began', 'while the check looks at the worktree'])(
      'a worker that commits once more %s: checked again, no card',
      async (when) => {
        const w = await start('commit-after');
        const look = when.startsWith('while') ? slowLook(w) : undefined;
        const id = await running(w, 'One more');
        const stopped = async () => (await runs(w, id, 'worker')).every((r) => r.state === 'idle');
        if (look) await until('the look to begin', () => Promise.resolve(look.begun()), 60_000);
        else await checked(w, id);
        open(w, `after-${id}`);
        await until('the worker to be done', stopped, 60_000);
        look?.end();
        await checked(w, id);
        open(w, `verify-${id}`);
        await until(
          'it to land',
          () => Promise.resolve(onMain(w).includes(`${id}-after.txt`)),
          60_000,
        );
        expect(await runs(w, id, 'verifier')).toHaveLength(2);
        expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
        expect((await checkInvariants(w)).violations).toEqual([]);
      },
    );

    // Exploratory V2 (12/22): the check passed against the old text and the task landed.
    test.each([
      ['criteria', '--acceptance'],
      ['brief', '--brief'],
    ])('a new %s during the check: verified again before it lands', async (_what, flag) => {
      const w = await start('commit-task');
      const id = await running(w, 'Reworded');
      await checked(w, id);
      const [first] = await runs(w, id, 'verifier');
      const { version } = await node(w, id);
      await w.capJson`task set ${id} ${flag} ${'file exists and is not empty'} --expect-version ${version}`;
      await checked(w, id, 2);
      expect(await intent(w, id)).toBe('verify');
      expect(onMain(w)).not.toContain(`${id}.txt`);
      const old = (await runs(w, id, 'verifier')).find((r) => r.id === first?.id);
      expect(['exited', 'killed']).toContain(old?.state);
      open(w, `verify-${id}`);
      await until('it to land', () => Promise.resolve(onMain(w).includes(`${id}.txt`)));
      expect(await intent(w, id)).toBe('done');
      expect(await runs(w, id, 'verifier')).toHaveLength(2);
      expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });

    test('set back to todo during the check: it stays todo and nothing lands', async () => {
      const w = await start('commit-task');
      const id = await running(w, 'Not yet');
      await checked(w, id);
      await setIntent(w, id, 'todo');
      open(w, `verify-${id}`);
      await until('the verifier to stop', async () =>
        (await runs(w, id, 'verifier')).every((r) => ['exited', 'killed'].includes(r.state)),
      );
      await sleep(3000);
      expect(await intent(w, id)).toBe('todo');
      expect(onMain(w)).not.toContain(`${id}.txt`);
      expect(await runs(w, id, 'verifier')).toHaveLength(1);
      expect((await checkInvariants(w)).violations).toEqual([]);

      // Still theirs to finish: checked again, it lands.
      await w.capJson`task verify ${id}`;
      await until('it to land', () => Promise.resolve(onMain(w).includes(`${id}.txt`)));
      expect(await intent(w, id)).toBe('done');
    });
  },
);
