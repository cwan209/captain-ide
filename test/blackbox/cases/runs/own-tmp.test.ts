// Claude's default temporary directory is one for all sessions of the user, and a worker overwrote
// files another session had there (12/23). Each run has its own: a resumed session keeps it, and it
// goes with the task. Rust only: the TS daemon is frozen.
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';
import { live, setIntent, until, workers } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

const tmpOf = (w: World, run: string) => readFileSync(join(w.home, 'runs', run, 'tmp-dir'), 'utf8');

async function started(w: World, title: string): Promise<{ task: Task; run: Run }> {
  const { task } = await w.capJson<{ task: Task }>`task new ${title}`;
  const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
  await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
  return { task, run };
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')('a temporary directory per run', () => {
  test('is its own, stays for a resumed session and goes with the task', async () => {
    const w = await world({ agents: { worker: 'writes-back' } });
    const a = await started(w, 'Free disk space');
    const b = await started(w, 'Sort the notes');
    const [mine, other] = [tmpOf(w, a.run.id), tmpOf(w, b.run.id)];
    expect(mine).not.toBe(other);
    writeFileSync(join(mine, 'x'), 'kept');

    await setIntent(w, a.task.id, 'done');
    await until('the worker to stop', async () =>
      (await workers(w, a.task.id)).every((r) => !live(r)),
    );
    await w.capJson`run send ${a.run.id} --text ${'How much was freed?'}`;
    await until('the resumed run', async () => (await workers(w, a.task.id)).length === 2);
    for (const r of await workers(w, a.task.id)) expect(tmpOf(w, r.id)).toBe(mine);
    expect(readFileSync(join(mine, 'x'), 'utf8')).toBe('kept');

    await until('the answer to end', async () => {
      const runs = await workers(w, a.task.id);
      for (const r of runs.filter(live)) await w.cap`run stop ${r.id} --yes --force --json`;
      return !runs.some(live);
    });
    await w.capJson`task delete ${a.task.id} --force --yes`;
    expect(existsSync(mine)).toBe(false);
    expect(existsSync(other)).toBe(true);
  }, 120_000);
});
