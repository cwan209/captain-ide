// #22: after a daemon crash, runs are resumed on their sessions (§7.5); the Reaper marks silent
// runs stuck (§6.3); random kill -9s never break the invariants (§17.5).
import type { Ask, Run, Task } from '@captain/protocol';
import { mkdtempSync, rmSync, symlinkSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function runs(w: World): Promise<Run[]> {
  return (await w.capJson<{ items: Run[] }>`run list --limit 100`).items;
}

describe.skipIf(!realDaemonAvailable())('runs: recovery after a daemon crash', () => {
  test('an idle run is resumed on its session in the same worktree; nothing to ask', async () => {
    const w = await world({ agents: { worker: 'answer' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Keep going'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:idle --timeout 30s`;

    await w.daemon.kill9();
    await w.daemon.start();

    const all = await runs(w);
    expect(all.find((r) => r.id === run.id)?.state).toBe('interrupted');
    const next = all.find((r) => r.resumedFrom === run.id);
    expect(next).toMatchObject({ cwd: run.cwd, sessionRef: run.sessionRef, taskId: task.id });
    await w.capJson`wait --any ${next?.id ?? ''}:idle --timeout 30s`;
    expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a working run is resumed too: noted on the task, no card for the person', async () => {
    const w = await world({ agents: { worker: 'slow-task' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Mid-step'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:working --timeout 30s`;

    await w.daemon.kill9();
    await w.daemon.start();

    const next = (await runs(w)).find((r) => r.resumedFrom === run.id);
    expect(next).toBeDefined();
    // The agent is told to check its step; the person had nothing to do on the card (12/23).
    expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
    const { items } = await w.capJson<{ items: { text: string }[] }>`task history ${task.id}`;
    expect(items.some((i) => i.text.includes(`went on as ${next?.id ?? ''}`))).toBe(true);
    await w.capJson`wait --any ${next?.id ?? ''}:idle --timeout 60s`;
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  // Exploratory 12/23: with twelve agents at work Captain answered nothing for 14 s after a crash.
  test('the daemon answers before the agents that were working are up again', async () => {
    const w = await world({ agents: { worker: 'busy-long' } });
    const cut: Run[] = [];
    for (const t of ['One', 'Two', 'Three', 'Four']) {
      const { task } = await w.capJson<{ task: Task }>`task new ${t}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:working --timeout 30s`;
      cut.push(run);
    }

    await w.daemon.kill9();
    await w.daemon.start();

    const next = (await runs(w)).filter((r) => cut.some((c) => c.id === r.resumedFrom));
    expect(next).toHaveLength(4);
    expect(next.filter((r) => r.state === 'queued').length).toBeGreaterThanOrEqual(1);
    for (const r of next) await w.capJson`wait --any ${r.id}:working --timeout 60s`;
    expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  // Exploratory 12/23: each agent was given up, with a card, when Claude Code updated itself then.
  test('an agent program that is being replaced meanwhile is waited for', async () => {
    const bin = mkdtempSync(join(tmpdir(), 'agent-program-'));
    const node = join(bin, 'node');
    symlinkSync(process.execPath, node);
    try {
      const w = await world({ agents: { worker: 'busy-long' }, env: { CAPTAIN_TEST_NODE: node } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Mid-step'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:working --timeout 30s`;

      await w.daemon.kill9();
      rmSync(node);
      await w.daemon.start();
      await new Promise((r) => setTimeout(r, 2000));
      symlinkSync(process.execPath, node);

      const next = (await runs(w)).find((r) => r.resumedFrom === run.id);
      await w.capJson`wait --any ${next?.id ?? ''}:working --timeout 30s`;
      expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
    } finally {
      rmSync(bin, { recursive: true, force: true });
    }
  });
});

describe.skipIf(!realDaemonAvailable())('runs: reaper', () => {
  test('a run silent for 15 minutes (test clock) goes stuck with an ask', async () => {
    const w = await world({ agents: { worker: 'silent-work' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Quiet'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:working --timeout 30s`;

    await w.clock.advance('10m');
    expect((await w.capJson<{ run: Run }>`run get ${run.id}`).run.state).toBe('working');
    await w.clock.advance('6m');
    const after = (await w.capJson<{ run: Run }>`run get ${run.id}`).run;
    expect(after).toMatchObject({ state: 'stuck', confidence: 'guessed' });
    const asks = (await w.capJson<{ items: Ask[] }>`ask list`).items;
    expect(asks).toMatchObject([{ kind: 'stuck', runId: run.id }]);
    await w.cap`run stop ${run.id} --yes --force`;
    expect((await checkInvariants(w)).violations).toEqual([]);
  });
});

describe.skipIf(!realDaemonAvailable())('chaos: kill -9 the daemon at random moments', () => {
  test('invariants hold after every restart; every run ends resumed, interrupted or done', async () => {
    // The crash-loop guard (3 in a minute → safe mode) would trip on purpose here; widen nothing
    // else, shrink only its window.
    const w = await world({
      agents: { worker: 'slow-task' },
      env: { CAPTAIN_TEST_CRASH_WINDOW_MS: '1' },
    });
    const seed = Number(process.env['CHAOS_SEED'] ?? Date.now() % 100_000);
    let x = seed;
    const rand = () => {
      x = (x * 48_271) % 2_147_483_647;
      return x / 2_147_483_647;
    };
    const tasks: Task[] = [];
    for (let i = 0; i < 3; i++)
      tasks.push((await w.capJson<{ task: Task }>`task new ${`T${i}`}`).task);
    for (const t of tasks) await w.capJson`run start ${t.id}`;

    for (let round = 0; round < 4; round++) {
      await new Promise((r) => setTimeout(r, Math.floor(rand() * 2500)));
      await w.daemon.kill9();
      await w.daemon.start();
      const report = await checkInvariants(w);
      expect(report.violations, `seed ${seed}, round ${round}`).toEqual([]);
      const status = await w.capJson<{ phase: string }>`status`;
      expect(status.phase, `seed ${seed}`).toBe('ready');
    }
    // Every task has exactly one live-or-finished line of runs: no two live runs on one session.
    const all = await runs(w);
    const liveBySession = new Map<string, number>();
    for (const r of all) {
      if (['exited', 'killed', 'interrupted'].includes(r.state) || r.sessionRef === null) continue;
      liveBySession.set(r.sessionRef, (liveBySession.get(r.sessionRef) ?? 0) + 1);
    }
    for (const [session, n] of liveBySession) expect(n, `session ${session}`).toBe(1);
    for (const r of all.filter((r) => !['exited', 'killed', 'interrupted'].includes(r.state))) {
      await w.cap`run stop ${r.id} --yes --force`;
    }
    expect((await checkInvariants(w)).violations).toEqual([]);
  }, 180_000);
});
