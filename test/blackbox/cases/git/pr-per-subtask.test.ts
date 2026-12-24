// Luke 12/22: a plan can ask for one PR per subtask. Each gets its own draft PR as it passes,
// stacked on the subtask it waits for or based on the default branch, and the top-level task opens
// none on top.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { branchOf, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const notes = async (w: World, id: string) =>
  (await w.capJson<{ items: { text: string }[] }>`task history ${id}`).items.map((i) => i.text);

async function until(what: string, fn: () => Promise<boolean>, ms = 90_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const flag = (args: readonly string[], name: string) => args[args.indexOf(name) + 1] ?? '';

describe.skipIf(!realDaemonAvailable())('one PR per subtask', { timeout: 180_000 }, () => {
  test('two independent subtasks and one stacked: three draft PRs, none for the whole', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
    });
    const { task: root } = await w.capJson<{ task: Task }>`task new Root --phase draft`;
    const { task: chosen } = await w.capJson<{
      task: Task;
    }>`task set ${root.id} --pr-per-subtask --expect-version ${root.version}`;
    expect(chosen.prPerSubtask).toBe(true);
    const sub = async (title: string) =>
      (
        await w.capJson<{
          task: Task;
        }>`task new ${title} --parent ${root.id} --brief go --acceptance ok`
      ).task;
    const [a, b, c] = [await sub('A'), await sub('B'), await sub('C')];
    await w.capJson`task block ${a.id} ${c.id}`;
    const plan = await w.capJson<{ markdown: string }>`plan show ${root.id}`;
    expect(plan.markdown).toContain('One draft PR per task below');

    const { task: now } = await w.capJson<{ task: Task }>`task get ${root.id}`;
    await w.capJson`plan approve ${root.id} --expect-version ${now.version}`;
    for (const t of [a, b]) {
      const live = (await w.capJson<{ task: { currentRunId: string | null } }>`task get ${t.id}`)
        .task.currentRunId;
      if (live === null) await w.cap`run start ${t.id}`;
    }
    const done = async (t: Task) =>
      (await notes(w, t.id)).some((n) => n.includes('opened by Quoll, draft'));
    await until('the first two PRs', async () => (await done(a)) && (await done(b)));
    await w.cap`run start ${c.id}`;
    await until('the stacked PR', () => done(c));

    const creates = (w.github?.calls() ?? []).filter((x) => x[0] === 'pr' && x[1] === 'create');
    const by = new Map(creates.map((x) => [flag(x, '--head'), x]));
    expect(creates).toHaveLength(3);
    expect(flag(by.get(branchOf(a)) ?? [], '--base')).toBe('main');
    expect(flag(by.get(branchOf(b)) ?? [], '--base')).toBe('main');
    const stacked = by.get(branchOf(c)) ?? [];
    expect(flag(stacked, '--base')).toBe(branchOf(a));
    expect(flag(stacked, '--body')).toMatch(/^> Stacked on https:\/\/github\.com\/.+\/pull\/\d/);

    // Each branch holds its own work only; the stacked one also has what it waits for.
    const files = (t: Task) =>
      execFileSync('git', ['-C', w.remote, 'ls-tree', '--name-only', branchOf(t)], {
        encoding: 'utf8',
      })
        .split('\n')
        .filter((f) => f.startsWith('t_'))
        .sort();
    expect(files(a)).toEqual([`${a.id}.txt`]);
    expect(files(b)).toEqual([`${b.id}.txt`]);
    expect(files(c)).toEqual([`${a.id}.txt`, `${c.id}.txt`].sort());

    // The whole is checked on the top-level task's branch, which stays local and gets no PR.
    await until('its subtasks to be done', async () => {
      const { nodes } = await w.capJson<{ nodes: Task[] }>`task tree ${root.id}`;
      return nodes.every((n) => n.id === root.id || n.intent === 'done');
    });
    const intent = (await w.capJson<{ task: Task }>`task get ${root.id}`).task.intent;
    if (intent !== 'done') await w.cap`task verify ${root.id}`;
    await until('the top-level task to say it opens none', async () =>
      (await notes(w, root.id)).some((n) => n.includes('No PR for this task itself')),
    );
    expect((w.github?.calls() ?? []).filter((x) => x[1] === 'create')).toHaveLength(3);
    const heads = execFileSync('git', ['ls-remote', '--heads', w.remote], { encoding: 'utf8' });
    expect(heads).not.toContain(root.id);

    // Cancelling A would leave its commits in C's PR (exploratory MR31): said, with the way out.
    const cancelling = async (t: Task) => {
      const v = String((await w.capJson<{ task: Task }>`task get ${t.id}`).task.version);
      const args = ['task', 'set', t.id, '--intent', 'cancelled', '--expect-version', v];
      const out = await w.capArgv([...args, '--dry-run', '--json']);
      return (JSON.parse(out.stdout) as { data: { stillShips?: { taskId: string; undo: string } } })
        .data.stillShips;
    };
    const left = await cancelling(a);
    expect(left?.taskId).toBe(c.id);
    expect(left?.undo).toContain(`push origin ${branchOf(c)}`);
    expect(await cancelling(b)).toBeUndefined();

    // A's PR is squashed into main: C's PR gets main merged in and goes against it.
    const hub = join(w.home, '..', 'hub');
    const git = (...args: string[]) =>
      execFileSync(
        'git',
        ['-C', hub, '-c', 'user.name=hub', '-c', 'user.email=hub@example.com', ...args],
        { encoding: 'utf8' },
      );
    execFileSync('git', ['clone', '-q', w.remote, hub]);
    git('checkout', '-q', 'main');
    git('merge', '-q', '--squash', `origin/${branchOf(a)}`);
    git('commit', '-q', '-m', 'A (#1)');
    git('push', '-q', 'origin', 'main');
    const pr = (t: Task, number: number, state: 'OPEN' | 'MERGED') => ({
      repo: 'acme/app',
      number,
      headRef: branchOf(t),
      state,
    });
    const numbers = new Map(creates.map((x, i) => [flag(x, '--head'), i + 1]));
    const n = (t: Task) => numbers.get(branchOf(t)) ?? 0;
    await w.capJson`source add gh-mine --kind github-pr`;
    w.github?.set([]);
    await w.capJson`source poll gh-mine`;
    // Merged before any poll saw it open (Mac mini 12/22): it is asked for by name.
    w.github?.set([pr(a, n(a), 'MERGED'), pr(b, n(b), 'OPEN'), pr(c, n(c), 'OPEN')]);
    await w.capJson`source poll gh-mine`;
    await until('the stacked PR to follow', async () =>
      (await notes(w, c.id)).some((x) => x.includes('The PR below was merged')),
    );
    expect(await cancelling(a)).toBeUndefined();
    // Deleting leaves an open PR on GitHub, and nothing here points to it then: said before.
    const leaves = async (t: Task) =>
      (await w.capJson<{ openPrs: string[] }>`task delete ${t.id} --dry-run`).openPrs;
    expect(await leaves(a)).toEqual([]);
    expect(await leaves(b)).toEqual([expect.stringMatching(new RegExp(`/pull/${n(b)}$`))]);
    expect(await leaves(root)).toHaveLength(2);
    const edits = (w.github?.calls() ?? []).filter((x) => x[2] === 'PATCH');
    expect(edits).toHaveLength(1);
    expect(edits[0]?.[3]).toBe(`repos/acme/app/pulls/${n(c)}`);
    expect(flag(edits[0] ?? [], '-f')).toBe('base=main');
    git('fetch', '-q');
    expect(git('diff', '--name-only', 'origin/main', `origin/${branchOf(c)}`).trim()).toBe(
      `${c.id}.txt`,
    );
  });

  // Luke 12/24: a plan in layers had to give up its PRs, or stay flat to keep them.
  test('tasks inside parts have their own PRs, stacked across the parts', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new Root --phase approved --brief go --acceptance ok --pr-per-subtask`;
    const under = async (title: string, parent: Task, ...more: string[]) => {
      const args = ['task', 'new', title, '--parent', parent.id, '--phase', 'approved'];
      const text = ['--brief', 'go', '--acceptance', 'ok', '--json'];
      const out = await w.capArgv([...args, ...text, ...more]);
      return (JSON.parse(out.stdout) as { data: { task: Task } }).data.task;
    };
    const build = await under('Build', root, '--pr-per-subtask');
    const check = await under('Check', root, '--pr-per-subtask');
    const a = await under('A', build);
    const b = await under('B', build);
    const c = await under('C', check);
    await w.capJson`task block ${a.id} ${b.id}`;
    await w.capJson`task block ${a.id} ${c.id}`;
    const opened = async (t: Task) =>
      (await notes(w, t.id)).some((n) => n.includes('opened by Quoll, draft'));
    for (const t of [a, b, c]) {
      await w.cap`run start ${t.id}`;
      await until(`the PR of ${t.title}`, () => opened(t));
    }
    const intent = async (t: Task) =>
      (await w.capJson<{ task: Task }>`task get ${t.id}`).task.intent;
    for (const t of [build, check, root]) {
      await until(`${t.title} to be checked`, async () => {
        const now = await intent(t);
        if (now === 'todo') await w.cap`task verify ${t.id}`;
        return now === 'done';
      });
    }
    await until('the top-level task to say it opens none', async () =>
      (await notes(w, root.id)).some((n) => n.includes('No PR for this task itself')),
    );

    const creates = (w.github?.calls() ?? []).filter((x) => x[0] === 'pr' && x[1] === 'create');
    const base = new Map(creates.map((x) => [flag(x, '--head'), flag(x, '--base')]));
    expect(base).toEqual(
      new Map([
        [branchOf(a), 'main'],
        [branchOf(b), branchOf(a)],
        [branchOf(c), branchOf(a)],
      ]),
    );
    const heads = execFileSync('git', ['ls-remote', '--heads', w.remote], { encoding: 'utf8' });
    for (const t of [root, build, check]) expect(heads).not.toContain(t.id);
    const { items: asks } = await w.capJson<{ items: { body: string }[] }>`ask list`;
    expect(asks.map((x) => x.body)).toEqual([]);
  });

  // Exploratory 12/23: the card told the person to order two subtasks that were in order, and to
  // merge the upper one's work into the lower one's PR.
  test('the lower of two stacked subtasks changes: the upper one takes it in', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new Root --phase approved --brief go --acceptance ok --pr-per-subtask`;
    const sub = async (title: string) =>
      (
        await w.capJson<{
          task: Task;
        }>`task new ${title} --parent ${root.id} --phase approved --brief go --acceptance ok`
      ).task;
    const [a, b] = [await sub('A'), await sub('B')];
    await w.capJson`task block ${a.id} ${b.id}`;
    const opened = async (t: Task) =>
      (await notes(w, t.id)).some((n) => n.includes('opened by Quoll, draft'));
    for (const t of [a, b]) {
      await w.cap`run start ${t.id}`;
      await until(`the PR of ${t.title}`, () => opened(t));
    }
    const git = (t: Task, ...args: string[]) =>
      execFileSync('git', ['-C', join(w.home, 'worktrees', t.id), ...args], { encoding: 'utf8' });
    const both = async (t: Task) => {
      const { task } = await w.capJson<{ task: Task }>`task get ${t.id}`;
      await w.capJson`task set ${t.id} --intent todo --expect-version ${task.version}`;
      const file = join(w.home, 'worktrees', t.id, 'same.txt');
      writeFileSync(file, `from ${t.title}\n`);
      git(t, 'add', '-A');
      git(t, '-c', 'user.name=w', '-c', 'user.email=w@example.com', 'commit', '-qm', 'more');
      const { task: now } = await w.capJson<{ task: Task }>`task get ${t.id}`;
      await w.capJson`task set ${t.id} --intent done --expect-version ${now.version}`;
    };
    await both(b);
    await until('the upper one to be merged', () => {
      const files = execFileSync('git', ['-C', w.repo, 'ls-tree', '--name-only', branchOf(root)], {
        encoding: 'utf8',
      });
      return Promise.resolve(files.includes('same.txt'));
    });
    await both(a);
    await until('the upper one to go back to its agent', async () =>
      (await notes(w, b.id)).some((n) => n.includes('sent back to a worker')),
    );
    const { items } = await w.capJson<{ items: { body: string }[] }>`ask list --state open`;
    expect(items.filter((i) => i.body.includes('Pick which goes first'))).toEqual([]);
  });

  // Real use 12/23: the upper PR stayed against the merged branch, was merged there, and its work
  // never reached main.
  test('a stacked PR whose agent had to resolve a conflict goes against main then', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new Root --phase approved --brief go --acceptance ok --pr-per-subtask`;
    const sub = async (title: string) =>
      (
        await w.capJson<{
          task: Task;
        }>`task new ${title} --parent ${root.id} --phase approved --brief go --acceptance ok`
      ).task;
    const [a, b] = [await sub('A'), await sub('B')];
    await w.capJson`task block ${a.id} ${b.id}`;
    for (const t of [a, b]) {
      await w.cap`run start ${t.id}`;
      await until(`the PR of ${t.title}`, async () =>
        (await notes(w, t.id)).some((n) => n.includes('opened by Quoll, draft')),
      );
    }
    await w.capJson`source add gh-mine --kind github-pr`;
    await w.capJson`source poll gh-mine`;
    const hub = join(w.home, '..', 'hub');
    const as = (dir: string, ...args: string[]) =>
      execFileSync(
        'git',
        ['-C', dir, '-c', 'user.name=hub', '-c', 'user.email=hub@example.com', ...args],
        { encoding: 'utf8' },
      );
    // Main has another file of the same name as B's.
    execFileSync('git', ['clone', '-q', w.remote, hub]);
    as(hub, 'checkout', '-q', 'main');
    as(hub, 'merge', '-q', '--squash', `origin/${branchOf(a)}`);
    writeFileSync(join(hub, `${b.id}.txt`), 'from main\n');
    as(hub, 'add', '-A');
    as(hub, 'commit', '-q', '-m', 'A (#1)');
    as(hub, 'push', '-q', 'origin', 'main');
    const pr = (t: Task, number: number, baseRef: string, state: 'OPEN' | 'MERGED') => ({
      repo: 'acme/app',
      number,
      headRef: branchOf(t),
      baseRef,
      state,
    });
    w.github?.set([pr(a, 1, 'main', 'MERGED'), pr(b, 2, branchOf(a), 'OPEN')]);
    await w.capJson`source poll gh-mine`;
    // The stand-in agent looks at its files and does nothing; the merge is made here.
    await until('the agent to have the conflict', async () => {
      const all = await notes(w, b.id);
      const sent = all.findIndex((n) => n.includes('the PR below it was merged, and it conflicts'));
      return sent !== -1 && all.slice(sent).some((n) => n.includes('found:'));
    });
    const patches = () =>
      (w.github?.calls() ?? []).filter((x) => x[2] === 'PATCH' && x.includes('base=main'));
    expect(patches()).toEqual([]);
    const tree = join(w.home, 'worktrees', b.id);
    as(tree, 'fetch', '-q', 'origin', 'main');
    as(tree, 'merge', '-q', '-X', 'ours', '--no-edit', 'origin/main');
    const { task: now } = await w.capJson<{ task: Task }>`task get ${b.id}`;
    await w.capJson`task set ${b.id} --intent done --expect-version ${now.version}`;
    await until('its PR to go against main', () => Promise.resolve(patches().length > 0));
    expect(patches()[0]?.[3]).toBe('repos/acme/app/pulls/2');
  });

  // Real Claude 12/23: B had taken A's squash merge in, and C was refused for a conflict with A's
  // old commits until its leader dropped the order.
  test('a subtask that waits for a merged one and an open one starts from main and the open one', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new Root --phase approved --brief go --acceptance ok --pr-per-subtask`;
    const sub = async (title: string) =>
      (
        await w.capJson<{
          task: Task;
        }>`task new ${title} --parent ${root.id} --phase approved --brief go --acceptance ok`
      ).task;
    const [a, b, c] = [await sub('A'), await sub('B'), await sub('C')];
    await w.capJson`task block ${a.id} ${c.id}`;
    await w.capJson`task block ${b.id} ${c.id}`;
    const as = (dir: string, ...args: string[]) =>
      execFileSync(
        'git',
        ['-C', dir, '-c', 'user.name=hub', '-c', 'user.email=hub@example.com', ...args],
        { encoding: 'utf8' },
      );
    const opened = (t: Task) =>
      until(`the PR of ${t.title}`, async () =>
        (await notes(w, t.id)).some((n) => n.includes('opened by Quoll, draft')),
      );
    await w.cap`run start ${a.id}`;
    await opened(a);
    const hub = join(w.home, '..', 'hub');
    execFileSync('git', ['clone', '-q', w.remote, hub]);
    as(hub, 'checkout', '-q', 'main');
    as(hub, 'merge', '-q', '--squash', `origin/${branchOf(a)}`);
    as(hub, 'commit', '-q', '-m', 'A (#1)');
    as(hub, 'push', '-q', 'origin', 'main');
    w.github?.set([
      {
        repo: 'acme/app',
        number: 1,
        headRef: branchOf(a),
        baseRef: 'main',
        state: 'MERGED',
      },
    ]);
    // B starts from the new main and changes the lines A wrote.
    await w.cap`run start ${b.id}`;
    await opened(b);
    const tree = join(w.home, 'worktrees', b.id);
    writeFileSync(join(tree, `${a.id}.txt`), 'changed by B\n');
    as(tree, 'commit', '-q', '-am', 'change what A wrote');

    await w.cap`run start ${c.id}`;
    await until('C to say what it found', async () =>
      (await notes(w, c.id)).some(
        (n) => n.includes('found:') && n.includes(a.id) && n.includes(b.id),
      ),
    );
    const got = execFileSync(
      'git',
      ['-C', join(w.home, 'worktrees', c.id), 'show', `HEAD:${a.id}.txt`],
      { encoding: 'utf8' },
    );
    expect(got).toBe('changed by B\n');
  });

  /** Subtasks stacked on each other, each with its PR open, and a clone to merge them in. */
  const stackOf = async (titles: string[], env: Record<string, string> = {}) => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1', ...env },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new Root --phase approved --brief go --acceptance ok --pr-per-subtask`;
    const sub = async (title: string) =>
      (
        await w.capJson<{
          task: Task;
        }>`task new ${title} --parent ${root.id} --phase approved --brief go --acceptance ok`
      ).task;
    const tasks: Task[] = [];
    for (const title of titles) {
      const t = await sub(title);
      const below = tasks.at(-1);
      if (below !== undefined) await w.capJson`task block ${below.id} ${t.id}`;
      tasks.push(t);
    }
    for (const t of tasks) {
      await w.cap`run start ${t.id}`;
      await until(`the PR of ${t.title}`, async () =>
        (await notes(w, t.id)).some((n) => n.includes('opened by Quoll, draft')),
      );
    }
    await w.capJson`source add gh-mine --kind github-pr`;
    await w.capJson`source poll gh-mine`;
    const hub = join(w.home, '..', 'hub');
    execFileSync('git', ['clone', '-q', w.remote, hub]);
    const git = (...args: string[]) =>
      execFileSync(
        'git',
        ['-C', hub, '-c', 'user.name=hub', '-c', 'user.email=hub@example.com', ...args],
        { encoding: 'utf8' },
      ).trim();
    const squash = (t: Task, into: string) => {
      const headSha = git('rev-parse', `origin/${branchOf(t)}`);
      git('checkout', '-q', into);
      git('merge', '-q', '--squash', `origin/${branchOf(t)}`);
      git('commit', '-q', '-m', t.title);
      git('push', '-q', 'origin', into);
      return {
        headRef: branchOf(t),
        baseRef: into,
        headSha,
        mergeSha: git('rev-parse', 'HEAD'),
      };
    };
    return { w, tasks, git, squash };
  };

  /** The same, their PRs squashed bottom up before the daemon looks. */
  const mergedInARow = async (...titles: string[]) => {
    const { w, tasks, git, squash } = await stackOf(titles);
    const merged = tasks.map((t, i) => {
      const below = tasks[i - 1];
      return squash(t, below === undefined ? 'main' : branchOf(below));
    });
    w.github?.set(
      merged.map((m, i) => ({ repo: 'acme/app', number: i + 1, state: 'MERGED' as const, ...m })),
    );
    await w.capJson`source poll gh-mine`;
    const creates = () =>
      (w.github?.calls() ?? []).filter((x) => x[0] === 'pr' && x[1] === 'create');
    await until('another PR', () => Promise.resolve(creates().length > tasks.length));
    return { w, tasks, git, creates };
  };

  // On GitHub nothing stops it: the upper PR says "merged", and main never gets its work.
  test('two stacked PRs merged before anyone looked: the upper one gets another PR', async () => {
    const { w, tasks, git, creates } = await mergedInARow('A', 'B');
    const [, b] = tasks;
    if (b === undefined) throw new Error('no second task');
    const again = creates()[2] ?? [];
    expect(flag(again, '--head')).toBe(branchOf(b));
    expect(flag(again, '--base')).toBe('main');
    expect(flag(again, '--title')).toBe(`work on ${b.id}`);
    git('fetch', '-q');
    expect(git('diff', '--name-only', 'origin/main', `origin/${branchOf(b)}`)).toBe(`${b.id}.txt`);
    expect((await notes(w, b.id)).some((n) => n.includes('is not on main'))).toBe(true);
  });

  // It started in the seconds before that other PR was there, without the work (exploratory, 12/24).
  test('a task that waits for the upper one waits for that other PR', async () => {
    const { w, tasks, git, squash } = await stackOf(['A', 'B'], { CAPTAIN_SCHEDULER: '1' });
    const [a, b] = tasks;
    if (a === undefined || b === undefined) throw new Error('no two tasks');
    const { task: then } = await w.capJson<{
      task: Task;
    }>`task new Then --phase approved --brief go --acceptance ok --yes`;
    await w.capJson`task block ${b.id} ${then.id} --until-merged`;
    const pr = (number: number, merged: ReturnType<typeof squash>) => ({
      repo: 'acme/app',
      number,
      state: 'MERGED' as const,
      ...merged,
    });
    const both = [pr(1, squash(a, 'main')), pr(2, squash(b, branchOf(a)))];
    w.github?.set(both);
    await w.capJson`source poll gh-mine`;
    await until('another PR', async () =>
      (await notes(w, b.id)).some((n) => n.includes('PR attached') && n.includes('/pull/3')),
    );
    const started = async () =>
      (
        await w.capJson<{
          task: { currentRunId: string | null; intent: string };
        }>`task get ${then.id}`
      ).task;
    // Longer than the scheduler takes to start what is ready.
    await new Promise((r) => setTimeout(r, 2000));
    expect(await started()).toMatchObject({ currentRunId: null, intent: 'todo' });
    git('fetch', '-q');
    w.github?.set([...both, pr(3, squash(b, 'main'))]);
    await w.capJson`source poll gh-mine`;
    await until('the waiting task to be done', async () => (await started()).intent === 'done');
    const names = ['ls-tree', '--name-only', branchOf(then)];
    const has = execFileSync('git', ['-C', w.repo, ...names], { encoding: 'utf8' }).split('\n');
    expect(has).toEqual(expect.arrayContaining([`${a.id}.txt`, `${b.id}.txt`]));
  });

  // Real Claude 12/24: the second got one with the work of both, the third the same once more.
  test('three stacked PRs merged before anyone looked: one new PR for the upper two', async () => {
    const { w, tasks, git, creates } = await mergedInARow('A', 'B', 'C');
    const [, b, c] = tasks;
    if (b === undefined || c === undefined) throw new Error('no third task');
    await until('C to say where its work is', async () =>
      (await notes(w, c.id)).some((n) => n.includes('needs no PR of its own')),
    );
    expect(creates()).toHaveLength(4);
    const again = creates()[3] ?? [];
    expect(flag(again, '--head')).toBe(branchOf(b));
    expect(flag(again, '--base')).toBe('main');
    git('fetch', '-q');
    expect(git('diff', '--name-only', 'origin/main', `origin/${branchOf(b)}`).split('\n')).toEqual(
      [`${b.id}.txt`, `${c.id}.txt`].sort(),
    );
  });

  // The upper one was brought onto main, and the files of the two below dropped out of it as if
  // they were there (random test, 12/24).
  test('the middle one of three stacked PRs is merged first: the upper one keeps the work below', async () => {
    const { w, tasks, git, squash } = await stackOf(['A', 'B', 'C']);
    const [a, b, c] = tasks;
    if (a === undefined || b === undefined || c === undefined) throw new Error('no third task');
    const pr = (t: Task, number: number, baseRef: string) => ({
      repo: 'acme/app',
      number,
      state: 'OPEN' as const,
      headRef: branchOf(t),
      baseRef,
      headSha: git('rev-parse', `origin/${branchOf(t)}`),
    });
    const middle = { ...pr(b, 2, branchOf(a)), state: 'MERGED' as const };
    const two = { ...middle, ...squash(b, branchOf(a)) };
    git('fetch', '-q');
    w.github?.set([pr(a, 1, 'main'), two, pr(c, 3, branchOf(b))]);
    await w.capJson`source poll gh-mine`;
    const follows = (into: string) =>
      until(`C to go against ${into}`, async () =>
        (await notes(w, c.id)).some((n) => n.includes(`now has ${into} merged in`)),
      );
    await follows(branchOf(a));
    const bases = () =>
      (w.github?.calls() ?? []).filter((x) => x[2] === 'PATCH').map((x) => flag(x, '-f'));
    expect(bases()).toEqual([`base=${branchOf(a)}`]);
    const adds = (from: string) => {
      git('fetch', '-q');
      return git('diff', '--name-status', from, `origin/${branchOf(c)}`);
    };
    expect(adds(`origin/${branchOf(a)}`)).toBe(`A\t${c.id}.txt`);

    // Then the lowest one lands with both, and the upper one follows it to main.
    const one = { ...pr(a, 1, 'main'), state: 'MERGED' as const, ...squash(a, 'main') };
    w.github?.set([one, two, pr(c, 3, branchOf(a))]);
    await w.capJson`source poll gh-mine`;
    await follows('main');
    expect(bases().at(-1)).toBe('base=main');
    expect(adds('origin/main')).toBe(`A\t${c.id}.txt`);
  });

  // GitHub says "merged" for it too, and the work reaches nobody (random test, 12/24).
  test('a stacked PR merged into a branch whose PR was closed: the person hears of it', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new Root --phase approved --brief go --acceptance ok --pr-per-subtask`;
    const sub = async (title: string) =>
      (
        await w.capJson<{
          task: Task;
        }>`task new ${title} --parent ${root.id} --phase approved --brief go --acceptance ok`
      ).task;
    const [a, b] = [await sub('A'), await sub('B')];
    await w.capJson`task block ${a.id} ${b.id}`;
    for (const t of [a, b]) {
      await w.cap`run start ${t.id}`;
      await until(`the PR of ${t.title}`, async () =>
        (await notes(w, t.id)).some((n) => n.includes('opened by Quoll, draft')),
      );
    }
    await w.capJson`source add gh-mine --kind github-pr`;
    await w.capJson`source poll gh-mine`;
    const hub = join(w.home, '..', 'hub');
    execFileSync('git', ['clone', '-q', w.remote, hub]);
    const git = (...args: string[]) =>
      execFileSync(
        'git',
        ['-C', hub, '-c', 'user.name=hub', '-c', 'user.email=hub@example.com', ...args],
        { encoding: 'utf8' },
      ).trim();
    const [lower, upper] = [branchOf(a), branchOf(b)];
    const headOf = (branch: string) => git('rev-parse', `origin/${branch}`);
    const pr = (number: number, headRef: string, baseRef: string) => ({
      repo: 'acme/app',
      number,
      headRef,
      baseRef,
      headSha: headOf(headRef),
    });
    const [one, two] = [pr(1, lower, 'main'), pr(2, upper, lower)];
    git('checkout', '-q', lower);
    git('merge', '-q', '--no-ff', '--no-edit', `origin/${upper}`);
    git('push', '-q', 'origin', lower);
    w.github?.set([
      { ...one, state: 'CLOSED' as const },
      { ...two, state: 'MERGED' as const, mergeSha: git('rev-parse', 'HEAD') },
    ]);
    await w.capJson`source poll gh-mine`;
    const cards = async () =>
      (
        await w.capJson<{ items: { taskId: string; body: string }[] }>`ask list --state open`
      ).items.filter((x) => x.taskId === b.id && x.body.includes('whose own PR was closed'));
    await until('the card', async () => (await cards()).length > 0);
    expect((await cards())[0]?.body).toContain('https://github.com/acme/app/pull/1');
    const creates = (w.github?.calls() ?? []).filter((x) => x[0] === 'pr' && x[1] === 'create');
    expect(creates).toHaveLength(2);
  });
});
