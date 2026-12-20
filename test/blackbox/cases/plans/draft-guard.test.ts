// Desktop acceptance 12/20 (line H): a leader whose plan.approve was refused made an `approved`
// subtask under a draft task instead, and it ran and committed: a plan ran before the person
// approved it. A subtask under a draft is part of that draft's plan, so `approved` is refused there.
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')('subtasks of a draft', () => {
  test('an approved subtask under a draft is refused; one without a phase joins the draft', async () => {
    const w = await world();
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Plan root'} --phase draft`;

    const refused = await w.cap`task new ${'Sneaky'} --parent ${root.id} --phase approved --json`;
    expect(refused.envelope?.ok).toBe(false);
    expect(JSON.stringify(refused.envelope)).toContain('is a draft');
    const { nodes } = await w.capJson<{ nodes: Task[] }>`task tree`;
    expect(nodes.map((t) => t.title)).not.toContain('Sneaky');

    const { task: kid } = await w.capJson<{ task: Task }>`task new ${'Step'} --parent ${root.id}`;
    expect(kid.phase).toBe('draft');
  });
});
