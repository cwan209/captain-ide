// #18 acceptance: create a task → run it with the fake agent → the task is finished. Drives only the capi CLI.
// Runs with CAPTAIN_BLACKBOX_REAL=1 (set in CI).
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

describe.skipIf(!realDaemonAvailable())('runs: fake agent completes a task', () => {
  test('task new → run start → agent logs evidence and hands over → user marks done', async () => {
    const w = await world({ agents: { worker: 'complete-task' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'Add login page'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;

    const waited = await w.capJson<{
      outcome: string;
    }>`wait --any ${run.id}:idle,exited --timeout 60s`;
    expect(waited.outcome).toBe('met');

    const after = await w.capJson<{ task: Task }>`task get ${task.id}`;
    expect(after.task.intent).toBe('verify');
    const history = await w.capJson<{
      items: { type: string; text: string }[];
    }>`task history ${task.id}`;
    expect(history.items.map((i) => i.text)).toContain('evidence: fake agent: all checks pass');

    await w.capJson`task set ${task.id} --intent done --expect-version ${after.task.version}`;
    expect((await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent).toBe('done');

    // The fake agent saw its brief and its hooks ran.
    const log = w.agentLog();
    const start = log.find((e) => e.t === 'start' && e['runId'] === run.id);
    expect(start).toBeDefined();
    // No blanket yes for Bash, which would switch auto mode's check off (Luke 12/23: auto mode checks
    // workers, not a list of ours); only the rules about how work lands stay refused.
    const args = (start?.['args'] ?? []) as string[];
    const allowAt = args.indexOf('--allowedTools');
    const denyAt = args.indexOf('--disallowedTools');
    expect(allowAt).toBeGreaterThan(-1);
    expect(denyAt).toBeGreaterThan(-1);
    expect(args).not.toContain('Bash');
    expect(args).not.toContain('Bash(*--no-verify*)');
    for (const rule of ['Bash(git push * main)', 'Bash(git push *:**)', 'Bash(gh pr merge*)']) {
      expect(args.indexOf(rule)).toBeGreaterThan(denyAt);
    }
    // A trailing `:*` is Claude Code's old prefix form: such a rule never matches what it says (#147).
    expect(args.filter((a) => /^Bash\(.*:\*\)$/.test(a))).toEqual([]);
    expect(log.filter((e) => e.t === 'hook').map((e) => e['event'])).toEqual(
      expect.arrayContaining(['SessionStart', 'UserPromptSubmit', 'Stop']),
    );

    // Done frees the worker without anyone stopping it (Mac mini 12/16: it sat idle for good).
    const stopped = await w.capJson<{
      outcome: string;
    }>`wait --any ${run.id}:exited,killed --timeout 30s`;
    expect(stopped.outcome).toBe('met');
    const report = await checkInvariants(w);
    expect(report.violations).toEqual([]);
  });
});
