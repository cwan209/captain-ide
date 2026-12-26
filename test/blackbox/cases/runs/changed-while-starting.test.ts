// Exploratory test 12/26: a task's worktree can take minutes to make (a large repository, Git LFS).
// Its agent had read the task before that, and when the text changed meanwhile nobody told it: it
// did the old work, and what was merged into its task was not done at all.
import { execFileSync } from 'node:child_process';
import { existsSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Task } from '@captain/protocol';
import { afterEach, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const git = (cwd: string, ...args: string[]) =>
  execFileSync('git', args, { cwd, encoding: 'utf8' }).trim();

/** Starts an agent whose worktree is being made until `go` is called. */
function slowStart(w: World) {
  const [slow, begun] = [join(w.home, 'slow'), join(w.home, 'begun')];
  writeFileSync(join(w.repo, '.gitattributes'), '*.bin filter=far\n');
  writeFileSync(join(w.repo, 'big.bin'), 'x\n');
  git(w.repo, 'add', '-A');
  git(w.repo, '-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-q', '-m', 'files');
  git(w.repo, 'push', '-q', 'origin', 'HEAD');
  const download = `touch ${begun}; while [ -f ${slow} ]; do sleep 0.1; done; cat`;
  git(w.repo, 'config', 'filter.far.smudge', download);
  git(w.repo, 'config', 'filter.far.clean', 'cat');
  return async (task: Task) => {
    writeFileSync(slow, '');
    const started = w.capJson`run start ${task.id}`;
    await expect.poll(() => existsSync(begun), { timeout: 20_000 }).toBe(true);
    return async () => {
      rmSync(slow);
      await started;
    };
  };
}

const heard = (w: World, words: string) =>
  w.agentLog().filter((e) => e.t === 'input' && String(e['text']).includes(words));

test.skipIf(!realDaemonAvailable())(
  'an agent hears of a change made while its worktree was being made',
  { timeout: 60_000 },
  async () => {
    const w = await world({
      agents: { worker: 'idle' },
      env: { CAPTAIN_TEST_COMMENT_BATCH_MS: '300' },
    });
    const start = slowStart(w);
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Export'} --phase approved --brief ${'a PDF'} --acceptance ok`;
    const go = await start(task);
    await w.capJson`task set ${task.id} --brief ${'a table'} --expect-version ${task.version}`;
    // Longer than Quoll waits for more changes.
    await new Promise((r) => setTimeout(r, 1000));
    await go();
    await expect
      .poll(() => heard(w, 'changed while you were working').length, { timeout: 20_000 })
      .toBe(1);
  },
);

test.skipIf(!realDaemonAvailable())(
  'an agent hears that what it builds on was done while its worktree was being made',
  { timeout: 60_000 },
  async () => {
    const w = await world({ agents: { worker: 'idle' } });
    const start = slowStart(w);
    const make = async (title: string) =>
      (await w.capJson<{ task: Task }>`task new ${title} --phase approved --brief b`).task;
    const [first, next] = [await make('Engine'), await make('Page')];
    await w.capJson`task block ${first.id} ${next.id}`;
    const go = await start(next);
    await w.clock.advance('1s');
    await w.capJson`task set ${first.id} --intent done --expect-version ${first.version}`;
    await new Promise((r) => setTimeout(r, 500));
    await go();
    await expect
      .poll(() => heard(w, 'which your task builds on, was finished').length, { timeout: 20_000 })
      .toBe(1);
  },
);
