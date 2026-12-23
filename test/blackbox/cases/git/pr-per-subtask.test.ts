// Luke 12/22: a plan can ask for one PR per subtask. Each gets its own draft PR as it passes,
// stacked on the subtask it waits for or based on the default branch, and the top-level task opens
// none on top.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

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
      (await notes(w, t.id)).some((n) => n.includes('opened by Captain, draft'));
    await until('the first two PRs', async () => (await done(a)) && (await done(b)));
    await w.cap`run start ${c.id}`;
    await until('the stacked PR', () => done(c));

    const creates = (w.github?.calls() ?? []).filter((x) => x[0] === 'pr' && x[1] === 'create');
    const by = new Map(creates.map((x) => [flag(x, '--head'), x]));
    expect(creates).toHaveLength(3);
    expect(flag(by.get(`captain/${a.id}`) ?? [], '--base')).toBe('main');
    expect(flag(by.get(`captain/${b.id}`) ?? [], '--base')).toBe('main');
    const stacked = by.get(`captain/${c.id}`) ?? [];
    expect(flag(stacked, '--base')).toBe(`captain/${a.id}`);
    expect(flag(stacked, '--body')).toMatch(/^> Stacked on https:\/\/github\.com\/.+\/pull\/\d/);

    // Each branch holds its own work only; the stacked one also has what it waits for.
    const files = (t: Task) =>
      execFileSync('git', ['-C', w.remote, 'ls-tree', '--name-only', `captain/${t.id}`], {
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
    expect(left?.undo).toContain(`push origin captain/${c.id}`);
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
    git('merge', '-q', '--squash', `origin/captain/${a.id}`);
    git('commit', '-q', '-m', 'A (#1)');
    git('push', '-q', 'origin', 'main');
    const pr = (t: Task, number: number, state: 'OPEN' | 'MERGED') => ({
      repo: 'acme/app',
      number,
      headRef: `captain/${t.id}`,
      state,
    });
    const numbers = new Map(creates.map((x, i) => [flag(x, '--head'), i + 1]));
    const n = (t: Task) => numbers.get(`captain/${t.id}`) ?? 0;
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
    expect(git('diff', '--name-only', 'origin/main', `origin/captain/${c.id}`).trim()).toBe(
      `${c.id}.txt`,
    );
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
      (await notes(w, t.id)).some((n) => n.includes('opened by Captain, draft'));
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
      const files = execFileSync(
        'git',
        ['-C', w.repo, 'ls-tree', '--name-only', `captain/${root.id}`],
        { encoding: 'utf8' },
      );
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
        (await notes(w, t.id)).some((n) => n.includes('opened by Captain, draft')),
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
    as(hub, 'merge', '-q', '--squash', `origin/captain/${a.id}`);
    writeFileSync(join(hub, `${b.id}.txt`), 'from main\n');
    as(hub, 'add', '-A');
    as(hub, 'commit', '-q', '-m', 'A (#1)');
    as(hub, 'push', '-q', 'origin', 'main');
    const pr = (t: Task, number: number, baseRef: string, state: 'OPEN' | 'MERGED') => ({
      repo: 'acme/app',
      number,
      headRef: `captain/${t.id}`,
      baseRef,
      state,
    });
    w.github?.set([pr(a, 1, 'main', 'MERGED'), pr(b, 2, `captain/${a.id}`, 'OPEN')]);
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
        (await notes(w, t.id)).some((n) => n.includes('opened by Captain, draft')),
      );
    await w.cap`run start ${a.id}`;
    await opened(a);
    const hub = join(w.home, '..', 'hub');
    execFileSync('git', ['clone', '-q', w.remote, hub]);
    as(hub, 'checkout', '-q', 'main');
    as(hub, 'merge', '-q', '--squash', `origin/captain/${a.id}`);
    as(hub, 'commit', '-q', '-m', 'A (#1)');
    as(hub, 'push', '-q', 'origin', 'main');
    w.github?.set([
      {
        repo: 'acme/app',
        number: 1,
        headRef: `captain/${a.id}`,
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

  // On GitHub nothing stops it: the upper PR says "merged", and main never gets its work.
  test('two stacked PRs merged before anyone looked: the upper one gets another PR', async () => {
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
        (await notes(w, t.id)).some((n) => n.includes('opened by Captain, draft')),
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
      const headSha = git('rev-parse', `origin/captain/${t.id}`);
      git('checkout', '-q', into);
      git('merge', '-q', '--squash', `origin/captain/${t.id}`);
      git('commit', '-q', '-m', t.title);
      git('push', '-q', 'origin', into);
      return {
        headRef: `captain/${t.id}`,
        baseRef: into,
        headSha,
        mergeSha: git('rev-parse', 'HEAD'),
      };
    };
    const merged = [squash(a, 'main'), squash(b, `captain/${a.id}`)];
    w.github?.set(
      merged.map((m, i) => ({ repo: 'acme/app', number: i + 1, state: 'MERGED' as const, ...m })),
    );
    await w.capJson`source poll gh-mine`;
    const creates = () =>
      (w.github?.calls() ?? []).filter((x) => x[0] === 'pr' && x[1] === 'create');
    await until('another PR', () => Promise.resolve(creates().length === 3));
    const again = creates()[2] ?? [];
    expect(flag(again, '--head')).toBe(`captain/${b.id}`);
    expect(flag(again, '--base')).toBe('main');
    expect(flag(again, '--title')).toBe(`work on ${b.id}`);
    git('fetch', '-q');
    expect(git('diff', '--name-only', 'origin/main', `origin/captain/${b.id}`)).toBe(`${b.id}.txt`);
    expect((await notes(w, b.id)).some((n) => n.includes('is not on main'))).toBe(true);
  });
});
