// Exploratory G4 (12/22): main took a pointer to a submodule commit that existed only inside the
// task's own worktree, so no other clone could check it out. Rust only: the TS daemon is frozen.
import { execFileSync, execSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { node, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const git = (cwd: string, ...args: string[]) =>
  execFileSync('git', args, { cwd, stdio: 'pipe' }).toString().trim();
const ME = ['-c', 'user.name=t', '-c', 'user.email=t@example.com'];
const LOCAL = ['-c', 'protocol.file.allow=always'];

describe.skipIf(!realDaemonAvailable())(
  'a tree that points at an unpushed submodule commit',
  { timeout: 120_000 },
  () => {
    test('waits with a card, and lands by itself once the commit is pushed', async () => {
      const w = await world({
        agents: { worker: 'idle', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_PR: '1' },
      });
      // Colours even where a program reads: the submodule did not follow then (12/26).
      const always = ['ui', 'diff', 'status', 'branch'].map((k) => `\t${k} = always\n`).join('');
      writeFileSync(join(w.home, '..', '.gitconfig'), `[color]\n${always}`);
      const lib = join(dirname(w.home), 'lib-origin');
      git(w.repo, 'clone', '-q', '--bare', w.repo, lib);
      git(w.repo, ...LOCAL, 'submodule', 'add', '-q', lib, 'lib');
      git(join(w.repo, 'lib'), 'config', 'protocol.file.allow', 'always');
      git(w.repo, ...ME, 'commit', '-q', '-m', 'add lib');
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Bump lib'} --phase approved --brief ${'b'} --acceptance ${'a'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:working,idle --timeout 60s`;
      await w.cap`run stop ${run.id} --yes`;
      await w.capJson`wait --any ${run.id}:killed,exited --timeout 30s`;
      git(run.cwd, ...LOCAL, 'submodule', 'update', '-q', '--init');
      const sub = join(run.cwd, 'lib');
      git(sub, ...ME, 'commit', '-q', '--allow-empty', '-m', 'work in lib');
      git(run.cwd, 'add', 'lib');
      git(run.cwd, ...ME, 'commit', '-q', '-m', 'bump lib');

      const pointer = () => git(w.repo, 'rev-parse', 'main:lib');
      const cards = async () => (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
      await w.capJson`task verify ${task.id}`;
      await until('the card', async () => (await cards()).length > 0);
      expect((await node(w, task.id)).intent).toBe('done');
      const [card] = await cards();
      expect(card?.body).toContain('commits in a submodule that are not pushed (lib)');
      expect(pointer()).not.toBe(git(sub, 'rev-parse', 'HEAD'));

      // The command the card ends in.
      execSync(/by itself: (.*)$/.exec(card?.body ?? '')?.[1] ?? 'false', { stdio: 'pipe' });
      await until('it to land', () => Promise.resolve(pointer() === git(sub, 'rev-parse', 'HEAD')));
      // The person's checkout has the library the landed work needs, not the old one.
      await until('the submodule to follow', () =>
        Promise.resolve(git(join(w.repo, 'lib'), 'rev-parse', 'HEAD') === pointer()),
      );
      expect(git(w.repo, 'status', '--porcelain')).toBe('');
      expect(await cards()).toEqual([]);
      expect((await checkInvariants(w)).violations).toEqual([]);
    });
  },
);
