// #21 acceptance, at the black-box layer: a run does not depend on any client. "Close the window"
// is every client going away; "reopen" is a fresh connection that must see the finished work.
// The Electron half (same flow through the UI) is recorded in the M1 integration demos.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('runs: close and reopen', () => {
  test('task new → run start → no client while the agent works → a new client sees it done', async () => {
    const w = await world({ agents: { worker: 'slow-task' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Add login page'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;

    // Every capi call above has exited: no client is connected while the agent works.
    const mid = await w.capJson<{ run: Run }>`run get ${run.id}`;
    expect(['starting', 'working']).toContain(mid.run.state);

    // Reopen: a fresh client waits for the outcome without having watched any of it.
    const waited = await w.capJson<{
      outcome: string;
    }>`wait --any ${run.id}:idle,exited --timeout 60s`;
    expect(waited.outcome).toBe('met');
    expect((await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent).toBe('verify');
    const screen = await w.cap`run screen ${run.id}`;
    expect(screen.stdout).toContain('Done: evidence logged');

    await w.cap`run stop ${run.id} --yes`;
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('kill -9 of the daemon mid-run → restart → run interrupted with an ask, task intact', async () => {
    const w = await world({ agents: { worker: 'slow-task' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Add login page'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:working --timeout 30s`;

    await w.daemon.kill9();
    await w.daemon.start();

    const after = await w.capJson<{ run: Run }>`run get ${run.id}`;
    expect(after.run.state).toBe('interrupted');
    const asks = await w.capJson<{ items: Ask[] }>`ask list`;
    expect(asks.items.some((a) => a.kind === 'interrupted' && a.taskId === task.id)).toBe(true);
    const t = await w.capJson<{ task: Task }>`task get ${task.id}`;
    expect(t.task.title).toBe('Add login page');
    expect((await checkInvariants(w)).violations).toEqual([]);
  });
});
