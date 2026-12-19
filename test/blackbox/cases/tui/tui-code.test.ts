// #107 at the black-box layer: the task page shows the selected node's changed files in Links
// (⚠ when two subtasks touched one, ⏳ for an unmerged subtask), a file's diff in an overlay, and
// batch / critical path on the tree, through `capi tui` in a real pty against a real daemon.
import type { CodeDiff, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

const CTRL_B = '\x02';

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const getTask = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;

// The Rust capi's v2 TUI: tui-v2/code.test.ts (files, diff, pending subtask); batches and
// evidence on the node are the task tab's (T1).
describe.skipIf(!realDaemonAvailable() || CLI_IMPL === 'rust')(
  'capi tui: code panels (#107)',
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

      await w.capJson`task log ${a.id} --kind evidence --text ${'store test passes'}`;
      await w.capJson`task log ${b.id} --kind evidence --text ${'readme renders'}`;
      const tui = ptyCapi(w, ['tui'], { cols: 180, rows: 40 });
      await tui.waitFor((x) => x.includes('▸ ') && x.includes('Cache'));
      // ^b 1, not enter: enter on Home also takes over the leader's terminal.
      tui.write(`${CTRL_B}1`);
      await tui.waitFor('home › ');
      // Batches: the list view of the tree shows them per node; Readme waits on Store.
      tui.write('v');
      await tui.waitFor('批次 1');
      await tui.waitFor('批次 2 · 关键');
      tui.write('v');
      // The root is selected: its whole branch, with the overlap marked and Readme pending.
      let s = await tui.waitFor('shared.txt');
      expect(s).toContain('改动');
      expect(s).toContain('⚠');
      expect(s).toContain('⏳ Readme');
      // Evidence comes from task history, loaded after the tree: wait for it, don't race it.
      await tui.waitFor((x) => x.includes('store test passes') && x.includes('readme renders'));

      // Into Links; the first row is a file: enter shows its diff.
      tui.write('\t');
      await tui.waitFor('enter 看 diff');
      tui.write('\r');
      s = await tui.waitFor('diff shared.txt');
      expect(s).toContain(`+${a.id}`);
      tui.write('q');
      await tui.waitFor((x) => !x.includes('任意键关闭'));

      // Down to the pending subtask: enter selects it, and the panel shows its own files.
      for (let i = 0; i < 2; i++) tui.write('j');
      await tui.waitFor('▸ ⏳ Readme');
      tui.write('\r');
      await tui.waitFor('已选中子任务');
      s = await tui.waitFor(
        (x) => x.includes('改动 2') && !x.includes('⏳') && !x.includes('store test passes'),
      );
      expect(s).toContain('shared.txt');
      // Evidence follows the node too: Readme's own, not Store's.
      expect(s).toContain('readme renders');
      expect(s).not.toContain('store test passes');

      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
