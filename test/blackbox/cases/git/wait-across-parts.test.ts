// Luke 12/25: a plan ran with one agent, because whole parts waited for the whole of another. A
// subtask may wait for one task of another part instead: it starts with that work while the other
// part goes on, and the tree still comes together.
import { execFileSync } from 'node:child_process';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('a wait across parts', { timeout: 180_000 }, () => {
  test('a page starts with the skeleton while the database is still to come', async () => {
    const w = await world({
      agents: { worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1', CAPTAIN_SCHEDULER: '1' },
    });
    const get = async (id: string) => (await w.capJson<{ task: Task }>`task get ${id}`).task;
    const { task: root } = await w.capJson<{ task: Task }>`task new Site --phase draft`;
    const sub = async (title: string, parent: Task) =>
      (
        await w.capJson<{
          task: Task;
        }>`task new ${title} --parent ${parent.id} --brief go --acceptance ok`
      ).task;
    const base = await sub('Base', root);
    const pages = await sub('Pages', root);
    const [skeleton, tables, account] = [
      await sub('Skeleton', base),
      await sub('Tables', base),
      await sub('Account', base),
    ];
    const [courses, videos] = [await sub('Courses', pages), await sub('Videos', pages)];
    await w.capJson`task block ${skeleton.id} ${tables.id}`;
    await w.capJson`task block ${tables.id} ${account.id}`;
    await w.capJson`task block ${skeleton.id} ${courses.id}`;
    await w.capJson`task block ${courses.id} ${videos.id}`;
    const version = (await get(root.id)).version;
    await w.capJson`plan approve ${root.id} --expect-version ${version}`;

    const end = Date.now() + 150_000;
    while ((await get(root.id)).intent !== 'done') {
      if (Date.now() > end) throw new Error('timed out waiting for the tree');
      await new Promise((r) => setTimeout(r, 250));
    }
    const found = async (t: Task) => {
      const { items } = await w.capJson<{ items: { text: string }[] }>`task history ${t.id}`;
      return items.map((i) => i.text).find((text) => text.includes('found:')) ?? '';
    };
    expect(await found(courses)).toContain(`${skeleton.id}.txt`);
    expect(await found(courses)).not.toContain(`${account.id}.txt`);
    const leaves = [skeleton, tables, account, courses, videos];
    const main = () =>
      execFileSync('git', ['-C', w.repo, 'ls-tree', '--name-only', 'main'], { encoding: 'utf8' });
    while (!leaves.every((t) => main().includes(`${t.id}.txt`))) {
      if (Date.now() > end) throw new Error(`timed out waiting for main: ${main()}`);
      await new Promise((r) => setTimeout(r, 250));
    }
  });
});
