// The code tab of the v2 task page (#107; the old tui/tui-code.test.ts on the panels): the selected
// node's changed files with ⚠ for a file two subtasks touched and ⏳ for a subtask not merged yet,
// a file's diff over the page, and an unmerged subtask opening its own files.
// Only the Rust capi has the mux, so this runs with CAPTAIN_BLACKBOX_CLI=rust.
import type { CodeDiff, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';
import { stopMuxServer } from '../../mux.ts';

const servers: string[] = [];

afterEach(async () => {
  for (const sock of servers.splice(0)) {
    try {
      stopMuxServer(sock);
    } catch {
      // already gone
    }
  }
  await closeAllWorlds();
});

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const getTask = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;

const PREFIX = '\x02';

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 task page code tab',
  { timeout: 120_000 },
  () => {
    test('tree → files of the node → a diff; an unmerged subtask opens its own files', async () => {
      const w = await world({
        agents: { worker: 'commit-shared', leader: 'idle' },
        env: { CAPTAIN_SCHEDULER: '1' },
      });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Cache'} --phase draft`;
      const mk = async (title: string) =>
        (
          await w.capJson<{
            task: Task;
          }>`task new ${title} --parent ${root.id} --brief ${'do it'} --acceptance ${'done'}`
        ).task;
      const a = await mk('Store');
      const b = await mk('Readme');
      await w.capJson`task block ${a.id} ${b.id}`;
      await w.capJson`plan approve ${root.id} --expect-version 0`;
      await until('a handed over', async () => (await getTask(w, a.id)).intent === 'verify');
      const ta = await getTask(w, a.id);
      await w.capJson`task set ${a.id} --intent done --expect-version ${ta.version}`;
      await until('b handed over and a merged', async () => {
        if ((await getTask(w, b.id)).intent !== 'verify') return false;
        return (await w.capJson<CodeDiff>`code diff ${a.id}`).view === 'merged';
      });

      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], { cols: 180, rows: 40 });
      await tui.waitFor('Cache');
      tui.write('\r');
      // The tab's number depends on which tabs exist; read it off the top bar.
      const bar = await tui.waitFor((x) => /\d 代码/.test(x));
      const tab = /(\d) 代码/.exec(bar)?.[1] ?? '2';
      tui.write(tab);
      // The root is selected: its whole branch, with the overlap marked and Readme pending.
      let s = await tui.waitFor((x) => x.includes('shared.txt') && x.includes('⏳ Readme'));
      expect(s).toContain('改动');
      expect(s).toContain('⚠');
      expect(s).toContain('⏳ Readme');

      tui.write('\r');
      // The overlay opens before the diff arrives: wait for its lines, not only its title.
      s = await tui.waitFor((x) => x.includes('diff shared.txt') && x.includes(`+${a.id}`));
      expect(s).toContain(`+${a.id}`);
      tui.write('q');
      await tui.waitFor((x) => !x.includes('diff shared.txt'));

      // Down to the pending subtask: enter selects it, and the tab shows its own files.
      for (let i = 0; i < 8 && !tui.screen().includes('▸ ⏳ Readme'); i++) {
        tui.write('j');
        await new Promise((r) => setTimeout(r, 150));
      }
      await tui.waitFor('▸ ⏳ Readme');
      tui.write('\r');
      await tui.waitFor('已选中子任务：Readme');
      s = await tui.waitFor((x) => /改动 \d+ · Readme/.test(x) && !x.includes('⏳ Readme'));
      expect(s).toContain('shared.txt');

      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
