// A plan nobody approved is not started by an agent or an outside client; Captain can still start
// the leader that writes it (12/22).
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { asCaptain, closeAllWorlds, IMPL, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(IMPL === 'ts' || !realDaemonAvailable())('starting a draft task', () => {
  test('Captain starts its leader, not its work; the person starts either', async () => {
    const w = await world({ agents: { captain: 'captain-exec', worker: 'idle', leader: 'idle' } });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Cache layer'} --phase draft --brief ${'b'} --acceptance ${'a'}`;
    const roles = async () =>
      (await w.capJson<{ items: Run[] }>`run list --task-id ${task.id}`).items.map((r) => r.role);

    await asCaptain(w, `capi run start ${task.id} --json || true`);
    expect(await roles()).toEqual([]);
    await asCaptain(w, `capi run start ${task.id} --role leader --json`);
    expect(await roles()).toEqual(['leader']);

    await w.capJson`run start ${task.id}`;
    expect((await roles()).sort()).toEqual(['leader', 'worker']);
  });
});
