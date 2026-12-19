// plan.approve and task.brief (#99, §5.2, §12, §13) through `capi`.
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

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

  // §10.3: every state-changing command previews with --dry-run. TS refuses it for plan.*.
  test.skipIf(IMPL !== 'rust')(
    'plan approve --dry-run returns the would-be result and writes nothing',
    async () => {
      const w = await world();
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Ship it'} --phase draft`;
      const { task: kid } = await w.capJson<{
        task: Task;
      }>`task new Kid --parent ${root.id} --brief ${'Do it'} --acceptance ${'Done'}`;

      const preview = await w.capJson<{
        approved: string[];
        task: Task;
      }>`plan approve ${root.id} --expect-version 0 --dry-run`;
      expect(preview.approved.sort()).toEqual([root.id, kid.id].sort());
      expect(preview.task.phase).toBe('approved');

      const { task: after } = await w.capJson<{ task: Task }>`task get ${root.id}`;
      expect(after).toMatchObject({ phase: 'draft', version: 0 });
      const { task: kidAfter } = await w.capJson<{ task: Task }>`task get ${kid.id}`;
      expect(kidAfter.phase).toBe('draft');

      // A refused plan is refused the same way in the preview.
      const { task: bare } = await w.capJson<{ task: Task }>`task new Bare --parent ${root.id}`;
      const refused = await w.cap`plan approve ${root.id} --expect-version 0 --dry-run --json`;
      expect(refused.code).toBe(7);
      expect(refused.envelope).toMatchObject({ ok: false, error: { code: 'validation' } });
      const { problems } = (
        refused.envelope as { error: { data: { problems: { taskId: string }[] } } }
      ).error.data;
      expect(problems.map((p) => p.taskId)).toContain(bare.id);
    },
  );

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
