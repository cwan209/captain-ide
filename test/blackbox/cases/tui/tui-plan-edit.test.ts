// Editing a plan tree in place from `capi tui` (#163): o/E/s step model, effort and size; + adds a
// child; M…M re-parents; b…b adds and removes a dependency; d d deletes a draft subtree and archives
// an approved one; refusals (moving under itself, a deadlocking dependency) and a CAS conflict show
// in the TUI's words. Real pty, real daemon; runs with CAPTAIN_BLACKBOX_REAL=1.
import type { Task, TaskDep, TaskNode } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { type PtyCapi, ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

const CTRL_B = '\x02';

async function until<T>(fn: () => Promise<T | undefined>, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 200));
  }
}

const tree = (w: World, archived = false) =>
  w.capJson<{
    nodes: TaskNode[];
    deps: TaskDep[];
  }>`task tree --depth 8 --include-archived ${archived ? 'true' : 'false'}`;

const getTask = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;

/** Wait until the task matches, and return it. */
const taskWhere = (w: World, id: string, ok: (t: Task) => boolean) =>
  until(async () => {
    const t = await getTask(w, id);
    return ok(t) ? t : undefined;
  });

/** Select a node by clicking its title in the tree. */
async function select(tui: PtyCapi, title: string): Promise<void> {
  await tui.waitFor(title);
  const { x, y } = tui.at(title);
  const at = `${String(x + 1)};${String(y + 1)}`;
  tui.write(`\x1b[<0;${at}M\x1b[<0;${at}m`);
}

async function newTask(w: World, title: string, parent?: string): Promise<Task> {
  const r =
    parent === undefined
      ? await w.capJson<{ task: Task }>`task new ${title} --phase draft`
      : await w.capJson<{ task: Task }>`task new ${title} --parent ${parent}`;
  return r.task;
}

// The Rust capi has the v2 TUI instead: tui-v2/task-page.test.ts covers this there.
describe.skipIf(!realDaemonAvailable() || CLI_IMPL === 'rust')(
  'capi tui: editing the plan tree',
  { timeout: 150_000 },
  () => {
    test('fields, add child, move, dependencies, delete, refusals and a CAS conflict', async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const root = await newTask(w, '计划根');
      const a = await newTask(w, '甲任务', root.id);
      const b = await newTask(w, '乙任务', root.id);
      const b1 = await newTask(w, '乙一任务', b.id);
      expect(a.phase).toBe('draft');

      const tui = ptyCapi(w, ['tui'], { cols: 160, rows: 44 });
      await tui.waitFor('计划根');
      tui.write('\r');
      await tui.waitFor('草稿 · y×2 批准');

      // Size, twice in a row: the second press uses the version the first one wrote.
      await select(tui, '甲任务');
      tui.write('s');
      tui.write('s');
      await taskWhere(w, a.id, (t) => t.size === 'M');
      await tui.waitFor('大小 → M');
      tui.write('o');
      await taskWhere(w, a.id, (t) => t.model === 'haiku');
      tui.write('E');
      await taskWhere(w, a.id, (t) => t.effort === 'low');
      // The detail panel shows the plan-time fields.
      await tui.waitFor('haiku · low · 大小 M');

      // Add a child.
      tui.write('+');
      await tui.waitFor('下加子任务');
      tui.write('甲一任务\r');
      const a1 = await until(async () =>
        (await tree(w)).nodes.find((n) => n.title === '甲一任务' && n.parentId === a.id),
      );

      // Move 乙一 under 甲: M on it, M on the new parent.
      await select(tui, '乙一任务');
      tui.write('M');
      await tui.waitFor('选新的上级再按 M');
      await select(tui, '甲任务');
      tui.write('M');
      await taskWhere(w, b1.id, (t) => t.parentId === a.id);
      await tui.waitFor('已把「乙一任务」移到「甲任务」下面');

      // Moving a node under its own child is refused before it reaches the daemon.
      await select(tui, '甲任务');
      tui.write('M');
      await select(tui, '甲一任务');
      tui.write('M');
      await tui.waitFor('不能把「甲任务」移到它自己下面');
      tui.write('\x1b');
      await tui.waitFor('已取消标记');
      expect((await getTask(w, a.id)).parentId).toBe(root.id);

      // 甲 blocks 乙; the same again removes it.
      await select(tui, '甲任务');
      tui.write('b');
      await tui.waitFor('选要等它的任务再按 b');
      await select(tui, '乙任务');
      tui.write('b');
      await until(async () =>
        (await tree(w)).deps.some((x) => x.blockerId === a.id && x.blockedId === b.id)
          ? true
          : undefined,
      );
      await tui.waitFor('⇠ 等 甲任务');
      await select(tui, '甲任务');
      tui.write('b');
      await select(tui, '乙任务');
      tui.write('b');
      await until(async () => ((await tree(w)).deps.length === 0 ? true : undefined));

      // A parent can't wait on... its child waiting on it: the daemon refuses, the TUI says why.
      await select(tui, '甲任务');
      tui.write('b');
      await select(tui, '甲一任务');
      tui.write('b');
      await tui.waitFor('加不了：会卡死');
      expect((await tree(w)).deps).toHaveLength(0);
      // The mark stays for another target; Esc drops it.
      expect(tui.screen()).toContain('📌 甲任务');
      tui.write('\x1b');
      await tui.waitFor('已取消标记');

      // CAS: someone else changes 甲 while the TUI still shows the old version.
      await select(tui, '甲任务');
      const now = await getTask(w, a.id);
      tui.pause(true);
      await w.capJson`task set ${a.id} --size L --expect-version ${now.version}`;
      tui.write('s');
      tui.pause(false);
      await tui.waitFor('刚被别处改过，已刷新');
      expect((await getTask(w, a.id)).size).toBe('L');
      // After the reload the same key works from what is stored: L → default.
      tui.write('s');
      await taskWhere(w, a.id, (t) => t.size === null);

      // d d on a draft subtree deletes it for good; the first d only arms it.
      await select(tui, '甲任务');
      tui.write('d');
      await tui.waitFor('再按一次 d 删掉「甲任务」和下面 2 个子任务');
      expect((await tree(w)).nodes.some((n) => n.id === a.id)).toBe(true);
      tui.write('d');
      await until(async () => {
        const all = (await tree(w, true)).nodes.map((n) => n.id);
        return [a.id, a1.id, b1.id].every((id) => !all.includes(id)) ? true : undefined;
      });
      await tui.waitFor('已删掉「甲任务」');

      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });

    test('d d on an approved subtree archives it instead (restorable)', async () => {
      const w = await world({ agents: { captain: 'idle' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'已批准的根'}`;
      const { task: kid } = await w.capJson<{
        task: Task;
      }>`task new ${'已批准的子任务'} --parent ${root.id}`;
      expect(kid.phase).toBe('approved');
      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('已批准的根');
      tui.write('\r');
      // Home draws this tree too: wait for the task page, or the click lands on Home's copy.
      await tui.waitFor('home › ');
      await select(tui, '已批准的子任务');
      tui.write('d');
      await tui.waitFor('再按一次 d 归档「已批准的子任务」');
      tui.write('d');
      await taskWhere(w, kid.id, (t) => t.archivedAt !== null);
      await tui.waitFor('已归档「已批准的子任务」');
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
