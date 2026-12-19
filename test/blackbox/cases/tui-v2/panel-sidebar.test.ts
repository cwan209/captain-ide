// `capi panel sidebar` (v2, V2-RUST §4): the Home sidebar of the Rust TUI, in a real pty against a
// real daemon. Only the Rust capi has panels, so this runs with CAPTAIN_BLACKBOX_CLI=rust.
import type { TaskNode } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

const ENTER = '\r';
const DOWN = '\x1b[B';
const RIGHT = '\x1b[C';
const LEFT = '\x1b[D';

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust')(
  'capi panel sidebar',
  { timeout: 60_000 },
  () => {
    test('tasks with progress, live updates, a tree on demand, done and archive from the menu', async () => {
      const w = await world({});
      const { task: root } = await w.capJson<{ task: { id: string } }>`task new ${'上线个人博客'}`;
      await w.capJson`task new ${'写第一篇文章'} --parent ${root.id}`;
      await w.capJson`task new ${'配域名'} --parent ${root.id}`;

      const side = ptyCapi(w, ['panel', 'sidebar'], { cols: 40, rows: 20 });
      await side.waitFor('上线个人博客');
      expect(side.screen()).toContain('0/2');
      expect(side.screen()).toContain('m 操作');
      // The main task the person is on shows its subtasks without a key (Luke 12/20).
      await side.waitFor('写第一篇文章');

      // Live: a task made elsewhere shows up without a key press.
      await w.capJson`task new ${'Fix CI'}`;
      await side.waitFor('Fix CI');

      // ← folds it, → unfolds it again.
      side.write(LEFT);
      await side.waitFor((s) => !s.includes('写第一篇文章'));
      side.write(RIGHT);
      await side.waitFor('写第一篇文章');
      // An open tree shows `-`, a closed one `+`.
      expect(side.screen()).toMatch(/▸-\S+ 上线个人博客/);

      // m → 标记完成 on the child: the daemon records it.
      side.write(DOWN);
      side.write('m');
      await side.waitFor('标记完成');
      side.write(DOWN);
      side.write(ENTER);
      await side.waitFor('好了');
      const nodes = async () => (await w.capJson<{ nodes: TaskNode[] }>`task tree --depth 8`).nodes;
      expect((await nodes()).find((n) => n.title === '写第一篇文章')?.intent).toBe('done');
      await side.waitFor('1/2');
      // Success notices fade by themselves.
      await side.waitFor((s) => !s.includes('：好了'), 10_000);

      // Archive the whole of Fix CI from the menu: it leaves the list.
      side.write(DOWN);
      side.write(DOWN);
      side.write('m');
      await side.waitFor('归档');
      for (let i = 0; i < 2; i++) side.write(DOWN);
      side.write(ENTER);
      // The notice names it too ("归档「Fix CI」：好了"); only the list row must go.
      await side.waitFor((s) =>
        s.split('\n').every((line) => !line.includes('Fix CI') || line.includes('「Fix CI」')),
      );
      side.kill();
    });

    test('a stopped daemon reads as 未连接 with the whole reason, then reconnects (#261)', async () => {
      const w = await world({});
      await w.capJson`task new ${'上线个人博客'}`;
      const side = ptyCapi(w, ['panel', 'sidebar'], { cols: 32, rows: 16 });
      await side.waitFor('上线个人博客');
      await w.daemon.stop();
      // The 32-column title used to hold the raw English error, cut: "未连接 captaind is not".
      await side.waitFor('未连接，重试中');
      expect(side.screen().split('\n')[0]).not.toMatch(/[a-z]{3}/);
      await side.waitFor('每秒自动重试');
      await side.waitFor('is not running');
      await w.daemon.start();
      await side.waitFor((s) => !s.includes('未连接'), 15_000);
      side.kill();
    });
  },
);
