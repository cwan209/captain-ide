// #184 at the black-box layer: while a re-check runs, the Links 证据 row says "checking" instead
// of the old verdict, and shows the new verdict when the verifier ends; the node panel shows a long
// title whole. Through `capi tui` in a real pty against a real daemon.
import type { Task } from '@captain/protocol';
import { afterEach, describe, test } from 'vitest';
import { CLI_IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
import { ptyCapi } from '../../pty.ts';

afterEach(closeAllWorlds);

const CTRL_B = '\x02';

// The Rust capi has the v2 TUI instead: tui-v2/task-page.test.ts covers this there.
describe.skipIf(!realDaemonAvailable() || CLI_IMPL === 'rust')(
  'capi tui: polish (#184)',
  { timeout: 120_000 },
  () => {
    test('evidence shows a running check, then its verdict; a long title shows whole', async () => {
      const w = await world({ agents: { verifier: 'verify-slow' } });
      const title =
        'Write the migration guide for moving every repository in the workspace to the new layout';
      const { task } = await w.capJson<{ task: Task }>`task new ${title}`;
      const tui = ptyCapi(w, ['tui'], { cols: 160, rows: 40 });
      await tui.waitFor('Write the migration');
      tui.write(`${CTRL_B}1`);
      await tui.waitFor('home › ');
      // The node panel wraps the title instead of cutting it.
      await tui.waitFor('to the new layout');

      await w.capJson`task verify ${task.id}`;
      await tui.waitFor('🔍 检查中…');
      await tui.waitFor((s) => /证据[^]*PASS 2\/2/.test(s) && !s.includes('🔍 检查中…'), 60_000);

      // Again: a re-check hides the old PASS while it runs.
      await w.capJson`task verify ${task.id}`;
      await tui.waitFor((s) => s.includes('🔍 检查中…') && !/证据[^]*PASS 2\/2/.test(s));
      await tui.waitFor((s) => /证据[^]*PASS 2\/2/.test(s), 60_000);

      tui.write(`${CTRL_B}d`);
      await tui.exited;
    });
  },
);
