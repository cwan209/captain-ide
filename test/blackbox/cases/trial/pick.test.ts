// M5 #41 line D2: picking a trial variant makes its work the task's own (§21.3, §21.6). The picked
// branch becomes captain/<task> in the task's own worktree, the others' worktrees go at once and
// their branches 7 days later, a pick can be changed, and deleting the task takes every variant.
import { execFileSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

/** Git with no GIT_* from the caller: a hook's GIT_DIR must never point this at the real repo. */
function git(cwd: string, ...args: string[]): string {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([k]) => !k.startsWith('GIT_')),
  ) as Record<string, string>;
  return execFileSync('git', args, { cwd, stdio: 'pipe', env }).toString().trim();
}

const branches = (w: World): string[] =>
  git(w.repo, 'branch', '--list', 'captain/*', '--format=%(refname:short)')
    .split('\n')
    .filter(Boolean)
    .sort();

interface Commits {
  mergedSha: string | null;
}

interface Diff {
  files: { path: string }[];
  patch: string | null;
  note: string | null;
}

async function doneTrial(w: World, phase = 'approved'): Promise<{ task: Task; id: string }> {
  writeFileSync(
    join(w.home, 'config.json'),
    JSON.stringify({ verify: { commands: ['test -f work.txt'] } }),
  );
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'Add a greeting'} --brief ${'write work.txt'} --acceptance ${'work.txt exists'} --size ${'M'} --phase ${phase}`;
  const started = await w.capJson<{
    trial: { id: string } | null;
  }>`trial start ${task.id} --variants ${'sonnet:medium,haiku:high'} --budget ${'2'} --verifier ${'opus'}`;
  const id = started.trial?.id ?? '';
  const end = Date.now() + 120_000;
  while ((await w.capJson<{ state: string }>`trial show ${id}`).state !== 'done') {
    if (Date.now() > end) throw new Error(`trial ${id} never finished`);
    await new Promise((r) => setTimeout(r, 250));
  }
  return { task, id };
}

describe.skipIf(!realDaemonAvailable() || IMPL === 'ts')('trial pick', { timeout: 240_000 }, () => {
  test('pick, diff, re-pick, the 7-day branch sweep, stats and delete', async () => {
    const w = await world({
      agents: { worker: 'trial-work', verifier: 'verify-pass' },
    });
    const { task, id } = await doneTrial(w);
    const own = join(w.home, 'worktrees', task.id);
    const v1 = `${own}-try-1`;
    const v2 = `${own}-try-2`;

    // One variant against the trial's start, then two side by side.
    const one = await w.capJson<Diff>`trial diff ${id} --a ${'1'}`;
    expect(one.files.map((f) => f.path).sort()).toEqual(['guard.txt', 'work.txt']);
    // Without a path the whole patch comes back (Mac mini 12/19: it came back empty).
    expect(one.patch ?? '').toContain('+++ b/work.txt');
    const both = await w.capJson<Diff>`trial diff ${id} --a ${'1'} --b ${'2'}`;
    // Same files, same content: nothing between them.
    expect(both.files).toEqual([]);

    // A pick needs a reason, and a worker may not pick.
    expect((await w.cap`trial pick ${id} --variant ${'2'} --json`).code).toBe(7);

    const picked = await w.capJson<{
      trial: { state: string; pickedVariant: number; pickReason: string };
      branch: string;
    }>`trial pick ${id} --variant ${'2'} --reason ${'cheapest that passed'}`;
    expect(picked.branch).toBe(`captain/${task.id}`);
    expect(picked.trial).toMatchObject({
      state: 'picked',
      pickedVariant: 2,
      pickReason: 'cheapest that passed',
    });
    expect(existsSync(v1)).toBe(false);
    expect(existsSync(v2)).toBe(false);
    expect(readFileSync(join(own, 'work.txt'), 'utf8')).toContain(task.id);
    expect(git(own, 'branch', '--show-current')).toBe(`captain/${task.id}`);
    expect(branches(w)).toEqual([`captain/${task.id}`, `captain/${task.id}-try-1`]);
    // The reason is in the task's log.
    const log = await w.capJson<{ items: { text?: string }[] }>`task history ${task.id}`;
    expect(JSON.stringify(log)).toContain('cheapest that passed');
    // The task carries on from the pick (Mac mini 12/19: it stayed todo with no commits): the
    // variant passed the trial's verification, so the task is done with its run and commits.
    const after = (await w.capJson<{ task: Task }>`task get ${task.id}`).task;
    expect(after.pickedRunId).toBeTruthy();
    expect(after.intent).toBe('done');
    const commits = await w.capJson<{
      branch: string | null;
      items: { sha: string; runId: string | null }[];
    }>`task commits ${task.id}`;
    expect(commits.branch).toBe(`captain/${task.id}`);
    expect(commits.items.length).toBeGreaterThan(0);
    expect(commits.items.every((c) => c.runId === after.pickedRunId)).toBe(true);

    // Changing the pick: variant 2 goes back to its branch, variant 1 comes in, and with it only
    // variant 1's run and commits are the task's.
    await w.capJson`trial pick ${id} --variant ${'1'} --reason ${'second thoughts'}`;
    const again = (await w.capJson<{ task: Task }>`task get ${task.id}`).task;
    expect(again.pickedRunId).toBeTruthy();
    expect(again.pickedRunId).not.toBe(after.pickedRunId);
    const now = await w.capJson<{
      items: { sha: string; runId: string | null }[];
    }>`task commits ${task.id}`;
    expect(now.items.length).toBeGreaterThan(0);
    expect(now.items.every((c) => c.runId === again.pickedRunId)).toBe(true);
    expect(now.items.map((c) => c.sha)).toContain(git(own, 'rev-parse', 'HEAD'));
    expect(branches(w)).toEqual([`captain/${task.id}`, `captain/${task.id}-try-2`]);
    expect(git(own, 'log', '-1', '--format=%s')).toContain('trial work');

    // Unpicked branches live 7 days.
    await w.clock.advance('167h');
    expect(branches(w)).toContain(`captain/${task.id}-try-2`);
    await w.clock.advance('2h');
    const end = Date.now() + 20_000;
    while (branches(w).includes(`captain/${task.id}-try-2`) && Date.now() < end) {
      await new Promise((r) => setTimeout(r, 250));
    }
    expect(branches(w)).toEqual([`captain/${task.id}`]);

    const stats = await w.capJson<{
      groups: {
        model: string;
        size: string | null;
        samples: number;
        passRate: number;
        lowSample: boolean;
      }[];
    }>`trial stats --size ${'M'} --since ${'30d'}`;
    expect(stats.groups.map((g) => g.model).sort()).toEqual(['haiku', 'sonnet']);
    expect(stats.groups.every((g) => g.samples === 1 && g.passRate === 1 && g.lowSample)).toBe(
      true,
    );

    await w.capJson`task delete ${task.id} --delete-branches --yes`;
    expect(existsSync(own)).toBe(false);
    expect(branches(w)).toEqual([]);
    // History for stats outlives the task.
    expect((await w.capJson<{ groups: unknown[] }>`trial stats`).groups).toHaveLength(2);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a pick that has shipped can no longer change', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'trial-work', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_PR: '1' },
    });
    const { task, id } = await doneTrial(w);
    await w.capJson`trial pick ${id} --variant ${'2'} --reason ${'cheapest'}`;
    // Done on the variant's pass, the task goes out: its branch is pushed for a PR.
    const end = Date.now() + 30_000;
    const pushed = () => {
      try {
        git(w.repo, 'rev-parse', '--verify', '--quiet', `refs/remotes/origin/captain/${task.id}`);
        return true;
      } catch {
        return false;
      }
    };
    while (!pushed()) {
      if (Date.now() > end) throw new Error('the picked branch was never pushed');
      await new Promise((r) => setTimeout(r, 250));
    }
    const r = await w.cap`trial pick ${id} --variant ${'1'} --reason ${'too late'} --json`;
    expect(r.code).not.toBe(0);
    expect(r.stdout + r.stderr).toContain('pushed to origin');
    // Nothing moved: variant 2 is still the task's.
    const t = (await w.capJson<{ task: Task }>`task get ${task.id}`).task;
    const shown = await w.capJson<{ pickedVariant: number }>`trial show ${id}`;
    expect(shown.pickedVariant).toBe(2);
    expect(t.intent).toBe('done');
  });

  test('with no PR host, a pick that landed on main can no longer change', async () => {
    const w = await world({
      agents: { worker: 'trial-work', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_PR: '1' },
    });
    // No origin at all: a done tree fast-forwards main itself (Mac mini 12/19: it recorded no
    // merge, so a re-pick swapped the task's branch while main kept the first pick's code).
    git(w.repo, 'remote', 'remove', 'origin');
    const { task, id } = await doneTrial(w);
    await w.capJson`trial pick ${id} --variant ${'2'} --reason ${'cheapest'}`;
    const end = Date.now() + 30_000;
    while ((await w.capJson<Commits>`task commits ${task.id}`).mergedSha === null) {
      if (Date.now() > end) throw new Error('the picked branch never landed on main');
      await new Promise((r) => setTimeout(r, 250));
    }
    const r = await w.cap`trial pick ${id} --variant ${'1'} --reason ${'too late'} --json`;
    expect(r.code).not.toBe(0);
    expect(r.stdout + r.stderr).toContain('can no longer change');
    expect((await w.capJson<{ pickedVariant: number }>`trial show ${id}`).pickedVariant).toBe(2);
  });

  test('a pick someone merged by hand can no longer change', async () => {
    const w = await world({ agents: { worker: 'trial-work', verifier: 'verify-pass' } });
    const { task, id } = await doneTrial(w);
    await w.capJson`trial pick ${id} --variant ${'2'} --reason ${'cheapest'}`;
    // Nothing recorded the merge: the branch's tip on main is enough.
    git(w.repo, 'merge', '--ff-only', '--quiet', `captain/${task.id}`);
    const r = await w.cap`trial pick ${id} --variant ${'1'} --reason ${'too late'} --json`;
    expect(r.code).not.toBe(0);
    expect(r.stdout + r.stderr).toContain('merged into main');
  });

  test('picking a variant that did not pass records that on the task', async () => {
    const w = await world({ agents: { worker: 'trial-work', verifier: 'verify-partial' } });
    const { task, id } = await doneTrial(w);
    await w.capJson`trial pick ${id} --variant ${'1'} --reason ${'closest'}`;
    const v = await w.capJson<{
      items: { result: string; summary: string }[];
    }>`verdict list ${task.id}`;
    expect(v.items[0]?.result).toBe('partial');
    expect(v.items[0]?.summary).toContain('did not pass');
    const t = (await w.capJson<{ task: Task }>`task get ${task.id}`).task;
    expect(t.intent).toBe('todo');
    expect(t.pickedRunId).toBeTruthy();
  });

  test('deleting a task with an unpicked trial removes every variant', async () => {
    const w = await world({ agents: { worker: 'trial-work', verifier: 'verify-pass' } });
    const { task } = await doneTrial(w);
    const own = join(w.home, 'worktrees', task.id);
    expect(existsSync(`${own}-try-1`)).toBe(true);
    const orphans = await w.capJson<{ worktrees: string[] }>`orphans list`;
    expect(orphans.worktrees).toEqual([]);
    await w.capJson`task delete ${task.id} --yes`;
    expect(existsSync(`${own}-try-1`)).toBe(false);
    expect(existsSync(`${own}-try-2`)).toBe(false);
    expect(branches(w)).toEqual([]);
  });

  test('a pass picked on a draft task takes it out of draft', async () => {
    // Desktop acceptance 12/20 (line E): the task was done but still showed as a draft.
    const w = await world({
      agents: { worker: 'trial-work', verifier: 'verify-pass' },
    });
    const { task, id } = await doneTrial(w, 'draft');
    await w.capJson`trial pick ${id} --variant ${'1'} --reason ${'passed'}`;
    // displayState is derived on the wire, outside the stored Task type.
    const { task: after } = await w.capJson<{
      task: Task & { displayState?: string };
    }>`task get ${task.id}`;
    expect(after).toMatchObject({ intent: 'done', phase: 'approved', displayState: 'done' });
  });
});
