// Luke 12/22 ("Worker should be able to raise PR"): a worker opens the draft PR of its own
// top-level task with `capi task pr`, through the daemon, and shipping the passed task reuses it.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { branchOf, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const notes = async (w: World, id: string) =>
  (await w.capJson<{ items: { text: string }[] }>`task history ${id}`).items.map((i) => i.text);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const newTask = async (w: World, title: string, parent?: string) =>
  (
    await (parent === undefined
      ? w.capJson<{ task: Task }>`task new ${title} --phase approved --brief hi --acceptance ok`
      : w.capJson<{ task: Task }>`task new ${title} --phase approved --parent ${parent}`)
  ).task;

describe.skipIf(!realDaemonAvailable())('a worker opens its PR', { timeout: 120_000 }, () => {
  test('one draft PR from its branch, updated by later commits, reused when the task passes', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'pr-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
    });
    const task = await newTask(w, 'Add greeting');
    const branch = branchOf(task);
    await w.capJson`run start ${task.id}`;
    await until('the finished task to ship', async () =>
      (await notes(w, task.id)).some((t) => t.includes('it already has a PR')),
    );

    const said = await notes(w, task.id);
    expect(said.find((t) => t.includes('before a commit:'))).toContain('has no commits');
    expect(said.find((t) => t.includes('first:'))).toMatch(/"created":\s*true/);
    expect(said.find((t) => t.includes('second:'))).toMatch(/"created":\s*false/);
    expect(said.filter((t) => t.includes('PR attached'))).toHaveLength(1);
    expect(said.some((t) => t.includes('opened by its worker, draft'))).toBe(true);

    const creates = (w.github?.calls() ?? []).filter((a) => a[1] === 'create');
    expect(creates).toHaveLength(1);
    expect(creates[0]).toEqual(
      expect.arrayContaining(['--draft', '--head', branch, '--base', 'main', 'Say hi']),
    );
    // The second call reworded it; Captain, shipping the task, left the worker's words alone and
    // put what the check found below them.
    const edits = () => (w.github?.calls() ?? []).filter((a) => a[2] === 'PATCH');
    await until('the check to be added', () => Promise.resolve(edits().length === 2));
    const [reworded = [], checked = []] = edits();
    expect(checked).toContain('title=Say hi twice');
    expect(checked.find((a) => a.startsWith('body='))).toMatch(
      /^body=Adds two lines\n[^]*\n## Verification\n[^]*\nChecked at [0-9a-f]{40}\. /,
    );
    expect(reworded).toContain('title=Say hi twice');
    expect(reworded.find((a) => a.startsWith('body='))).toMatch(/^body=Adds two lines\n/);
    const git = (...args: string[]) => execFileSync('git', args, { encoding: 'utf8' }).trim();
    expect(git('-C', w.remote, 'log', '--format=%s', `main..${branch}`)).toBe('two\none');

    const prs = await w.capJson<{
      items: { kind: string }[];
    }>`artifact list --task-id ${task.id}`;
    expect(prs.items.filter((a) => a.kind === 'pr')).toHaveLength(1);
  });

  // Exploratory 12/23: `--dry-run` was accepted, and pushed and opened the PR all the same.
  test('there is no dry run: it says so and does nothing', async () => {
    const w = await world({ github: { viewer: 'luke' }, agents: { worker: 'commit-task' } });
    const task = await newTask(w, 'Add greeting');
    await w.capJson`run start ${task.id}`;
    const commits = async () =>
      (await w.capJson<{ items: unknown[] }>`task commits ${task.id}`).items.length;
    await until('a commit', async () => (await commits()) > 0);
    const r = await w.cap`task pr ${task.id} --dry-run`;
    expect(r.code).not.toBe(0);
    expect(r.stderr + r.stdout).toContain('task.openPr has no dry run');
    const created = () => (w.github?.calls() ?? []).filter((a) => a[1] === 'create');
    expect(created()).toEqual([]);
    const heads = execFileSync('git', ['ls-remote', '--heads', w.remote], { encoding: 'utf8' });
    expect(heads).not.toContain(task.id);
  });

  // Real Claude, 12/26: the person had pushed the task's commit to their own PR, and got a second PR.
  // It was the same when they had merged theirs before the task was checked (12/26).
  test.each([
    ['open', 'fix-key', 0],
    ['open', 'quoll/another-task-1a2b', 1],
    ['merged', 'fix-key', 0],
    ['reverted', 'fix-key', 1],
  ])('work that the %s PR of %s has already gets %i more', async (how, headRef, more) => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-once', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '0', CAPTAIN_AUTO_PR: '1' },
    });
    const task = await newTask(w, 'Add greeting');
    await w.capJson`run start ${task.id}`;
    const intent = async () => (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent;
    await until('the work', async () => (await intent()) === 'verify');
    const git = (dir: string, ...args: string[]) =>
      execFileSync('git', ['-C', dir, ...args], { encoding: 'utf8' }).trim();
    const headSha = git(w.repo, 'rev-parse', branchOf(task));
    const pr = { repo: 'acme/app', number: 6, title: 'Say hi', headRef, headSha };
    if (how === 'open') w.github?.set([pr]);
    else {
      // GitHub squashes: main gets another commit than the task has.
      const squash = join(w.home, '..', 'squash');
      git(w.repo, 'push', '-q', 'origin', `${headSha}:refs/heads/${headRef}`);
      execFileSync('git', ['clone', '-q', '-b', 'main', w.remote, squash]);
      const me = ['-c', 'user.name=luke', '-c', 'user.email=luke@example.com'];
      git(squash, 'merge', '-q', '--squash', `origin/${headRef}`);
      git(squash, ...me, 'commit', '-qm', 'Say hi (#6)');
      const mergeSha = git(squash, 'rev-parse', 'HEAD');
      if (how === 'reverted') git(squash, ...me, 'revert', '--no-edit', 'HEAD');
      git(squash, 'push', '-q', 'origin', 'main');
      w.github?.set([{ ...pr, state: 'MERGED', mergeSha }]);
    }
    await w.capJson`task verify ${task.id}`;
    const shipped = more === 0 ? 'gets no PR of its own' : 'PR attached';
    await until('it to ship', async () =>
      (await notes(w, task.id)).some((t) => t.includes(shipped)),
    );
    const creates = (w.github?.calls() ?? []).filter((a) => a[1] === 'create');
    expect(creates).toHaveLength(more);
  });

  test('a subtask has none of its own', async () => {
    const w = await world({ github: { viewer: 'luke' }, agents: {} });
    const root = await newTask(w, 'Root');
    const child = await newTask(w, 'Part', root.id);
    const r = await w.cap`task pr ${child.id}`;
    expect(r.code).not.toBe(0);
    expect(r.stderr + r.stdout).toContain('is a subtask');
    expect(w.github?.calls() ?? []).toEqual([]);
  });

  // Real Claude, 12/26: the person wanted one more paragraph in their own PR and had to push it there.
  test("a task's commits go to the PR the person named, never over somebody's", async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-once', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '0', CAPTAIN_AUTO_PR: '1' },
    });
    const url = 'https://github.com/acme/app/pull/6';
    // GitHub's machines have no name to commit with.
    const who = ['-c', 'user.name=me', '-c', 'user.email=me@example.com'];
    const git = (at: string, ...args: string[]) =>
      execFileSync('git', ['-C', at, ...who, ...args], { encoding: 'utf8' }).trim();
    const theirs = (file: string) => {
      git(w.repo, 'checkout', '-q', '-B', 'notes', file === 'a.md' ? 'main' : 'origin/notes');
      writeFileSync(join(w.repo, file), `${file}\n`);
      git(w.repo, 'add', file);
      git(w.repo, 'commit', '-qm', file);
      git(w.repo, 'push', '-q', 'origin', 'notes');
      git(w.repo, 'checkout', '-q', 'main');
    };
    const there = () => git(w.remote, 'log', '--format=%s', 'main..notes');
    theirs('a.md');
    w.github?.set([{ repo: 'acme/app', number: 6, headRef: 'notes' }]);
    const start = async (brief: string) => {
      const { task } = await w.capJson<{
        task: Task;
      }>`task new Greeting --phase approved --brief ${brief} --acceptance ok`;
      await w.capJson`run start ${task.id}`;
      const intent = async () => (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent;
      await until('the work', async () => (await intent()) === 'verify');
      return { id: task.id, dir: `${w.home}/worktrees/${task.id}` };
    };
    const push = async (id: string, to = url) => {
      const r = await w.cap`task push-to-pr ${id} ${to}`;
      return r.stdout + r.stderr;
    };

    const other = await start('Say hi');
    expect(await push(other.id)).toContain('nothing the person said');

    const { id, dir } = await start('Say hi in #6 too, no PR of its own');
    expect(await push(id, 'https://github.com/acme/app/pull/7')).toContain('nothing the person');
    expect(await push(id)).toContain('does not have the commits of #6 yet');
    git(dir, 'merge', '-q', '--no-edit', 'origin/notes');
    theirs('b.md');
    expect(await push(id)).toContain('somebody pushed to notes');
    expect(there()).toBe('b.md\na.md');
    git(dir, 'merge', '-q', '--no-edit', 'origin/notes');
    expect(await push(id)).toContain('notes');
    expect(git(w.remote, 'rev-parse', 'notes')).toBe(git(dir, 'rev-parse', 'HEAD'));
    expect(await push(id)).toMatch(/false/);
    // Done, it needs none of its own; a commit since the last push goes there too.
    const headSha = git(dir, 'rev-parse', 'HEAD');
    w.github?.set([{ repo: 'acme/app', number: 6, headRef: 'notes', headSha }]);
    writeFileSync(join(dir, 'fix.md'), 'fix\n');
    git(dir, 'add', 'fix.md');
    git(dir, 'commit', '-qm', 'fix.md');
    await w.capJson`task verify ${id}`;
    await until('it to ship', async () =>
      (await notes(w, id)).some((t) => t.includes('gets no PR of its own')),
    );
    expect(git(w.remote, 'rev-parse', 'notes')).toBe(git(dir, 'rev-parse', 'HEAD'));

    // Nor when the PR was merged before the task ended: it has all of its work.
    const merged = await start('Say hey in #6 too, no PR of its own');
    git(merged.dir, 'merge', '-q', '--no-edit', 'origin/notes');
    expect(await push(merged.id)).toMatch(/true/);
    const at = git(merged.dir, 'rev-parse', 'HEAD');
    w.github?.set([
      { repo: 'acme/app', number: 6, headRef: 'notes', headSha: at, state: 'MERGED' },
    ]);
    await w.capJson`task verify ${merged.id}`;
    await until('it to ship', async () =>
      (await notes(w, merged.id)).some((t) => t.includes(`was in ${url}, which is merged`)),
    );
    w.github?.set([{ repo: 'acme/app', number: 6, headRef: 'notes', headSha: at }]);

    // Nor when somebody was faster there: both are on it then, and nobody is asked.
    const late = await start('Say hi in #6 again, no PR of its own');
    git(late.dir, 'merge', '-q', '--no-edit', 'origin/notes');
    expect(await push(late.id)).toMatch(/true/);
    writeFileSync(join(late.dir, 'late.md'), 'late\n');
    git(late.dir, 'add', 'late.md');
    git(late.dir, 'commit', '-qm', 'late.md');
    theirs('c.md');
    await w.capJson`task verify ${late.id}`;
    await until('it to ship', async () =>
      (await notes(w, late.id)).some((t) => t.includes('gets no PR of its own')),
    );
    expect(there()).toContain('c.md');
    expect(there()).toContain('late.md');
    const { items } = await w.capJson<{ items: unknown[] }>`ask list --state open`;
    expect(items).toEqual([]);

    // Commits somebody took out of it do not come back: that is the person's to say.
    const last = await start('Say bye in #6 too, no PR of its own');
    git(last.dir, 'merge', '-q', '--no-edit', 'origin/notes');
    expect(await push(last.id)).toMatch(/true/);
    git(last.dir, 'commit', '-q', '--allow-empty', '-m', 'last');
    git(w.repo, 'push', '-qf', 'origin', 'origin/notes~1:refs/heads/notes');
    git(w.repo, 'fetch', '-q', 'origin');
    theirs('d.md');
    await w.capJson`task verify ${last.id}`;
    const cards = async () =>
      (await w.capJson<{ items: { body: string }[] }>`ask list --state open`).items;
    await until('a card', async () => (await cards()).length > 0);
    expect((await cards()).map((a) => a.body).join()).toContain('somebody pushed to notes');
    expect(there().split('\n')[0]).toBe('d.md');
    expect((w.github?.calls() ?? []).filter((a) => a[1] === 'create')).toEqual([]);
  });
});
