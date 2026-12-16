// #104 acceptance: a tree's subtasks are cut from its integration branch, a finished subtask is
// merged back into it, so the next one starts with its work, and commits are recorded per task.
import { execFileSync } from 'node:child_process';
import type { Task } from '@captain/protocol';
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
});
