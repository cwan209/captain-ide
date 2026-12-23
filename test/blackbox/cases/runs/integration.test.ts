// #104 acceptance: a tree's subtasks are cut from its integration branch, a finished subtask is
// merged back into it, so the next one starts with its work, and commits are recorded per task.
import { execFileSync } from 'node:child_process';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

interface Commits {
  branch: string | null;
  baseSha: string | null;
  mergedSha: string | null;
  items: { sha: string; runId: string | null }[];
}

const getTask = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;
const notes = async (w: World, id: string) =>
  (await w.capJson<{ items: { text: string }[] }>`task history ${id}`).items.map((i) => i.text);
const git = (w: World, ...args: string[]) =>
  execFileSync('git', args, { cwd: w.repo, stdio: 'pipe' }).toString().trim();

async function finish(w: World, id: string): Promise<void> {
  const t = await getTask(w, id);
  await w.capJson`task set ${id} --intent done --expect-version ${t.version}`;
}

describe.skipIf(!realDaemonAvailable())('integration branches', { timeout: 120_000 }, () => {
  test('parent + 2 subtasks: b starts from the parent branch with a merged in', async () => {
    const w = await world({
      agents: { worker: 'commit-task', leader: 'idle' },
      env: { CAPTAIN_SCHEDULER: '1' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new ${'Cache layer'} --phase draft`;
    const mk = async (title: string) =>
      (
        await w.capJson<{
          task: Task;
        }>`task new ${title} --parent ${root.id} --brief ${'do it'} --acceptance ${'done'}`
      ).task;
    const a = await mk('store');
    const b = await mk('readme');
    await w.capJson`task block ${a.id} ${b.id}`;
    await w.capJson`plan approve ${root.id} --expect-version 0`;

    await until('a to be handed over', async () => (await getTask(w, a.id)).intent === 'verify');
    expect((await notes(w, a.id)).find((n) => n.startsWith('note: found:'))).toBe('note: found: ');
    await finish(w, a.id);

    await until('b to be handed over', async () => (await getTask(w, b.id)).intent === 'verify');
    // b was cut from the parent's branch after a was merged into it.
    expect((await notes(w, b.id)).find((n) => n.startsWith('note: found:'))).toBe(
      `note: found: ${a.id}.txt `,
    );
    await finish(w, b.id);

    // The scan that lists a task's commits runs after its merge.
    for (const id of [a.id, b.id])
      await until(
        'its commit to be listed',
        async () => (await w.capJson<Commits>`task commits ${id}`).items.length > 0,
      );
    const ca = await w.capJson<Commits>`task commits ${a.id}`;
    const cb = await w.capJson<Commits>`task commits ${b.id}`;
    const croot = await w.capJson<Commits>`task commits ${root.id}`;
    expect(ca.branch).toBe(`captain/${a.id}`);
    expect(croot.baseSha).toBe(git(w, 'rev-parse', 'main'));
    expect(ca.baseSha).toBe(git(w, 'rev-parse', `${ca.mergedSha ?? ''}^1`));
    expect(ca.items).toHaveLength(1);
    expect(cb.items).toHaveLength(1);
    expect(ca.items[0]?.runId).toMatch(/^r_/);
    expect(git(w, 'log', '-1', '--format=%s', ca.items[0]?.sha ?? '')).toBe(`work on ${a.id}`);
    expect(croot.items).toEqual([]);

    // The whole result is on one branch: the tree's integration branch.
    await until(
      'b merged',
      async () => (await w.capJson<Commits>`task commits ${b.id}`).mergedSha !== null,
    );
    const files = git(w, 'ls-tree', '--name-only', `captain/${root.id}`).split('\n');
    expect(files).toEqual(expect.arrayContaining([`${a.id}.txt`, `${b.id}.txt`]));
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a subtask that conflicts with its parent branch goes back to a worker, which resolves it', async () => {
    const w = await world({
      agents: { worker: 'conflict-task', leader: 'idle' },
      env: { CAPTAIN_SCHEDULER: '1' },
    });
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Shared file'} --phase draft`;
    const mk = async (title: string) =>
      (
        await w.capJson<{
          task: Task;
        }>`task new ${title} --parent ${root.id} --brief ${'write shared.txt'} --acceptance ${'done'}`
      ).task;
    const a = await mk('first');
    const b = await mk('second');
    await w.capJson`plan approve ${root.id} --expect-version 0`;

    // Both are cut from the parent branch before either is merged, and both write shared.txt.
    await until('a handed over', async () => (await getTask(w, a.id)).intent === 'verify');
    await until('b handed over', async () => (await getTask(w, b.id)).intent === 'verify');
    await finish(w, a.id);
    await until(
      'a merged',
      async () => (await w.capJson<Commits>`task commits ${a.id}`).mergedSha !== null,
    );
    await finish(w, b.id);

    // b conflicts: it is reopened with a note, a worker resolves it and hands it over again.
    await until('b sent back', async () =>
      (await notes(w, b.id)).some((n) => n.startsWith('note: merge conflict:')),
    );
    await until('b handed over again', async () =>
      (await notes(w, b.id)).includes('evidence: resolved shared.txt'),
    );
    await until('b in verify again', async () => (await getTask(w, b.id)).intent === 'verify');
    const runs = await w.capJson<{
      items: { role: string; resumedFrom: string | null }[];
    }>`run list --task-id ${b.id}`;
    const workers = runs.items.filter((r) => r.role === 'worker');
    expect(workers).toHaveLength(2);
    await finish(w, b.id);
    await until(
      'b merged',
      async () => (await w.capJson<Commits>`task commits ${b.id}`).mergedSha !== null,
    );
    // Both sides survive on the tree's branch, and nobody was asked.
    expect(git(w, 'show', `captain/${root.id}:shared.txt`).split('\n')).toEqual([a.id, b.id]);
    const asks = await w.capJson<{
      items: { kind: string; state: string }[];
    }>`ask list --task-id ${b.id}`;
    expect(asks.items.filter((x) => x.kind === 'stuck' && x.state === 'open')).toEqual([]);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });
  // #255 (v2 dogfood A-7): the delete summary called a subtask branch "not merged" although the
  // daemon had merged it into its parent's branch. The parent keeps those commits, so it goes.
  // Rust daemon only: the TS packages are frozen.
  test("a subtask merged into its parent's branch counts as merged when deleting it", async () => {
    const w = await world({
      agents: { worker: 'commit-task', leader: 'idle' },
      env: { CAPTAIN_SCHEDULER: '1' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new ${'Cache layer'} --phase draft`;
    const { task: a } = await w.capJson<{
      task: Task;
    }>`task new ${'store'} --parent ${root.id} --brief ${'do it'} --acceptance ${'done'}`;
    await w.capJson`plan approve ${root.id} --expect-version 0`;
    await until('a to be handed over', async () => (await getTask(w, a.id)).intent === 'verify');
    await finish(w, a.id);
    await until(
      'a merged',
      async () => (await w.capJson<Commits>`task commits ${a.id}`).mergedSha !== null,
    );
    const live = (await w.capJson<{ items: Run[] }>`run list --limit 50`).items.filter(
      (r) => !['exited', 'killed', 'interrupted'].includes(r.state),
    );
    for (const r of live) await w.cap`run stop ${r.id} --yes`;
    for (const r of live) await w.capJson`wait --any ${r.id}:killed,exited --timeout 30s`;

    const dry = await w.capJson<{ unmergedBranches: string[] }>`task delete ${a.id} --dry-run`;
    expect(dry.unmergedBranches).toEqual([]);
    // Only --delete-branches removes a branch, merged ones too (12/19).
    await w.cap`task delete ${a.id} --force --yes --delete-branches --json`;
    const gone = () => {
      try {
        git(w, 'rev-parse', '--verify', '--quiet', `refs/heads/captain/${a.id}`);
        return false;
      } catch {
        return true;
      }
    };
    await until('the branch to go', () => Promise.resolve(gone()));
    // The parent's branch still has the work.
    expect(git(w, 'ls-tree', '--name-only', `captain/${root.id}`).split('\n')).toContain(
      `${a.id}.txt`,
    );
  });
});
