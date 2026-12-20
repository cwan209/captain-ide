// The 报告 tab of the v2 task page (task.report, Luke 12/19): the selected node's report with its
// whole subtree, as the same text `capi task report` prints. Rust daemon and Rust capi only.
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { CLI_IMPL, IMPL, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';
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

describe.skipIf(!realDaemonAvailable() || CLI_IMPL !== 'rust' || IMPL !== 'rust')(
  'v2 task page report tab',
  { timeout: 120_000 },
  () => {
    test("the root's report shows its child's run, scrolls to the hints", async () => {
      const w = await world({ agents: { worker: 'report-work' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Ship the build'}`;
      const { task: kid } = await w.capJson<{
        task: Task;
      }>`task new ${'Build it'} --parent ${root.id} --phase approved`;
      const { run } = await w.capJson<{ run: Run }>`run start ${kid.id}`;
      await until('the run to spend', async () => {
        const r = await w.capJson<{ run: Run }>`run get ${run.id}`;
        return r.run.costUsd === 0.25;
      });

      // The text form first: the person's report, not the YAML dump.
      const { stdout: text } = await w.cap`task report ${root.id}`;
      expect(text).toContain('📊 Ship the build');
      expect(text).toContain('└ Build it');
      expect(text).toContain('✗ Bash exit 3');
      expect(text).toContain('可以优化的地方');
      expect(text).not.toContain('\x1b[');

      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], { cols: 160, rows: 40 });
      await tui.waitFor('Ship the build');
      tui.write('\r');
      const bar = await tui.waitFor((x) => /\d 报告/.test(x));
      const tab = /(\d) 报告/.exec(bar)?.[1] ?? '4';
      tui.write(tab);
      const s = await tui.waitFor((x) => x.includes('📊') && x.includes('└ Build it'));
      expect(s).toContain('LLM');
      expect(s).toContain('$0.25');
      tui.write('G');
      await tui.waitFor('可以优化的地方');
    });

    test('a plan check alone is no report: 还没开始执行, the check listed under 计划阶段', async () => {
      const w = await world({ agents: { verifier: 'plan-check' } });
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Ship login'}`;
      await w.capJson`task new API --parent ${root.id} --brief ${'Add /login'} --acceptance ${'200 on good creds'}`;
      await w.capJson`task new UI --parent ${root.id} --brief ${'Build the form'} --acceptance ${'it works'}`;
      const started = await w.capJson<{ runId: string }>`plan check ${root.id}`;
      await until('the check to end', async () => {
        const r = await w.capJson<{ run: Run }>`run get ${started.runId}`;
        return r.run.endedAt !== null;
      });
      const { stdout: text } = await w.cap`task report ${root.id}`;
      expect(text).toContain('还没开始执行');
      expect(text).not.toContain('次运行');

      servers.push(`${w.home}/mux/sock`);
      const tui = ptyCapi(w, ['tui'], { cols: 160, rows: 40 });
      await tui.waitFor('Ship login');
      tui.write('\r');
      const bar = await tui.waitFor((x) => /\d 报告/.test(x));
      tui.write(/(\d) 报告/.exec(bar)?.[1] ?? '4');
      const s = await tui.waitFor((x) => x.includes('还没开始执行') && x.includes('计划阶段'));
      expect(s).toContain('🔍 计划检查');
      expect(s).toContain(started.runId);
    });
  },
);
