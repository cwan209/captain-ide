// A stale edit on the v2 task page (the CAS part of the old tui-plan-edit case, PR #189): someone
// else changes a node while the page still shows the old version. The page says so, reloads, and
// the same key then works from what is stored. The page is held still with SIGSTOP so the change
// cannot reach it before the key does.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { stopMuxServer } from '../../mux.ts';
import { type PtyCapi, ptyCapi } from '../../pty.ts';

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

const SIZE = { cols: 200, rows: 50 };

function click(tui: PtyCapi, text: string): void {
  const at = tui.at(text);
  const pos = `${String(at.x + 1)};${String(at.y + 1)}`;
  tui.write(`\x1b[<0;${pos}M\x1b[<0;${pos}m`);
}

const getTask = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;

/** The `capi panel task` process in this world's mux: a child of its server, found by pid. */
function taskPanelPid(w: World): number {
  const server = readFileSync(join(w.home, 'mux', 'server.pid'), 'utf8').trim();
  const out = execFileSync('ps', ['-A', '-o', 'pid=,ppid=,args='], { encoding: 'utf8' });
  for (const line of out.split('\n')) {
    const m = /^\s*(\d+)\s+(\d+)\s+(.*)$/.exec(line);
    if (m?.[2] === server && m[3]?.includes(' panel task ')) return Number(m[1]);
  }
  throw new Error(`no task panel under mux server ${server}`);
}

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'v2 task page: a stale edit',
  { timeout: 90_000 },
  () => {
    test('a node changed elsewhere: the key says so and reloads, the next press works', async () => {
      const w = await world({ agents: { captain: 'idle' } });
      servers.push(`${w.home}/mux/sock`);
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'计划根'} --phase draft`;
      const { task: a } = await w.capJson<{
        task: Task;
      }>`task new ${'甲任务'} --parent ${root.id}`;

      const tui = ptyCapi(w, ['tui'], SIZE);
      await tui.waitFor('计划根');
      await tui.waitFor('m 操作');
      click(tui, '计划根');
      await new Promise((r) => setTimeout(r, 300));
      tui.write('\r');
      await tui.waitFor('1 任务');
      await tui.waitFor('甲任务');
      click(tui, '甲任务');
      await tui.waitFor((s) =>
        (s.split('\n').find((l) => l.includes('▸')) ?? '').includes('甲任务'),
      );

      const page = taskPanelPid(w);
      process.kill(page, 'SIGSTOP');
      try {
        const now = await getTask(w, a.id);
        await w.capJson`task set ${a.id} --size L --expect-version ${now.version}`;
        tui.write('s');
        await new Promise((r) => setTimeout(r, 300));
      } finally {
        process.kill(page, 'SIGCONT');
      }
      await tui.waitFor('刚被别处改过，已刷新');
      expect((await getTask(w, a.id)).size).toBe('L');
      // After the reload the same key steps from what is stored: L → default.
      tui.write('s');
      await until(async () => ((await getTask(w, a.id)).size === null ? true : undefined));

      tui.write('\x02d');
      expect(await tui.exited).toBe(0);
    });
  },
);
