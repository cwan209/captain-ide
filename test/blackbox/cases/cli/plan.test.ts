// plan.approve and task.brief (#99, §5.2, §12, §13) through `capi`.
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

interface Task {
  id: string;
  version: number;
  phase: string;
}

describe.skipIf(!realDaemonAvailable())('plan approve and task brief', () => {
  test('a draft plan is refused until every leaf is ready, then approved in one step', async () => {
    const w = await world();
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Ship login'} --phase draft`;
    const { task: api } = await w.capJson<{
      task: Task;
    }>`task new API --parent ${root.id} --brief ${'Add /login'} --acceptance ${'200 on good creds'}`;
    const { task: page } = await w.capJson<{
      task: Task;
    }>`task new Page --parent ${root.id} --brief ${'Build the form'}`;
    await w.capJson`task block ${api.id} ${page.id}`;

    const refused = await w.cap`plan approve ${root.id} --expect-version 0 --json`;
    expect(refused.code).toBe(7);
    expect(refused.envelope).toMatchObject({
      ok: false,
      error: {
        code: 'validation',
        data: { problems: [{ taskId: page.id, problem: 'no_acceptance' }] },
      },
    });

    await w.capJson`task set ${page.id} --acceptance ${'Form logs in'} --expect-version ${page.version}`;
    const { approved, task } = await w.capJson<{
      approved: string[];
      task: Task;
    }>`plan approve ${root.id} --expect-version 0`;
    expect(approved.sort()).toEqual([root.id, api.id, page.id].sort());
    expect(task.phase).toBe('approved');

    const { brief } = await w.capJson<{ brief: string }>`task brief ${page.id}`;
    expect(brief).toContain('# Page');
    expect(brief).toContain('Form logs in');
    expect(brief).toContain('Part of: Ship login › Page');
    expect(brief).toContain(`- API (${api.id}`);
  });

  test('a dependency that deadlocks with the tree is refused', async () => {
    const w = await world();
    const { task: p } = await w.capJson<{ task: Task }>`task new P`;
    const { task: kid } = await w.capJson<{ task: Task }>`task new Kid --parent ${p.id}`;
    const { task: x } = await w.capJson<{ task: Task }>`task new X`;
    await w.capJson`task block ${p.id} ${x.id}`;
    const r = await w.cap`task block ${x.id} ${kid.id} --json`;
    expect(r.code).toBe(7);
    // p finishes after kid, kid would wait for x, x waits for p to finish: kid and x never start.
    expect(r.envelope).toMatchObject({ ok: false, error: { code: 'validation' } });
    const data = (r.envelope as { error: { data: { deadlocked: string[] } } }).error.data;
    expect(data.deadlocked.sort()).toEqual([kid.id, x.id].sort());
  });
});
