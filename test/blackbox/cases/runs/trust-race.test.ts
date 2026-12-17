// #149: a claude already running writes back the ~/.claude.json it read at its start. That wiped
// the trust entry written for a worktree a moment later and left that run at the trust dialog.
// Captain now trusts its worktrees root once (Claude honours a trusted ancestor), puts it back
// before every start if it went missing, and a stopped run takes its stuck ask with it.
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
    const w = await world({ agents: { worker: 'clobber-config' }, env: TRUST });
    const config = join(w.env['HOME'] ?? '', '.claude.json');
    writeFileSync(config, JSON.stringify({ numStartups: 3, projects: {} }), { mode: 0o600 });
    const tasks: Task[] = [];
    for (const title of ['First', 'Second', 'Third']) {
      tasks.push((await w.capJson<{ task: Task }>`task new ${title}`).task);
    }
    const runs: Run[] = [];
    for (const t of tasks) runs.push((await w.capJson<{ run: Run }>`run start ${t.id}`).run);
    for (const r of runs) {
      const got = await w.capJson<{ outcome: string }>`wait --any ${r.id}:idle --timeout 30s`;
      expect(got.outcome).toBe('met');
    }
    expect(w.agentLog().filter((e) => e.t === 'trust_dialog')).toEqual([]);
    // One entry for the worktrees root, not one per worktree for a stale copy to lose.
    const projects = (JSON.parse(readFileSync(config, 'utf8')) as { projects: object }).projects;
    expect(Object.keys(projects)).toEqual([expect.stringMatching(/worktrees$/)]);
    expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('another claude writing back an old ~/.claude.json: the next start puts trust back', async () => {
    const w = await world({ agents: { worker: 'spend' }, env: TRUST });
    const config = join(w.env['HOME'] ?? '', '.claude.json');
    const old = JSON.stringify({ numStartups: 3, projects: {} });
    writeFileSync(config, old, { mode: 0o600 });
    const { task: a } = await w.capJson<{ task: Task }>`task new ${'First'}`;
    const { run: ra } = await w.capJson<{ run: Run }>`run start ${a.id}`;
    const first = await w.capJson<{ outcome: string }>`wait --any ${ra.id}:idle --timeout 30s`;
    expect(first.outcome).toBe('met');
    // The person's own claude, started before Captain trusted anything, saves its copy.
    writeFileSync(config, old);
    const { task: b } = await w.capJson<{ task: Task }>`task new ${'Second'}`;
    const { run: rb } = await w.capJson<{ run: Run }>`run start ${b.id}`;
    const got = await w.capJson<{ outcome: string }>`wait --any ${rb.id}:idle --timeout 30s`;
    expect(got.outcome).toBe('met');
    expect(w.agentLog().filter((e) => e.t === 'trust_dialog')).toEqual([]);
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
