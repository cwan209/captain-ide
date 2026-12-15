// #26 / §5.9 step 4: at startup the daemon lists files no task or run accounts for, asks the
// person, deletes nothing; `capi orphans remove` removes only what is still an orphan.
import { existsSync, mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('cleanup: orphan scan', () => {
  test('stray run dir and worktree are listed and asked about, removed only on request', async () => {
    const w = await world({ agents: { worker: 'answer' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Real work'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:idle --timeout 30s`;
    await w.cap`run stop ${run.id} --yes`;

    const strayRun = join(w.home, 'runs', 'r_0123456789abcdef0123456789abcdef');
    const strayTree = join(w.home, 'worktrees', 't_stray');
    mkdirSync(strayRun, { recursive: true });
    writeFileSync(join(strayRun, 'output.log'), 'old');
    mkdirSync(strayTree, { recursive: true });
    writeFileSync(join(strayTree, 'notes.txt'), 'mine?');

    await w.daemon.stop();
    await w.daemon.start();

    const listed = await w.capJson<{ runDirs: string[]; worktrees: string[] }>`orphans list`;
    expect(listed).toEqual({ runDirs: [strayRun], worktrees: [strayTree] });
    const asks = (await w.capJson<{ items: Ask[] }>`ask list`).items;
    expect(
      asks.filter((a) => a.body.includes(strayRun) && a.body.includes(strayTree)),
    ).toHaveLength(1);
    expect(existsSync(strayRun) && existsSync(strayTree)).toBe(true);

    // A live run's directory is not an orphan: asking to remove it is skipped.
    const runDir = join(w.home, 'runs', run.id);
    const params = JSON.stringify({ paths: [strayRun, strayTree, runDir] });
    const r = await w.capJson<{
      removed: string[];
      skipped: string[];
    }>`orphans remove --params ${params} --yes`;
    expect(r).toEqual({ removed: [strayRun, strayTree], skipped: [runDir] });
    expect(existsSync(strayRun) || existsSync(strayTree)).toBe(false);
    expect(existsSync(runDir)).toBe(true);

    // A second restart finds nothing and asks nothing new.
    await w.daemon.stop();
    await w.daemon.start();
    expect(await w.capJson`orphans list`).toEqual({ runDirs: [], worktrees: [] });
  });
});
