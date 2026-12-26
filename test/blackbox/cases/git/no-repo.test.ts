// Luke 12/17: a task need not be code ("一个 task 不一定是写代码的"). A tree marked noRepo runs in
// one plain directory with no git, and where a tree works is settled before it can run: a
// workspace of repositories refuses runnable work that names neither a repository nor noRepo,
// instead of failing when the first agent starts (§15.2).
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

const made: string[] = [];
afterEach(async () => {
  await closeAllWorlds();
  for (const d of made.splice(0)) rmSync(d, { recursive: true, force: true });
});

const ident = {
  GIT_AUTHOR_NAME: 't',
  GIT_AUTHOR_EMAIL: 't@example.com',
  GIT_COMMITTER_NAME: 't',
  GIT_COMMITTER_EMAIL: 't@example.com',
};
const git = (cwd: string, ...args: string[]) =>
  execFileSync('git', args, { cwd, stdio: 'pipe', env: { ...process.env, ...ident } })
    .toString()
    .trim();

/** Two repositories and a plain folder, like Luke's ~/repos. */
function workspace(): string {
  const ws = realpathSync(mkdtempSync('/tmp/cpt-bb-norepo-'));
  made.push(ws);
  for (const name of ['alpha', 'beta']) {
    const dir = join(ws, name);
    execFileSync('mkdir', [dir]);
    git(dir, 'init', '-q', '-b', 'main');
    writeFileSync(join(dir, 'README.md'), `# ${name}\n`);
    git(dir, 'add', '-A');
    git(dir, 'commit', '-q', '-m', 'initial');
  }
  execFileSync('mkdir', [join(ws, 'notes')]);
  return ws;
}

async function waitFor(what: string, check: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await check())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const notes = async (w: World, id: string) =>
  (await w.capJson<{ items: { type: string; text?: string }[] }>`task history ${id}`).items
    .map((i) => i.text ?? '')
    .filter((t) => t.includes('found:'));

describe.skipIf(!realDaemonAvailable())('tasks without a repository', { timeout: 120_000 }, () => {
  test('the place is settled at create/approve; a noRepo tree runs in one plain directory', async () => {
    const ws = workspace();
    const w = await world({
      agents: { worker: 'write-report', verifier: 'verify-pass' },
      env: { CAPTAIN_WORKSPACE: ws, CAPTAIN_AUTO_VERIFY: '1' },
    });

    const repos = await w.capJson<{ workspaceIsRepo: boolean; repos: string[] }>`repos`;
    expect(repos).toMatchObject({ workspaceIsRepo: false, repos: ['alpha', 'beta'] });

    // Runnable work with no place is refused now, with the fix in the message.
    const bad = await w.cap`task new ${'Somewhere'} --json`;
    expect(bad.code).not.toBe(0);
    expect(bad.stdout + bad.stderr).toContain('--no-repo');

    // A draft may wait for it; approval may not.
    const { task: draft } = await w.capJson<{
      task: Task;
    }>`task new ${'Compare CI providers'} --phase draft`;
    const kids: Task[] = [];
    for (const title of ['Collect facts', 'Write summary']) {
      kids.push(
        (
          await w.capJson<{
            task: Task;
          }>`task new ${title} --parent ${draft.id} --brief ${'b'} --acceptance ${'a file'}`
        ).task,
      );
    }
    const [first, second] = kids;
    if (first === undefined || second === undefined) throw new Error('fixture');
    await w.capJson`task block ${first.id} ${second.id}`;
    const refused = await w.cap`plan approve ${draft.id} --expect-version ${draft.version} --json`;
    expect(refused.code).not.toBe(0);
    expect(refused.stdout + refused.stderr).toContain(`capi task set ${draft.id} --repo`);

    const { task: root } = await w.capJson<{
      task: Task;
    }>`task set ${draft.id} --no-repo --expect-version ${draft.version}`;
    expect(root).toMatchObject({ noRepo: true, repo: null });
    await w.capJson`plan approve ${root.id} --expect-version ${root.version}`;

    // First subtask: runs in the tree's directory, no git, the plain-directory prompt.
    // Rust (#252, Luke 12/19): the person's workspace, Artifacts/<title>-<id tail>, kept on delete.
    const dir = join(ws, 'Artifacts', `Compare-CI-providers-${root.id.slice(-8)}`);
    const { run } = await w.capJson<{ run: Run }>`run start ${first.id}`;
    const intent = async (id: string) =>
      (await w.capJson<{ task: Task }>`task get ${id}`).task.intent;
    await waitFor('first subtask done', async () => (await intent(first.id)) === 'done');
    expect(readFileSync(join(dir, `${first.id}.md`), 'utf8')).toContain(first.id);
    const start = w.agentLog().find((e) => e.t === 'start' && e['runId'] === run.id);
    expect(start?.['cwd']).toBe(dir);
    expect(JSON.stringify(start?.['args'])).toContain('works in no repository');
    expect(await notes(w, first.id)).toEqual([expect.stringContaining('git: no')]);

    // No worktree, branch or commits, in either repository.
    const commits = await w.capJson<{ branch: string | null }>`task commits ${first.id}`;
    expect(commits.branch).toBeNull();
    for (const name of ['alpha', 'beta']) {
      expect(git(join(ws, name), 'branch', '--list', 'quoll/*')).toBe('');
    }

    // The second subtask shares the directory: it finds the first one's report.
    await w.capJson`run start ${second.id}`;
    await waitFor('second subtask done', async () => (await intent(second.id)) === 'done');
    expect(await notes(w, second.id)).toEqual([expect.stringContaining(`${first.id}.md`)]);

    // The code views read the directory; there is no diff.
    const tree = await w.capJson<{ files: string[] }>`code tree --task-id ${root.id}`;
    expect(tree.files).toEqual([`${first.id}.md`, `${second.id}.md`].sort());
    const diff = await w.capJson<{ view: string; note: string }>`code diff ${root.id}`;
    expect(diff.view).toBe('none');
    // #262: it says where the files are (the TUI shows that directory and its files).
    expect(diff.note).toContain(dir);
    const found = await w.capJson<{
      items: { path: string }[];
    }>`code search ${'report from'} --task-id ${root.id}`;
    expect(found.items).toHaveLength(2);

    // Its files are the only copy of the work: delete keeps them unless forced.
    await w.cap`run stop ${run.id} --yes`;
    for (const r of (await w.capJson<{ items: Run[] }>`run list --task-id ${second.id}`).items) {
      await w.cap`run stop ${r.id} --yes`;
    }
    const dry = await w.capJson<{
      repo: string | null;
      dir: string | null;
    }>`task delete ${root.id} --dry-run`;
    expect(dry).toMatchObject({ repo: null, dir });
    // The folder is the person's: the task goes, the files stay.
    const deleted = await w.cap`task delete ${root.id} --yes --json`;
    expect(deleted.code).toBe(0);
    expect(readFileSync(join(dir, `${first.id}.md`), 'utf8')).toContain(first.id);
    expect((await checkInvariants(w)).violations).toEqual([]);
  });

  // Exploratory test 12/26: they share one folder, so a neighbour's file read as tampering with the
  // check, and three subtasks at once left two cards that said "void".
  test('subtasks that work at the same time do not void each other’s checks', async () => {
    const ws = workspace();
    const slow = join(ws, 'slow-pass.yaml');
    writeFileSync(
      slow,
      "- sleep: 6s\n- sh: capi verdict record --result pass --passed 1 --total 1 --summary 'all hold' --json\n- stop: 'Done.'\n",
    );
    const w = await world({
      agents: { worker: 'write-report', verifier: slow },
      env: { CAPTAIN_WORKSPACE: ws, CAPTAIN_AUTO_VERIFY: '1' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new ${'Plan a trip'} --no-repo --phase draft`;
    const kids: string[] = [];
    for (const title of ['Route', 'Budget', 'Hotels']) {
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${title} --parent ${root.id} --brief ${'b'} --acceptance ${'a file'}`;
      kids.push(task.id);
    }
    await w.capJson`plan approve ${root.id} --expect-version ${root.version}`;
    const checking = async (id: string) =>
      (await w.capJson<{ items: Run[] }>`run list --task-id ${id}`).items.some(
        (r) => r.role === 'verifier',
      );
    for (const id of kids) {
      await w.capJson`run start ${id}`;
      await waitFor('its check to begin', () => checking(id));
    }
    const over = async (id: string) =>
      (await w.capJson<{ task: Task }>`task get ${id}`).task.intent === 'done' ||
      (await w.capJson<{ items: Ask[] }>`ask list --state open --task-id ${id}`).items.length > 0;
    for (const id of kids) await waitFor('its check to end', () => over(id));
    expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
  });

  test('delete --dry-run names the repository a tree works in (#183)', async () => {
    const ws = workspace();
    const w = await world({ env: { CAPTAIN_WORKSPACE: ws } });
    const { task } = await w.capJson<{ task: Task }>`task new ${'In alpha'} --repo alpha`;
    const dry = await w.capJson<{
      repo: string | null;
      dir: string | null;
    }>`task delete ${task.id} --dry-run`;
    expect(dry).toMatchObject({ repo: join(ws, 'alpha'), dir: null });
    // Its repository gone: nothing to name, and the dry run still answers.
    rmSync(join(ws, 'alpha'), { recursive: true, force: true });
    expect(await w.capJson`task delete ${task.id} --dry-run`).toMatchObject({ repo: null });
  });

  test('a tree that cannot start says so once, also after restarts, and for its leader', async () => {
    const ws = workspace();
    const w = await world({
      agents: { worker: 'idle', leader: 'idle' },
      env: { CAPTAIN_WORKSPACE: ws, CAPTAIN_SCHEDULER: '1', CAPTAIN_SCHEDULER_SETTLE_MS: '200' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new ${'In beta'} --repo beta --phase draft`;
    await w.capJson`task new ${'Part'} --parent ${root.id} --brief ${'b'} --acceptance ${'a'}`;
    // The repository goes away after approval: both the leader and the subtask fail to start.
    await w.capJson`plan approve ${root.id} --expect-version ${root.version}`;
    rmSync(join(ws, 'beta'), { recursive: true, force: true });
    const { task: nudged } = await w.capJson<{ task: Task }>`task get ${root.id}`;
    await w.capJson`task set ${root.id} --title ${'In beta!'} --expect-version ${nudged.version}`;

    const stuck = async () =>
      (await w.capJson<{ items: Ask[] }>`ask list --state open --limit 100`).items.filter(
        (a) => a.kind === 'stuck' && a.body.startsWith('Quoll could not start'),
      );
    const attempts = (): number =>
      w.daemon
        .output()
        .split('\n')
        .filter((l) => /could not start a leader|scheduler could not start a task/.test(l)).length;
    // Both failed before the change too when the machine was slow; the subtask's repository is the
    // main task's, so that change is a new attempt for it as well.
    await waitFor('both start-failure asks after the change', async () => {
      const now = await stuck();
      return now.length === 2 && now.every((a) => a.body.includes('In beta!'));
    });
    await new Promise((r) => setTimeout(r, 1000));
    const [before, first] = [attempts(), await stuck()];
    for (let i = 0; i < 2; i++) {
      await w.daemon.stop();
      await w.daemon.start();
      await new Promise((r) => setTimeout(r, 1500));
    }
    const asks = await stuck();
    expect(asks).toHaveLength(2);
    expect(asks.map((a) => a.body).join('\n')).toContain('the leader of');
    expect(asks.every((a) => a.body.includes('Fix:'))).toBe(true);
    // The fix is the command, not a generic sentence (Mac mini 12/17).
    expect(asks.every((a) => a.body.includes(`capi task set ${root.id} --repo`))).toBe(true);
    // Each restart tries once more, as the ask says, since the cause may lie outside the task; a
    // failure for the same reason adds no ask and replaces none (Luke's install, #183).
    expect(attempts()).toBe(before + 4);
    expect(asks.map((a) => a.id)).toEqual(first.map((a) => a.id));

    // A change is a new attempt, and a new failure replaces the old ask rather than adding one.
    const { task: now } = await w.capJson<{ task: Task }>`task get ${root.id}`;
    await w.capJson`task set ${root.id} --title ${'In beta again'} --expect-version ${now.version}`;
    await waitFor('the leader to be tried again', () => Promise.resolve(attempts() > before + 4));
    await new Promise((r) => setTimeout(r, 1000));
    const after = await stuck();
    expect(after).toHaveLength(2);
    expect(after.map((a) => a.id)).not.toEqual(asks.map((a) => a.id));
  });

  test('a tree whose repository was set right starts, its subtasks too', async () => {
    const ws = workspace();
    const w = await world({
      agents: { worker: 'idle', leader: 'idle' },
      env: { CAPTAIN_WORKSPACE: ws, CAPTAIN_SCHEDULER: '1', CAPTAIN_SCHEDULER_SETTLE_MS: '200' },
    });
    const { task: root } = await w.capJson<{
      task: Task;
    }>`task new ${'In beta'} --repo beta --phase draft`;
    const { task: part } = await w.capJson<{
      task: Task;
    }>`task new ${'Part'} --parent ${root.id} --brief ${'b'} --acceptance ${'a'}`;
    await w.capJson`plan approve ${root.id} --expect-version ${root.version}`;
    rmSync(join(ws, 'beta'), { recursive: true, force: true });
    const cards = async () =>
      (await w.capJson<{ items: Ask[] }>`ask list --state open --limit 100`).items.filter((a) =>
        a.body.startsWith('Quoll could not start'),
      );
    await waitFor('both cards', async () => (await cards()).length === 2);
    // What both cards say to do.
    const { task: now } = await w.capJson<{ task: Task }>`task get ${root.id}`;
    await w.capJson`task set ${root.id} --repo alpha --expect-version ${now.version}`;
    await waitFor('the subtask to start', async () =>
      (await w.capJson<{ items: Run[] }>`run list --task-id ${part.id}`).items.some(
        (r) => r.state === 'working',
      ),
    );
    expect(await cards()).toEqual([]);
  });
});
