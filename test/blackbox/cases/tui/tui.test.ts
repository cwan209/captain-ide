// TUI T1 acceptance at the black-box layer (docs/proposals/TUI.md §9): `capi tui` in a real pty
// against a real daemon and fake agents. The real-Claude run on the Mac mini is the smoke test.
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

async function openAsks(w: World): Promise<Ask[]> {
  return (await w.capJson<{ items: Ask[] }>`ask list --state open --route-to user`).items;
}

async function until<T>(fn: () => Promise<T | undefined> | T | undefined, ms = 30_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 200));
  }
}

const CTRL_B = '\x02';

// The Rust capi's v2 TUI has its own cases: tui-v2/needs-you.test.ts and tui-v2/takeover.test.ts.
describe.skipIf(!realDaemonAvailable() || CLI_IMPL === 'rust')(
  'capi tui',
  { timeout: 120_000 },
  () => {
    test('Home → Needs you → allow in the task page → the agent carries on; ^b d leaves it running', async () => {
      const w = await world({ agents: { worker: 'ask-permission' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'修登录重试'}`;
      const { task: child } = await w.capJson<{
        task: Task;
      }>`task new ${'复现 bug'} --parent ${root.id}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${child.id}`;
      const first = await until(async () => (await openAsks(w))[0]);

      const tui = ptyCapi(w, ['tui']);
      const home = await tui.waitFor('修登录重试');
      expect(home).toContain('修登录重试');
      expect(home).toContain('🙋 等你 (1)');
      // The tree draws the child under its parent, in boxes.
      await tui.waitFor('复现 bug');

      tui.write(']');
      const page = await tui.waitFor('needs you · 这棵树 1/1');
      expect(page).toContain('home › ');
      expect(page).toContain('touch approved.txt');
      expect(page).toContain('y 允许');

      tui.write('y');
      await tui.waitFor('已允许');
      const answered = await until(async () => {
        const items = (await w.capJson<{ items: Ask[] }>`ask list --task-id ${child.id}`).items;
        return items.find((a) => a.id === first.id && a.state === 'answered');
      });
      expect(answered.answer).toBe('allow');

      // The second request arrives; deny it with a reason typed under the card.
      await tui.waitFor('Write: /etc/hosts');
      tui.write('n');
      tui.write('不许碰 /etc');
      tui.write('\r');
      await tui.waitFor('已拒绝');

      // The agent's real terminal is in the middle pane.
      await tui.waitFor('Done asking for permissions.');

      tui.write(`${CTRL_B}d`);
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

      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('清理构建');
      tui.write(']');
      const page = await tui.waitFor('y 接管终端');
      expect(page).toContain('touch approved.txt');
      // Why and where to answer lead the card: collapsed, it used to cut exactly that off.
      expect(page).toContain('Answer it in');
      expect(page).not.toContain('y 允许');

      tui.write('y');
      await tui.waitFor('已接管终端');
      const taken = await until(async () => {
        const r = (await w.capJson<{ run: Run }>`run get ${run.id}`).run;
        return r.takenOver ? r : undefined;
      });
      expect(taken.takenOver).toBe(true);
      // Nothing was decided in Captain: the dialog in the terminal is what answers.
      const asks = await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`;
      expect(asks.items.every((a) => a.state !== 'answered')).toBe(true);
      // Answering the dialog in the terminal hands the run back on its own (web, Mac mini 12/17).
      tui.write('1\r');
      const back = await until(async () => {
        const r = (await w.capJson<{ run: Run }>`run get ${run.id}`).run;
        return r.takenOver ? undefined : r;
      }, 30_000);
      expect(back.takenOver).toBe(false);
      // And the TUI leaves the terminal with it: keys go to the tree again, not to nobody (#205).
      const after = await tui.waitFor('终端已交还');
      expect(after).not.toContain('键都给 agent');
      tui.write(`${CTRL_B}d`);
      await tui.exited;
    });

    test('] steps to a second ask on the same node (#175)', async () => {
      const w = await world();
      const { task } = await w.capJson<{ task: Task }>`task new ${'两个问题'}`;
      await w.capJson`ask create --body ${'第一个问题：用 A 吗？'} --task-id ${task.id}`;
      await w.capJson`ask create --body ${'第二个问题：用 B 吗？'} --task-id ${task.id}`;

      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('🙋 等你 (2)');
      const card = (screen: string): string => screen.slice(screen.indexOf('needs you · 这棵树'));
      tui.write(']');
      const first = card(await tui.waitFor('needs you · 这棵树 1/2'));
      tui.write(']');
      const second = card(await tui.waitFor('needs you · 这棵树 2/2'));
      // Each card shows its own question, so both are reachable from the one node.
      const shown = [first, second].map((c) =>
        c.includes('第一个问题') ? 1 : c.includes('第二个问题') ? 2 : 0,
      );
      expect(shown.sort()).toEqual([1, 2]);
      // And round again to the first.
      tui.write(']');
      await tui.waitFor('needs you · 这棵树 1/2');
      // Answering keeps the question in view; the hint is a placeholder in the input line (#177).
      tui.write('a');
      const answering = card(await tui.waitFor('enter 发送 · esc 取消'));
      expect(answering).toMatch(/第[一二]个问题：用 [AB] 吗？/);
      expect(answering).toContain('> enter 发送');
      tui.write('\x1b');
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });

    test('enter takes the terminal over, typing reaches the agent, ^b o hands it back', async () => {
      const w = await world({ agents: { worker: 'answer' } });
      const { task } = await w.capJson<{ task: Task }>`task new ${'Echo task'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      await w.capJson`wait --any ${run.id}:idle --timeout 30s`;

      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('Echo task');
      tui.write('\r');
      await tui.waitFor('enter 接管终端');
      tui.write('\r');
      await tui.waitFor('^b o 交还');
      // Keys reach a pty only while the run is taken over (§6.2).
      await until(async () =>
        (await w.capJson<{ run: Run }>`run get ${run.id}`).run.takenOver ? true : undefined,
      );
      tui.write('hello from the tui\r');
      const inputs = await until(() => {
        const got = w
          .agentLog()
          .filter((e) => e.t === 'input' && String(e['text']).includes('hello from the tui'));
        return got.length > 0 ? got : undefined;
      });
      expect(inputs.length).toBeGreaterThan(0);
      // The agent's answer to it shows in the pane (the fake agent does not echo what it reads).
      await tui.waitFor((s) => /^│.*│ok\b/m.test(s) || s.includes('│ok'));
      tui.write(`${CTRL_B}o`);
      await tui.waitFor('enter 接管终端');
      await until(async () =>
        (await w.capJson<{ run: Run }>`run get ${run.id}`).run.takenOver ? undefined : true,
      );
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });

    test('i on a tree node sends the message to Captain with the task named', async () => {
      const w = await world({ agents: { captain: 'captain' } });
      await w.capJson<{ task: Task }>`task new ${'Wiki import'}`;
      const tui = ptyCapi(w, ['tui']);
      await tui.waitFor('Wiki import');
      tui.write('i');
      tui.write('先导入 Confluence 吧');
      await tui.waitFor('先导入 Confluence 吧');
      tui.write('\r');
      await tui.waitFor('已发给 captain');
      const history = await until(async () => {
        const h = await w.capJson<{ items: { kind: string; body: string }[] }>`captain history`;
        return h.items.find((m) => m.kind === 'user_text') ? h.items : undefined;
      });
      const sent = history.find((m) => m.kind === 'user_text')?.body ?? '';
      expect(sent).toContain('Wiki import');
      expect(sent).toContain('先导入 Confluence 吧');
      tui.write(`${CTRL_B}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
