// M5 #41 line C: the trial tab of the task page (TECH_DESIGN §21.3). Eval from the task menu shows
// the estimate before anything runs, a trial over today's allowance is refused in the TUI, the
// variants come side by side when they end, and ★ pick takes a reason.
// The Rust daemon runs trials; the mux is Rust-only too.
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import {
  CLI_IMPL,
  closeAllWorlds,
  IMPL,
  realDaemonAvailable,
  world,
  type World,
} from '../../harness.ts';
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

const PREFIX = '\x02';

function config(w: World, daily: number): void {
  writeFileSync(
    join(w.home, 'config.json'),
    JSON.stringify({
      trials: {
        defaultPreset: 'cheap',
        presets: {
          cheap: { variants: ['sonnet:medium', 'haiku:high'], verifier: 'sonnet', budgetUsd: 2 },
        },
        dailyBudgetUsd: daily,
        agentMaxBudgetUsd: 5,
      },
    }),
  );
}

async function leaf(w: World, title: string): Promise<Task> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${title} --brief ${'write work.txt'} --acceptance ${'work.txt exists'}`;
  return task;
}

/** Opens the task's window and its trial tab; returns the pty. */
async function trialTab(w: World, title: string) {
  servers.push(`${w.home}/mux/sock`);
  const tui = ptyCapi(w, ['tui'], { cols: 200, rows: 50 });
  await tui.waitFor(title);
  tui.write('\r');
  const bar = await tui.waitFor((x) => /\d 试验/.test(x));
  return { tui, tab: /(\d) 试验/.exec(bar)?.[1] ?? '4' };
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust' || CLI_IMPL !== 'rust')(
  'trial tab in the task page',
  { timeout: 180_000 },
  () => {
    test('Eval: estimate first, variants side by side, ★ pick with a reason', async () => {
      const w = await world({ agents: { worker: 'trial-work', verifier: 'verify-pass' } });
      config(w, 30);
      const task = await leaf(w, 'Greeting');
      const { tui } = await trialTab(w, 'Greeting');

      // From the task menu: Eval opens the trial tab's chooser, default preset first.
      await tui.waitFor((x) => x.includes('▸') && /^ 树/m.test(x));
      await new Promise((r) => setTimeout(r, 300));
      tui.write('m');
      await tui.waitFor('Eval（模型试验）…', 5_000).catch(() => {
        throw new Error(`no menu:\n${tui.screen()}`);
      });
      // The menu's cursor starts on its first item: walk down to Eval.
      const rows = tui.screen().split('\n');
      const first = rows.findIndex((l) => l.includes('启动 run'));
      const evalRow = rows.findIndex((l) => l.includes('Eval（模型试验）…'));
      for (let i = first; i < evalRow; i++) tui.write('j');
      tui.write('\r');
      let s = await tui.waitFor('cheap（默认）');
      expect(s).toContain('sonnet:medium haiku:high');
      expect(s).toContain('自定义…');
      tui.write('\r');

      // The estimate (a dry run) comes before anything starts.
      s = await tui.waitFor((x) => x.includes('发起试验') && x.includes('⏎ 开始'));
      expect(s).toContain('预设 cheap');
      expect(s).toContain('预算  $2.00');
      expect(s).toContain('没有历史数据');
      expect(
        (await w.capJson<{ items: unknown[] }>`trial list --task-id ${task.id}`).items,
      ).toHaveLength(0);
      tui.write('\r');
      await tui.waitFor('开始了');
      // Agents wait on a trial the same way (§21.3): `capi wait --any tr_x:done`.
      const started = await w.capJson<{ items: { id: string }[] }>`trial list --task-id ${task.id}`;
      const trialId = started.items[0]?.id ?? '';
      expect(trialId).toMatch(/^tr_/);
      await w.capJson`wait --any ${`${trialId}:done`} --timeout 90s`;

      // Both variants end, are verified, and show side by side.
      s = await tui.waitFor((x) => x.includes('跑完了，待选'), 120_000);
      expect(s).toContain('sonnet:medium');
      expect(s).toContain('haiku:high');
      expect(s).toMatch(/通过/);
      expect(s).toContain('验收全过里最便宜的');

      // The agent pane under the page follows the cursor variant's run (M5 acceptance).
      await tui.waitFor((x) => x.includes('回放（只读） · sonnet'), 20_000);
      tui.write('j');
      s = await tui.waitFor((x) => x.includes('回放（只读） · haiku'), 20_000);
      expect(s).not.toContain('{"type"');
      tui.write('k');
      await tui.waitFor((x) => x.includes('回放（只读） · sonnet'), 20_000);

      // ⏎ shows the cursor variant's diff against the base.
      tui.write('\r');
      s = await tui.waitFor('diff #1');
      expect(s).toContain('work.txt');
      tui.write('q');
      await tui.waitFor((x) => !x.includes('diff #1'));

      // ★ pick takes a reason; the tab then says which and why.
      tui.write('*');
      await tui.waitFor('的理由');
      tui.write('\x15');
      tui.write('cheapest that passed');
      tui.write('\r');
      s = await tui.waitFor('★ 选了 #1：cheapest that passed');
      expect(s).toContain('已选');
      const { items } = await w.capJson<{
        items: { id: string; state: string }[];
      }>`trial list --task-id ${task.id}`;
      expect(items.map((t) => t.state)).toEqual(['picked']);
      // The picked variant's work is on the task's branch now, and the detail says so.
      s = await tui.waitFor('（已选，原 captain/');
      expect(s).toContain(`分支  captain/${task.id}（已选，原 captain/${task.id}-try-1）`);
      // The agent pane under the page replays the last (headless) run as text, never raw JSON.
      s = await tui.waitFor((x) => x.includes('回放（只读）') && x.includes('── 开始'), 20_000);
      expect(s).not.toContain('{"type"');

      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });

    test('over today’s allowance is refused in the TUI before anything runs', async () => {
      const w = await world({ agents: { worker: 'trial-work', verifier: 'verify-pass' } });
      config(w, 1);
      const solo = await leaf(w, 'Footer');
      const { tui, tab } = await trialTab(w, 'Footer');
      tui.write(tab);
      let s = await tui.waitFor('还没跑过试验');
      expect(s).toContain('e 用「cheap」跑');
      tui.write('e');
      s = await tui.waitFor('不跑');
      expect(s).toContain('只剩 $1.00，这次要 $2.00');
      expect(s).not.toContain('⏎ 开始');
      // ⏎ does nothing on a refused card.
      tui.write('\r');
      await new Promise((r) => setTimeout(r, 1000));
      expect(
        (await w.capJson<{ items: unknown[] }>`trial list --task-id ${solo.id}`).items,
      ).toHaveLength(0);
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });

    test('a worker that ended shows at once, its verdict as 验收中… until the verifier is done', async () => {
      const w = await world({ agents: { worker: 'trial-work', verifier: 'verify-slow' } });
      config(w, 30);
      const task = await leaf(w, 'Banner');
      const { tui, tab } = await trialTab(w, 'Banner');
      tui.write(tab);
      await tui.waitFor('还没跑过试验');
      await w.capJson`trial start ${task.id} --variants ${'haiku'} --budget ${'1'}`;
      // The worker ends in a moment; the slow verifier then takes a few seconds.
      let s = await tui.waitFor((x) => x.includes('验收中…'), 30_000);
      expect(s).toMatch(/跑完\s+验收中…/);
      s = await tui.waitFor((x) => x.includes('通过'), 60_000);
      expect(s).not.toContain('验收中…');
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });

    test('a task with children lists its leaves; ⏎ opens one, its trials there', async () => {
      const w = await world({ agents: { worker: 'trial-work', verifier: 'verify-pass' } });
      config(w, 30);
      const { task: parent } = await w.capJson<{ task: Task }>`task new ${'Site'}`;
      await w.capJson`task new ${'Header'} --parent ${parent.id} --brief ${'b'} --acceptance ${'a'}`;
      const { tui, tab } = await trialTab(w, 'Site');
      tui.write(tab);
      await tui.waitFor((s) => s.includes('选一个') && s.includes('▸ ⚪ Header'));
      tui.write('\r');
      await tui.waitFor((s) => s.includes('试验 · Header') && s.includes('还没跑过试验'));
      tui.write(`${PREFIX}d`);
      expect(await tui.exited).toBe(0);
    });
  },
);
