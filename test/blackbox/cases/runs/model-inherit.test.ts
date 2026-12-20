// Desktop dogfood #604: the person picked haiku for a root and its subtasks ran on the default.
// A subtask runs on the nearest model and effort set on it or its ancestors.
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')('model inheritance', () => {
  test('a subtask runs on its tree’s model and effort unless it sets its own', async () => {
    const w = await world({ agents: { worker: 'idle' } });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new ${'Root'} --brief ${'b'} --model ${'haiku'} --effort ${'high'}`;
    const { task: kid } = await w.capJson<{
      task: Task;
    }>`task new ${'Kid'} --brief ${'b'} --parent ${root.id} --effort ${'low'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${kid.id}`;
    expect(run).toMatchObject({ model: 'haiku', effort: 'low' });
    await w.cap`run stop ${run.id} --yes`;
  });
});
