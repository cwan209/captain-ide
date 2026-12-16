// Luke 12/16: Captain judges the work. Complex: a draft tree that runs only after the person
// approves it. Simple: one approved top-level task, started at once.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

interface Node {
  id: string;
  title: string;
  phase: string;
}

async function until(what: string, fn: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const nodes = async (w: World) => (await w.capJson<{ nodes: Node[] }>`task tree --depth 5`).nodes;
const workers = async (w: World) =>
  (await w.capJson<{ items: Run[] }>`run list`).items.filter((r) => r.role !== 'captain');

describe.skipIf(!realDaemonAvailable())('captain plans', { timeout: 90_000 }, () => {
  test('a tree Captain builds stays a draft and runs only after approval', async () => {
    const w = await world({
      agents: { captain: 'captain-plans', worker: 'idle', leader: 'idle' },
      env: { CAPTAIN_SCHEDULER: '1', CAPTAIN_SCHEDULER_SETTLE_MS: '200' },
    });
    await w.capJson`captain send ${'make a test tree'}`;
    await until('the tree to exist', async () => (await nodes(w)).length === 5);

    const tree = await nodes(w);
    expect(tree.map((n) => n.phase)).toEqual(['draft', 'draft', 'draft', 'draft', 'draft']);
    // Give the scheduler time to (wrongly) dispatch.
    await new Promise((r) => setTimeout(r, 2_000));
    expect(await workers(w)).toEqual([]);

    const root = tree.find((n) => n.title === 'Test tree');
    expect(root).toBeDefined();
    const { task } = await w.capJson<{ task: Task }>`task get ${root?.id ?? ''}`;
    await w.capJson`plan approve ${task.id} --expect-version ${task.version}`;
    expect((await nodes(w)).every((n) => n.phase === 'approved')).toBe(true);
    await until('work to start after approval', async () => (await workers(w)).length > 0);

    // A task the person makes is still a card they can run.
    const { task: mine } = await w.capJson<{ task: Task }>`task new ${'Mine'}`;
    expect(mine.phase).toBe('approved');
    const report = await checkInvariants(w);
    expect(report.violations).toEqual([]);
  });

  test('simple work: one approved task that Captain starts itself', async () => {
    const w = await world({ agents: { captain: 'captain-simple', worker: 'idle' } });
    await w.capJson`captain send ${'raise a test PR'}`;
    await until('the worker to start', async () => (await workers(w)).length === 1);
    const tree = await nodes(w);
    expect(tree.map((n) => [n.title, n.phase])).toEqual([['Raise a test PR', 'approved']]);
    expect((await workers(w))[0]?.role).toBe('worker');

    // The sizing rules are a skill file in Captain's home, which Captain is pointed at; Captain
    // cannot commit or change PRs itself.
    const skill = join(w.home, 'skills', 'task-sizing', 'SKILL.md');
    expect(readFileSync(skill, 'utf8')).toContain('name: task-sizing');
    const { run: cap } = await w.capJson<{ run: Run | null }>`captain status`;
    const captain = w.agentLog().find((e) => e.t === 'start' && e['runId'] === cap?.id);
    const args = (captain?.['args'] ?? []) as string[];
    expect(args[args.indexOf('--append-system-prompt') + 1]).toContain(skill);
    const denyAt = args.indexOf('--disallowedTools');
    for (const rule of ['Bash(git commit*)', 'Bash(git push*)', 'Bash(gh pr create*)']) {
      expect(args.indexOf(rule)).toBeGreaterThan(denyAt);
    }
    const report = await checkInvariants(w);
    expect(report.violations).toEqual([]);
  });
});
