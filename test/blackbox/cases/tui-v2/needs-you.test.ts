// Needs you in the v2 mux (V2-RUST §4): the old `capi tui` T1 acceptance (tui/tui.test.ts) on the
// panels. `]` in the sidebar opens the first ask's tree in its window with the node selected; the
// task page's card answers it; the agent pane under the page shows that node's terminal.
// Only the Rust capi has the mux, so this runs with CAPTAIN_BLACKBOX_CLI=rust.
import type { Ask, Run, Task } from '@captain/protocol';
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

async function until<T>(fn: () => Promise<T | undefined> | T | undefined, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 200));
  }
}

async function openAsks(w: World): Promise<Ask[]> {
  return (await w.capJson<{ items: Ask[] }>`ask list --state open --route-to user`).items;
}

const PREFIX = '\x02';
const SIZE = { cols: 160, rows: 40 };

function tuiIn(w: World) {
  servers.push(`${w.home}/mux/sock`);
  return ptyCapi(w, ['tui'], SIZE);
}

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 Needs you',
  { timeout: 120_000 },
  () => {
    test('a click on a 🙋 row opens its tree on the card; the list counts kinds', async () => {
      // #263 (v2 dogfood): the rows could not be clicked or selected, `]` was the only way in.
      const w = await world({ agents: { worker: 'ask-permission' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'点等你'}`;
      const { task: child } = await w.capJson<{
        task: Task;
      }>`task new ${'要权限'} --parent ${root.id}`;
      await w.capJson<{ run: Run }>`run start ${child.id}`;
      await until(async () => (await openAsks(w))[0]);

      const tui = tuiIn(w);
      await tui.waitFor('🙋 等你 1 · 权限 1');
      const { x, y } = tui.at('· 要权限：');
      const at = `${String(x + 3)};${String(y + 1)}`;
      tui.write(`\x1b[<0;${at}M\x1b[<0;${at}m`);
      await tui.waitFor((s) => s.includes('等你 · 这棵树 1/1') && s.includes('y 允许'));
      tui.write(`${PREFIX}d`);
    });

    test('] opens the ask in its tree, y allows, n denies with a reason, the agent carries on', async () => {
      const w = await world({ agents: { worker: 'ask-permission' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'修登录重试'}`;
      const { task: child } = await w.capJson<{
        task: Task;
      }>`task new ${'复现 bug'} --parent ${root.id}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${child.id}`;
      const first = await until(async () => (await openAsks(w))[0]);

      const tui = tuiIn(w);
      await tui.waitFor('修登录重试');
      await tui.waitFor('🙋 等你 1');
      tui.write(']');
      // The card's hint line is drawn last: a screen read between its rows misses it.
      const page = await tui.waitFor(
        (s) => s.includes('等你 · 这棵树 1/1') && s.includes('y 允许'),
      );
      expect(page).toContain('touch approved.txt');
      expect(page).toContain('y 允许');
      // The page has the selected subtask; the agent pane under it shows that subtask's terminal.
      expect(page).toContain('复现 bug');

      // One y only asks (Luke 12/19): stray typing cannot allow a permission.
      tui.write('y');
      await tui.waitFor('再按一次 y 允许');
      expect(
        (await w.capJson<{ items: Ask[] }>`ask list --task-id ${child.id}`).items[0]?.state,
      ).toBe('open');
      tui.write('y');
      await tui.waitFor('允许：好了');
      const answered = await until(async () => {
        const items = (await w.capJson<{ items: Ask[] }>`ask list --task-id ${child.id}`).items;
        return items.find((a) => a.id === first.id && a.state === 'answered');
      });
      expect(answered.answer).toBe('allow');

      // The second request arrives; deny it with a reason typed under the card. While typing, y
      // and digits are letters, not approve or a tab switch.
      await tui.waitFor('Write: /etc/hosts');
      tui.write('n');
      await tui.waitFor('拒绝的理由');
      tui.write('不许碰 /etc');
      tui.write('\r');
      await tui.waitFor('拒绝：好了');

      // The agent's real terminal is in the pane next to the page.
      await tui.waitFor('Done asking for permissions.');

      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
      const after = await w.capJson<{ run: Run }>`run get ${run.id}`;
      expect(after.run.endedAt).toBeNull();
      const asks = await w.capJson<{ items: Ask[] }>`ask list --task-id ${child.id}`;
      expect(asks.items.map((a) => a.answer)).toEqual(['deny: 不许碰 /etc', 'allow']);
    });

    test('a permission Captain can no longer answer: y takes over the terminal with the dialog', async () => {
      const w = await world({
        agents: { worker: 'ask-permission' },
        env: { CAPTAIN_APPROVAL_WAIT_S: '1' },
      });
      const { task } = await w.capJson<{ task: Task }>`task new ${'清理构建'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      const first = await until(async () => (await openAsks(w))[0]);
      // The 1 s wait ends and the ask is filed again as "answer it in the terminal".
      await until(async () => (await openAsks(w)).find((a) => a.id !== first.id));

      const tui = tuiIn(w);
      await tui.waitFor('清理构建');
      tui.write(']');
      const page = await tui.waitFor('y 接管终端');
      expect(page).toContain('touch approved.txt');
      // Why and where to answer lead the card: collapsed, it used to cut exactly that off.
      expect(page).toContain('Answer it in');
      expect(page).not.toContain('y 允许');

      tui.write('y');
      const taken = await until(async () => {
        const r = (await w.capJson<{ run: Run }>`run get ${run.id}`).run;
        return r.takenOver ? r : undefined;
      });
      expect(taken.takenOver).toBe(true);
      // Nothing was decided in Captain: the dialog in the terminal is what answers.
      const asks = await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`;
      expect(asks.items.every((a) => a.state !== 'answered')).toBe(true);
      // The keyboard is in the agent pane now: the dialog is answered there. The agent asks again
      // (Write: /etc/hosts); keys typed after the daemon handed the run back take it again (#205).
      tui.write('1\r');
      await tui.waitFor((x) => x.includes('Write') && x.includes('Do you want to proceed?'));
      tui.write('1\r');
      await tui.waitFor('Done asking for permissions.');
      // Back to the page: leaving the terminal hands the run back.
      tui.write(`${PREFIX}\x1b[A`);
      const back = await until(async () => {
        const r = (await w.capJson<{ run: Run }>`run get ${run.id}`).run;
        return r.takenOver ? undefined : r;
      });
      expect(back.takenOver).toBe(false);
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });

    test('] steps to a second ask on the same node (#175); answering keeps the question', async () => {
      const w = await world();
      const { task } = await w.capJson<{ task: Task }>`task new ${'两个问题'}`;
      await w.capJson`ask create --body ${'第一个问题：用 A 吗？'} --task-id ${task.id}`;
      await w.capJson`ask create --body ${'第二个问题：用 B 吗？'} --task-id ${task.id}`;

      const tui = tuiIn(w);
      await tui.waitFor('🙋 等你 2');
      const card = (screen: string): string => screen.slice(screen.indexOf('等你 · 这棵树'));
      tui.write(']');
      const first = card(await tui.waitFor('等你 · 这棵树 1/2'));
      tui.write(']');
      const second = card(await tui.waitFor('等你 · 这棵树 2/2'));
      // Each card shows its own question, so both are reachable from the one node.
      const shown = [first, second].map((c) =>
        c.includes('第一个问题') ? 1 : c.includes('第二个问题') ? 2 : 0,
      );
      expect(shown.sort()).toEqual([1, 2]);
      // And round again to the first.
      tui.write(']');
      await tui.waitFor('等你 · 这棵树 1/2');
      // Answering keeps the question in view; the hint is a placeholder in the input line (#177).
      tui.write('a');
      const answering = card(await tui.waitFor('enter 发送 · esc 取消'));
      expect(answering).toMatch(/第[一二]个问题：用 [AB] 吗？/);
      expect(answering).toContain('>  enter 发送');
      tui.write('用 A');
      tui.write('\r');
      await tui.waitFor('回答：好了');
      const answered = await until(async () => {
        const items = (await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`).items;
        return items.find((a) => a.state === 'answered');
      });
      expect(answered.answer).toBe('用 A');
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });

    test('a voided verdict reads in Chinese, without ids or commands, and offers t (#303 #304)', async () => {
      const w = await world();
      const { task } = await w.capJson<{ task: Task }>`task new ${'作废的验收'}`;
      const short = task.id.slice(-8);
      // The daemon's own wording (verify/service.rs void): agents and `capi ask list` read it.
      const body = `The worktree of t_${short} changed while it was being verified (its HEAD or files differ from when the check started), so the verdict is void. The verifier or the worker changed it: look at \`git status\` and \`git log\` there, undo what should not be there, and verify again (\`capi task verify t_${short}\`).`;
      await w.capJson`ask create --body ${body} --task-id ${task.id}`;

      const tui = tuiIn(w);
      // The sidebar row is in the person's words too.
      const home = await tui.waitFor('验收作废');
      expect(home).not.toContain('The worktree of');
      tui.write(']');
      // The node's evidence says void, not a verdict that no longer counts; the card offers t.
      const page = await tui.waitFor(
        (s) =>
          s.includes('等你 · 这棵树') &&
          s.includes('t 重验') &&
          s.includes('验收作废（验收时工作区变了）'),
      );
      const card = page.slice(page.indexOf('等你 · 这棵树'));
      expect(card).not.toContain('capi task verify');
      expect(card).not.toContain(short);
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });

    test('an ask that belongs to no task is answered from the sidebar', async () => {
      // Audit 12/19: a broken source or a trial's budget asks with no task, and the sidebar only
      // said to answer it in Captain.
      const w = await world();
      await w.capJson`ask create --body ${'数据源 gh 连续失败，要停掉它吗？'}`;
      const tui = tuiIn(w);
      await tui.waitFor('数据源 gh 连续失败');
      tui.write('\x1b[B');
      tui.write('\r');
      await tui.waitFor('回答（不属于任何任务）');
      tui.write('停掉');
      await tui.waitFor('> 停掉');
      tui.write('\r');
      const answered = await until(async () => {
        const items = (await w.capJson<{ items: Ask[] }>`ask list`).items;
        return items.find((a) => a.state === 'answered');
      });
      expect(answered.answer).toBe('停掉');
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });

    test('i on a node sends the message to Captain with the task named', async () => {
      const w = await world({ agents: { captain: 'captain' } });
      await w.capJson<{ task: Task }>`task new ${'Wiki import'}`;
      const tui = tuiIn(w);
      await tui.waitFor('Wiki import');
      tui.write('\r');
      // The sidebar's own row reads the same: wait for the page's tree, which shows once loaded.
      await tui.waitFor((s) => /^ 树/m.test(s) && s.includes('▸ ⚪ Wiki import'));
      tui.write('i');
      tui.write('先导入 Confluence 吧');
      await tui.waitFor('先导入 Confluence 吧');
      tui.write('\r');
      // The line closes at once; the call's notice comes once Captain took the message in.
      await tui.waitFor((x) => !x.includes('发消息 · 关于'));
      const history = await until(async () => {
        const h = await w.capJson<{ items: { kind: string; body: string }[] }>`captain history`;
        return h.items.find((m) => m.kind === 'user_text' && m.body.includes('Confluence'))
          ? h.items
          : undefined;
      });
      const sent = history.find((m) => m.kind === 'user_text' && m.body.includes('Confluence'));
      expect(sent?.body).toContain('Wiki import');
      expect(sent?.body).toContain('先导入 Confluence 吧');
      await tui.waitFor('发给 captain：好了', 30_000);
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
