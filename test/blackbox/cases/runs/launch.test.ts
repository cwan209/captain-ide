// #181: how agents are launched and how the CLI meets Captain's guesses. A Chinese task's leader
// and worker carry the task language in their system prompt; every agent is launched with only
// Captain's MCP config; `capi task addDep`/`update` run the real commands; a subtask may repeat
// its tree's own --repo. (The local-path origin push is a sandbox matter: unit tests and the Mac
// mini, the fake agent has no sandbox.)
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const runs = async (w: World) => (await w.capJson<{ items: Run[] }>`run list`).items;

function startArgs(w: World, runId: string): string[] {
  const start = w.agentLog().find((e) => e.t === 'start' && e['runId'] === runId);
  return (start?.['args'] ?? []) as string[];
}

const promptOf = (args: readonly string[]) =>
  args[args.indexOf('--append-system-prompt') + 1] ?? '';

describe.skipIf(!realDaemonAvailable())('agent launch (#181)', { timeout: 120_000 }, () => {
  test('a Chinese tree: leader and worker are told to write Chinese; MCP per implementation', async () => {
    const w = await world({
      agents: { leader: 'idle', worker: 'idle' },
      env: { CAPTAIN_SCHEDULER: '1', CAPTAIN_SCHEDULER_SETTLE_MS: '200' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new ${'给登录页加验证码'} --phase draft --model haiku`;
    await w.capJson`task new ${'选一个验证码服务'} --parent ${root.id} --brief ${'比较两种服务，写下结论'} --acceptance ${'结论写在 NOTES.md'}`;
    await w.capJson`plan approve ${root.id} --expect-version 0`;
    await until('leader and worker to start', async () => {
      const roles = (await runs(w)).map((r) => r.role);
      return roles.includes('leader') && roles.includes('worker');
    });
    await until('both agents to log their start', async () =>
      Promise.resolve((await runs(w)).every((r) => startArgs(w, r.id).length > 0)),
    );
    for (const run of await runs(w)) {
      const args = startArgs(w, run.id);
      if (IMPL === 'rust') {
        // Luke 12/21: agents get the person's own skills, settings and MCP, like Claude Code.
        expect(args, run.role).not.toContain('--strict-mcp-config');
        expect(args, run.role).not.toContain('--setting-sources');
      } else {
        expect(args, run.role).toContain('--strict-mcp-config');
      }
      expect(promptOf(args), run.role).toContain('Your task is written in Chinese');
      if (run.role === 'leader') {
        expect(promptOf(args)).toContain('Pushing is never the person’s job');
      }
    }

    const { task: en } = await w.capJson<{ task: Task }>`task new ${'Add a captcha'}`;
    const { run } = await w.capJson<{ run: Run }>`run start ${en.id} --model haiku`;
    await until('the English worker to log its start', async () =>
      Promise.resolve(startArgs(w, run.id).length > 0),
    );
    const enPrompt = promptOf(startArgs(w, run.id));
    expect(enPrompt).not.toContain('Your task is written in Chinese');
    expect(enPrompt).toContain("language of your task's title and brief");
  });

  test('Captain’s guesses: task addDep / update run the real commands; a subtask may repeat its tree’s repo', async () => {
    const w = await world({});
    const { task: a } = await w.capJson<{ task: Task }>`task new ${'A'}`;
    const { task: b } = await w.capJson<{ task: Task }>`task new ${'B'}`;

    const dep = await w.cap`task addDep ${a.id} ${b.id} --json`;
    expect(dep.code).toBe(0);
    expect(dep.stderr).toContain('`capi task block <blockerId> <blockedId>`');
    expect((await w.capJson<{ blockers: string[] }>`task get ${b.id}`).blockers).toEqual([a.id]);

    const up =
      await w.cap`task update ${b.id} --title ${'B2'} --expect-version ${b.version} --json`;
    expect(up.code).toBe(0);
    expect((await w.capJson<{ task: Task }>`task get ${b.id}`).task.title).toBe('B2');

    if (IMPL === 'rust') {
      // Captain's first command in the desktop dogfood (#593): the task list is the tree.
      const list = await w.cap`task list --json`;
      expect(list.code).toBe(0);
      expect(list.stderr).toContain('capi task tree');
    }

    const unknown = await w.cap`task frobnicate ${a.id}`;
    expect(unknown.code).toBe(2);

    // The world's repository is the workspace (repo null): naming any repo on a subtask is refused
    // with the reason and what to run instead.
    const refused = await w.cap`task new ${'kid'} --parent ${a.id} --repo ${'elsewhere'}`;
    expect(refused.code).toBe(7);
    expect(refused.stderr).toContain('leave --repo and --no-repo off subtasks');
  });
});
