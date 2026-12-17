// #23 / §10.4: an agent's token never reaches user-only methods, a forged token is an error (not
// a fallback to another identity), and the per-agent task limit holds.
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('guardrails: what an agent token may do', () => {
  test('delete and archive refused, forged token refused, the 9th task refused', async () => {
    const w = await world({ agents: { worker: 'overreach' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Contained'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:idle --timeout 60s`;
    const screen = (await w.cap`run screen ${run.id} --lines 200`).stdout;
    const code = (name: string) => new RegExp(`${name}=(\\d+)`).exec(screen)?.[1];

    expect(code('delete')).toBe('5');
    expect(code('archive')).toBe('5');
    // DB backups are the person's: a burst from an agent would prune every older copy (§5.7).
    expect(code('dbbackup')).toBe('5');
    expect(code('forged')).not.toBe('0');
    for (let i = 0; i < 8; i++) expect(code(`child${i}`), `child ${i}`).toBe('0');
    expect(code('child8')).toBe('5');

    // The task and its eight children still exist.
    const tree = await w.capJson<{ nodes: Task[] }>`task tree ${task.id} --include-archived`;
    expect(tree.nodes).toHaveLength(9);
    expect(tree.nodes.every((n) => n.archivedAt === null)).toBe(true);
    await w.cap`run stop ${run.id} --yes`;
  });
});
