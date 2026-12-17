// #149: a claude that is starting writes back the ~/.claude.json it read at its start. That wiped
// the trust entry written for the next run's worktree a moment later and left that run at the trust
// dialog. Agents now start one at a time (the next waits for the previous session to start), and a
// stopped run takes its stuck ask with it.
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

const T = { timeout: 90_000 };
/** The fake agent checks ~/.claude.json trust like Claude (opt-in: HOME is the world's own). */
const TRUST = { FAKE_AGENT_TRUST: '1' };

describe.skipIf(!realDaemonAvailable())('workspace trust under parallel starts', T, () => {
  test('runs started back to back are not left at the trust dialog', async () => {
    const w = await world({ agents: { worker: 'stale-start' }, env: TRUST });
    const config = join(w.env['HOME'] ?? '', '.claude.json');
    writeFileSync(config, JSON.stringify({ numStartups: 3, projects: {} }), { mode: 0o600 });
    const tasks: Task[] = [];
    for (const title of ['First', 'Second', 'Third']) {
      tasks.push((await w.capJson<{ task: Task }>`task new ${title}`).task);
    }
    // All three at once, as the scheduler dispatches a batch.
    const runs = await Promise.all(
      tasks.map(async (t) => (await w.capJson<{ run: Run }>`run start ${t.id}`).run),
    );
    for (const r of runs) {
      const got = await w.capJson<{ outcome: string }>`wait --any ${r.id}:idle --timeout 30s`;
      expect(got.outcome).toBe('met');
    }
    expect(w.agentLog().filter((e) => e.t === 'trust_dialog')).toEqual([]);
    const projects = (JSON.parse(readFileSync(config, 'utf8')) as { projects: object }).projects;
    expect(Object.keys(projects)).toHaveLength(3);
    expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a run whose trust entry was lost is started again, not left at the dialog', async () => {
    const w = await world({ agents: { worker: 'trust-lost' }, env: TRUST });
    const config = join(w.env['HOME'] ?? '', '.claude.json');
    writeFileSync(config, JSON.stringify({ numStartups: 3, projects: {} }), { mode: 0o600 });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Lost trust'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    // Stopped at the dialog: if the dialog was never seen, this is where it shows (#179).
    const killed = await w.capJson<{ outcome: string }>`wait --any ${run.id}:killed --timeout 30s`;
    expect(killed.outcome).toBe('met');
    let fresh: Run | undefined;
    for (let i = 0; i < 100 && fresh === undefined; i++) {
      const runs = (await w.capJson<{ items: Run[] }>`run list --task-id ${task.id}`).items;
      fresh = runs.find((r) => r.id !== run.id);
      if (fresh === undefined) await new Promise((r) => setTimeout(r, 200));
    }
    if (fresh === undefined) throw new Error('no fresh run');
    const got = await w.capJson<{ outcome: string }>`wait --any ${fresh.id}:idle --timeout 30s`;
    expect(got.outcome).toBe('met');
    // The first start lost its entry and sat at the dialog (unanswered: it was stopped).
    expect(w.agentLog().filter((e) => e.t === 'trust_lost')).toHaveLength(1);
    expect(w.agentLog().filter((e) => e.t === 'trust_dialog')).toEqual([]);
    expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a run stopped at the trust dialog takes its stuck ask with it', async () => {
    const w = await world({ agents: { worker: 'idle' }, env: TRUST });
    const config = join(w.env['HOME'] ?? '', '.claude.json');
    // A file Captain will not write (projects is not an object): the agent stops at the dialog.
    writeFileSync(config, JSON.stringify({ projects: [] }), { mode: 0o600 });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Untrusted'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const stuck = await w.capJson<{ outcome: string }>`wait --any ${run.id}:stuck --timeout 30s`;
    expect(stuck.outcome).toBe('met');
    const open = async () =>
      (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.filter(
        (a) => a.runId === run.id,
      );
    expect((await open()).map((a) => a.kind)).toEqual(['stuck']);
    await w.capJson`run stop ${run.id} --force --yes`;
    await w.capJson`wait --any ${run.id}:killed,exited --timeout 30s`;
    expect(await open()).toEqual([]);
  });
});
