// task.report (Luke 12/19): per run, which stretches were the model and which were tools, with tokens
// and time, rolled up over the whole subtree, plus hints. Rust only: the frozen TS daemon has no
// handler. The fake agent writes a Claude-shaped session log, which the daemon reads back.
import type { Run, Task, TaskResult } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 30_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

interface Segment {
  kind: string;
  ms: number;
  label: string;
  tool: string | null;
  tokens: { input: number; output: number; cacheRead: number; cacheWrite: number } | null;
  costUsd: number | null;
  ok: boolean | null;
}
interface Totals {
  runs: number;
  costUsd: number;
  toolCalls: number;
  llmCalls: number;
  toolMs: number;
  tokens: { input: number; output: number; cacheRead: number };
}
interface Report {
  rootId: string;
  tasks: { id: string; depth: number; own: Totals; subtree: Totals }[];
  runs: { runId: string; source: string; segments: Segment[]; totals: Totals }[];
  hints: { rule: string; runId: string | null; message: string }[];
}

describe.skipIf(!realDaemonAvailable())('task report', { timeout: 90_000 }, () => {
  test("a task's result is what its agent said last, and a line of it is in its parent's", async () => {
    const w = await world({ agents: { worker: 'report-work' } });
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Ship the build'}`;
    const { task: kid } = await w.capJson<{
      task: Task;
    }>`task new ${'Build it'} --parent ${root.id} --phase approved`;
    const { run } = await w.capJson<{ run: Run }>`run start ${kid.id}`;
    const result = (id: string) => w.capJson<TaskResult>`task result ${id}`;
    await until('the closing words', async () => (await result(kid.id)).reply !== null);

    const said = { taskId: kid.id, runId: run.id, role: 'worker', text: 'Built it.' };
    expect(await result(kid.id)).toMatchObject({ reply: said, subtasks: [] });
    expect(await result(root.id)).toMatchObject({ reply: null, subtasks: [said] });
    // For a person: the words themselves.
    expect((await w.cap`task result ${kid.id}`).stdout.trim()).toBe('Built it.');
  });

  test('the log of a run reads as what it ran, for how long and how that ended', async () => {
    const w = await world({ agents: { worker: 'report-work' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Build it'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const log = async () => (await w.cap`run log ${run.id}`).stdout;
    await until('its last words', async () => (await log()).trimEnd().endsWith('Built it.'));
    const said = await log();
    expect(said).toMatch(/Bash: sleep 0\.3; echo built\n {2}ok in \S+\n {2}\| built\n/);
    expect(said).toMatch(/Bash: exit 3\n {2}(exit code 3|error)/);
    // The bytes themselves are there for whoever asks for a range.
    const raw = await w.capJson<{ data: string }>`run log ${run.id} --limit 10`;
    expect(Buffer.from(raw.data, 'base64')).toHaveLength(10);
  });

  test('a check that is faster than the agent’s last words does not cost the person the answer', async () => {
    const w = await world({
      agents: { worker: 'answers-late', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Tyre pressure in winter?'} --acceptance ${'it is answered'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const state = async () => (await w.capJson<{ run: Run }>`run get ${run.id}`).run.state;
    await until('the task to be done', async () => {
      const got = await w.capJson<{ task: Task }>`task get ${task.id}`;
      return got.task.intent === 'done';
    });
    // The case is about a check that wins the race.
    expect(await state()).toBe('working');
    await until('the worker to be stopped', async () => (await state()) === 'exited');
    const { reply } = await w.capJson<TaskResult>`task result ${task.id}`;
    expect(reply?.text).toBe('Pump them up to 2.5 bar.');
  });

  test('a restart while the agent writes its last words does not cost the person the answer', async () => {
    const w = await world({
      agents: { worker: 'answers-late', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${'Tyre pressure in winter?'} --acceptance ${'it is answered'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    const intent = async () => (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent;
    await until('the task to be done', async () => (await intent()) === 'done');
    expect((await w.capJson<{ run: Run }>`run get ${run.id}`).run.state).toBe('working');

    await w.daemon.kill9();
    await w.daemon.start();
    await until(
      'the answer',
      async () => (await w.capJson<TaskResult>`task result ${task.id}`).reply !== null,
    );
    const { reply } = await w.capJson<TaskResult>`task result ${task.id}`;
    expect(reply).toMatchObject({ role: 'worker', text: 'Pump them up to 2.5 bar.' });
    expect(await intent()).toBe('done');
  });

  test("a parent's report holds its child's run: model turns, tool calls, tokens, hints", async () => {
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

    const rep = await w.capJson<Report>`task report ${root.id}`;
    expect(rep.rootId).toBe(root.id);
    expect(rep.tasks.map((t) => [t.id, t.depth])).toEqual([
      [root.id, 0],
      [kid.id, 1],
    ]);
    const r = rep.runs.find((x) => x.runId === run.id);
    expect(r?.source).toBe('transcript');
    const tools = (r?.segments ?? []).filter((s) => s.kind === 'tool');
    expect(tools.map((s) => [s.tool, s.label, s.ok])).toEqual([
      ...Array.from({ length: 5 }, () => ['Bash', 'sleep 0.3; echo built', true]),
      ['Bash', 'exit 3', false],
      ...Array.from({ length: 4 }, () => ['Read', 'src/main.rs', true]),
    ]);
    for (const t of tools.slice(0, 5)) expect(t.ms).toBeGreaterThanOrEqual(250);
    const llm = (r?.segments ?? []).filter((s) => s.kind === 'llm' && s.tokens !== null);
    expect(llm.length).toBeGreaterThanOrEqual(6);
    // The run's exact cost is shared out over its model turns.
    const shared = llm.reduce((a, s) => a + (s.costUsd ?? 0), 0);
    expect(shared).toBeCloseTo(0.25, 5);

    // The parent has no run of its own, but its subtree holds the child's.
    const [top, child] = rep.tasks;
    expect(top?.own.runs).toBe(0);
    expect(top?.subtree.runs).toBe(1);
    expect(top?.subtree.costUsd).toBeCloseTo(0.25, 5);
    expect(top?.subtree.toolCalls).toBe(child?.own.toolCalls);
    expect(top?.subtree.tokens.cacheRead).toBeGreaterThan(0);

    // The reads. Five builds of 0.3 s are not worth a word.
    const repeated = rep.hints.filter((h) => h.rule === 'repeated_command');
    expect(repeated.map((h) => [h.runId, h.message.includes('main.rs')])).toEqual([[run.id, true]]);

    // The person's form: the same numbers as text, not the generic YAML dump.
    const { stdout: text } = await w.cap`task report ${root.id}`;
    expect(text).toContain('Ship the build');
    expect(text).toContain('Build it');
    // English unless Chinese is asked for (Luke 12/24), the daemon's hints and labels too.
    expect(text).toContain('wall clock');
    expect(text).not.toMatch(/\p{Script=Han}/u);
    const { stdout: zh } = await w.cap`task report ${root.id} --lang zh`;
    expect(zh).toContain('墙钟');
  });
});
