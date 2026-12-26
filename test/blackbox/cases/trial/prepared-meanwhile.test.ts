// Installing the dependencies of an eval's versions takes minutes, and the app goes on meanwhile:
// the person presses Start again, cancels the task, or updates Quoll, which restarts the daemon.
import { existsSync, readdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task, Trial } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const slowWorld = async () => {
  const w = await world({ agents: { worker: 'asks-and-stops' } });
  const slow = 'case "$PWD" in *try*) sleep 1.5;; esac';
  writeFileSync(
    join(w.home, 'config.json'),
    JSON.stringify({ setup: { repos: { [w.repo]: [slow] } } }),
  );
  const { task } = await w.capJson<{
    task: Task;
  }>`task new Pages --phase approved --brief b --acceptance a`;
  const start = () => w.cap`trial start ${task.id} --variants sonnet,haiku --budget 2 --json`;
  const dirs = () => {
    const all = join(w.home, 'worktrees');
    return existsSync(all) ? readdirSync(all).sort() : [];
  };
  const tries = [`${task.id}-try-1`, `${task.id}-try-2`];
  const begun = () =>
    until('a version being made', () =>
      Promise.resolve(existsSync(join(w.home, 'worktrees', `${task.id}-try-1`))),
    );
  const trials = async () => (await w.capJson<{ items: Trial[] }>`trial list`).items;
  return { w, task, start, dirs, tries, begun, trials };
};

describe.skipIf(!realDaemonAvailable())('while an eval gets ready', () => {
  test('a second start leaves the first alone', async () => {
    const { w, start, dirs, tries, begun, trials } = await slowWorld();
    const first = start();
    await begun();
    const second = await start();
    expect(second.stdout).toContain('already has trial');
    expect((await first).code).toBe(0);
    expect(dirs()).toEqual(tries);
    expect(await trials()).toHaveLength(1);
    expect((await w.capJson<{ items: Run[] }>`run list`).items).toHaveLength(2);
  }, 60_000);

  test('a cancelled task gets no eval', async () => {
    const { w, task, start, dirs, begun, trials } = await slowWorld();
    const first = start();
    await begun();
    await w.capJson`task set ${task.id} --intent cancelled --expect-version ${String(task.version)}`;
    expect((await first).stdout).toContain('was cancelled');
    expect(await trials()).toEqual([]);
    expect(dirs()).toEqual([]);
  }, 60_000);

  test('a restart takes away what was half made, and the next start works', async () => {
    const { w, start, dirs, tries, begun } = await slowWorld();
    const first = start();
    await begun();
    await w.daemon.kill9();
    await first;
    await w.daemon.start();
    await until('the half-made version gone', () => Promise.resolve(dirs().length === 0));
    expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
    expect((await start()).code).toBe(0);
    expect(dirs()).toEqual(tries);
  }, 60_000);
});
