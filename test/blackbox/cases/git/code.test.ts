// #106 acceptance: code.diff for each view of §19.3 (live worktree, merged, parent tree with
// per-file subtasks, unmerged subtasks, overlaps, nothing yet), and code.read/tree/search, with
// paths that leave the worktree refused.
import type { CodeDiff, Run, Task } from '@captain/protocol';
import { CaptainError } from '@captain/protocol';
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

const getTask = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;

async function failsWith(p: Promise<unknown>): Promise<string> {
  try {
    await p;
  } catch (e) {
    if (e instanceof CaptainError) return e.code;
    throw e;
  }
  throw new Error('expected the call to fail');
}

const byPath = (d: CodeDiff) => new Map(d.files.map((f) => [f.path, f]));

describe.skipIf(!realDaemonAvailable())('code.* (#106)', { timeout: 120_000 }, () => {
  test('a live worktree: tracked edits and untracked files, patches, reads, and no way out', async () => {
    const w = await world({ agents: { worker: 'code-wip' } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'WIP'}`;

    // Never run: nothing to show, and nothing to read either.
    const before = await w.capJson<CodeDiff>`code diff ${task.id}`;
    expect(before.view).toBe('none');
    expect(before.files).toEqual([]);
    expect(await failsWith(w.capJson`code read README.md --task ${task.id}`)).toBe('not_found');

    const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
    await w.capJson`wait --any ${run.id}:idle --timeout 60s`;

    const d = await w.capJson<CodeDiff>`code diff ${task.id}`;
    expect(d.view).toBe('worktree');
    expect(d.head).toBe('worktree');
    const files = byPath(d);
    expect(files.get('README.md')).toMatchObject({
      status: 'modified',
      additions: 1,
      deletions: 0,
      binary: false,
    });
    expect(files.get('notes.md')).toMatchObject({ status: 'untracked', additions: 2 });
    expect(files.get('blob.bin')).toMatchObject({ status: 'untracked', binary: true });

    const readme = await w.capJson<CodeDiff>`code diff ${task.id} README.md`;
    expect(readme.patch).toContain('+wip line');
    const notes = await w.capJson<CodeDiff>`code diff ${task.id} notes.md`;
    expect(notes.patch).toContain('+two');
    expect((await w.capJson<CodeDiff>`code diff ${task.id} blob.bin`).patch).toBeNull();

    const read = await w.capJson<{
      root: { kind: string };
      content: string | null;
    }>`code read notes.md --task ${task.id}`;
    expect(read.root.kind).toBe('worktree');
    expect(read.content).toBe('one\ntwo\n');
    const bin = await w.capJson<{
      binary: boolean;
      content: string | null;
    }>`code read blob.bin --task ${task.id}`;
    expect(bin).toMatchObject({ binary: true, content: null });

    // Out of the worktree: `..`, an absolute path, a link to /etc, a file not in the diff.
    expect(await failsWith(w.capJson`code read ../../h/user.key --task ${task.id}`)).toBe(
      'validation',
    );
    expect(await failsWith(w.capJson`code read /etc/hosts --task ${task.id}`)).toBe('validation');
    expect(await failsWith(w.capJson`code read leak/hosts --task ${task.id}`)).toBe('forbidden');
    expect(await failsWith(w.capJson`code diff ${task.id} ../README.md`)).toBe('validation');
    expect(await failsWith(w.capJson`code diff ${task.id} src/nope.ts`)).toBe('not_found');

    const tree = await w.capJson<{ files: string[] }>`code tree --task ${task.id}`;
    expect(tree.files).toEqual(expect.arrayContaining(['README.md', 'notes.md']));
    const hits = await w.capJson<{
      engine: string;
      items: { path: string; line: number; text: string }[];
    }>`code search ${'wip line'} --task ${task.id}`;
    expect(hits.engine).toBe('git-grep');
    expect(hits.items).toEqual([{ path: 'README.md', line: 2, text: 'wip line' }]);
    // The repository itself, without a task: the default branch, not the person's checkout.
    const main = await w.capJson<{ root: { kind: string }; content: string }>`code read README.md`;
    expect(main.root.kind).toBe('revision');
    expect(main.content).toBe('# test repo\n');

    await w.cap`run stop ${run.id} --yes`;
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  test('a tree: unmerged subtasks, then the whole branch with files marked by subtask', async () => {
    const w = await world({
      agents: { worker: 'commit-shared', leader: 'idle' },
      env: { CAPTAIN_SCHEDULER: '1' },
    });
    const { task: root } = await w.capJson<{ task: Task }>`task new ${'Cache'} --phase draft`;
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

    await until('a handed over', async () => (await getTask(w, a.id)).intent === 'verify');
    // a is done on its branch but not merged: the parent lists it as pending.
    const early = await w.capJson<CodeDiff>`code diff ${root.id}`;
    expect(early.view).toBe('tree');
    expect(early.pending.map((p) => p.taskId)).toEqual([a.id]);
    expect(early.pending[0]?.files.map((f) => f.path).sort()).toEqual(
      [`${a.id}.txt`, 'shared.txt'].sort(),
    );
    const ta = await getTask(w, a.id);
    await w.capJson`task set ${a.id} --intent done --expect-version ${ta.version}`;

    await until('b handed over', async () => (await getTask(w, b.id)).intent === 'verify');
    const mid = await w.capJson<CodeDiff>`code diff ${root.id}`;
    // a is merged into the parent's branch; b is pending; both changed shared.txt.
    expect(byPath(mid).get(`${a.id}.txt`)?.tasks).toEqual([a.id]);
    expect(mid.pending.map((p) => p.taskId)).toEqual([b.id]);
    expect(mid.overlaps).toEqual([{ path: 'shared.txt', taskIds: [a.id, b.id] }]);
    const tb = await getTask(w, b.id);
    await w.capJson`task set ${b.id} --intent done --expect-version ${tb.version}`;

    await until('b merged', async () => {
      const d = await w.capJson<CodeDiff>`code diff ${b.id}`;
      return d.view === 'merged';
    });
    const whole = await w.capJson<CodeDiff>`code diff ${root.id}`;
    expect(whole.pending).toEqual([]);
    const files = byPath(whole);
    expect([...files.keys()].sort()).toEqual([`${a.id}.txt`, `${b.id}.txt`, 'shared.txt'].sort());
    expect(files.get(`${b.id}.txt`)?.tasks).toEqual([b.id]);
    expect(files.get('shared.txt')?.tasks.sort()).toEqual([a.id, b.id].sort());
    expect(whole.overlaps.map((o) => o.path)).toEqual(['shared.txt']);

    // Filtering to one subtask = its merge commit.
    const onlyB = await w.capJson<CodeDiff>`code diff ${b.id}`;
    expect(onlyB.files.map((f) => f.path).sort()).toEqual([`${b.id}.txt`, 'shared.txt'].sort());
    const patch = await w.capJson<CodeDiff>`code diff ${b.id} shared.txt`;
    expect(patch.patch).toContain(`+${b.id}`);
    expect(patch.patch).not.toContain(`+${a.id}`);
    const all = await w.capJson<CodeDiff>`code diff ${root.id} shared.txt`;
    expect(all.patch).toContain(`+${a.id}`);
    expect(all.patch).toContain(`+${b.id}`);

    const hits = await w.capJson<{
      items: { path: string }[];
    }>`code search ${b.id} --task ${root.id}`;
    expect(hits.items.map((i) => i.path).sort()).toEqual([`${b.id}.txt`, 'shared.txt'].sort());
    expect((await checkInvariants(w)).violations).toEqual([]);
  });
});
