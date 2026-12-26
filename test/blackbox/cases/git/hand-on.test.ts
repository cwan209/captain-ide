// Three real plans had one or two workers at once (12/26): what others needed was committed, and
// they waited until its worker had tested everything. The commit lets them start, or before that
// `capi task hand-on`.
import { execFileSync } from 'node:child_process';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { branchOf, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { node, until } from '../m3/live-tree.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('work handed on early', { timeout: 120_000 }, () => {
  test.each(['Engine', 'Engine by hand'])(
    'the next task starts on what "%s" committed while that goes on, and all of it arrives',
    async (first) => {
      const w = await world({
        agents: { worker: 'hands-on', verifier: 'verify-pass' },
        env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_SCHEDULER: '1', CAPTAIN_HAND_ON: '1' },
      });
      const make = async (title: string, parent?: string) =>
        (
          await (parent === undefined
            ? w.capJson<{ task: Task }>`task new ${title} --brief hi --acceptance ok`
            : w.capJson<{
                task: Task;
              }>`task new ${title} --parent ${parent} --brief hi --acceptance ok`)
        ).task;
      const root = await make('Site');
      const engine = await make(first, root.id);
      const page = await make('Page', root.id);
      await w.capJson`task block ${engine.id} ${page.id}`;
      const { version } = await node(w, root.id);
      await w.capJson`plan approve ${root.id} --expect-version ${version} --yes`;

      const notes = async (id: string) =>
        (await w.capJson<{ items: { text: string }[] }>`task history ${id}`).items.map(
          (i) => i.text,
        );
      const pageSays = async (what: string) =>
        (await notes(page.id)).find((t) => t.includes(what)) ?? '';
      await until('the page to begin', async () => (await pageSays('the first is')) !== '');
      expect(await pageSays('starts with')).toContain('engine.txt');
      expect(await pageSays('starts with')).not.toContain('tests.txt');
      expect(await pageSays('the first is')).not.toContain('done');
      // Nobody waits for the page, so it is handed over once the rest of the first is there: a
      // closing task checked half of the whole, and the whole was checked once more (12/26).
      await until('the page to be told so', async () => (await pageSays('refused: ')) !== '');
      expect(await pageSays('refused: ')).toContain(first);
      expect((await node(w, page.id)).intent).toBe('todo');
      await w.capJson`task log ${engine.id} --kind note --text ${'the next has begun'}`;

      await until('the whole to be done', async () => (await node(w, root.id)).intent === 'done');
      const files = execFileSync('git', ['-C', w.repo, 'ls-tree', '--name-only', branchOf(root)], {
        encoding: 'utf8',
      });
      for (const f of ['engine.txt', 'tests.txt', 'page.txt']) expect(files).toContain(f);
      expect((await w.capJson<{ items: unknown[] }>`ask list --state open`).items).toEqual([]);
    },
  );
});
