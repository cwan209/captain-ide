// Luke 12/16: his workspace (~/repos) is a directory of repositories, not one. A top-level task
// names its repository; its tree's worktrees and commits land there (§15.1).
import { execFileSync } from 'node:child_process';
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { checkInvariants } from '../../invariants.ts';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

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

function workspace(): string {
  const ws = realpathSync(mkdtempSync('/tmp/cpt-bb-repos-'));
  made.push(ws);
  for (const name of ['alpha', 'beta']) {
    const dir = join(ws, name);
    execFileSync('mkdir', [dir]);
    git(dir, 'init', '-q', '-b', 'main');
    writeFileSync(join(dir, 'README.md'), `# ${name}\n`);
    git(dir, 'add', '-A');
    git(dir, 'commit', '-q', '-m', 'initial');
  }
  return ws;
}

describe.skipIf(!realDaemonAvailable())('workspace of repositories', { timeout: 90_000 }, () => {
  test('a tree works in the repository its top-level task names', async () => {
    const ws = workspace();
    const w = await world({
      agents: { worker: 'commit-task' },
      env: { CAPTAIN_WORKSPACE: ws },
    });
    const bad = await w.cap`task new ${'Nowhere'} --repo ${'missing'} --json`;
    expect(bad.code).not.toBe(0);
    expect(bad.stdout + bad.stderr).toContain('is not a git repository');

    const { task: root } = await w.capJson<{ task: Task }>`task new ${'In beta'} --repo beta`;
    expect(root.repo).toBe('beta');
    const { task: child } = await w.capJson<{
      task: Task;
    }>`task new ${'Part'} --parent ${root.id} --brief ${'b'} --acceptance ${'a'}`;
    expect(child.repo).toBeNull();
    const { run } = await w.capJson<{ run: Run }>`run start ${child.id}`;
    await w.capJson`wait --any ${run.id}:idle,exited --timeout 60s`;

    // The commit is on the subtask's branch in beta, and alpha never saw it.
    expect(git(join(ws, 'beta'), 'log', '--format=%s', `captain/${child.id}`)).toContain(
      `work on ${child.id}`,
    );
    expect(git(join(ws, 'alpha'), 'branch', '--list', 'captain/*')).toBe('');

    // A tree without a repository, in a workspace that is not one, is refused when made, with the
    // fix (§15.2); before, it failed only when its first run started.
    const lost = await w.cap`task new ${'No repo'} --json`;
    expect(lost.code).not.toBe(0);
    expect(lost.stdout + lost.stderr).toContain('--repo');

    const report = await checkInvariants(w);
    expect(report.violations).toEqual([]);
  });

  test.skipIf(process.env['CAPTAIN_BLACKBOX_IMPL'] !== 'rust')(
    'a repository in a folder is listed by the name a task takes',
    async () => {
      const ws = workspace();
      execFileSync('mkdir', ['-p', join(ws, 'acme')]);
      git(ws, 'clone', '-q', join(ws, 'alpha'), join(ws, 'acme', 'api'));
      const w = await world({ env: { CAPTAIN_WORKSPACE: ws } });
      const { repos } = await w.capJson<{ repos: string[] }>`repos`;
      expect(repos).toEqual(['acme/api', 'alpha', 'beta']);
      const { task } = await w.capJson<{ task: Task }>`task new ${'Nested'} --repo acme/api`;
      expect(task.repo).toBe('acme/api');
    },
  );

  test('each repository runs its own verify commands', async () => {
    const ws = workspace();
    const w = await world({
      agents: { worker: 'complete-task', verifier: 'verify-pass' },
      env: { CAPTAIN_WORKSPACE: ws, CAPTAIN_AUTO_VERIFY: '1' },
    });
    writeFileSync(
      join(w.home, 'config.json'),
      JSON.stringify({
        verify: { commands: ['true'], repos: { alpha: ['echo alpha-check broke >&2; exit 4'] } },
      }),
    );
    const start = async (title: string, repo: string) => {
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${title} --repo ${repo} --brief ${'do it'} --acceptance ${'it works'}`;
      const { run } = await w.capJson<{ run: Run }>`run start ${task.id}`;
      return { task, run };
    };
    const a = await start('In alpha', 'alpha');
    const b = await start('In beta', 'beta');

    const end = Date.now() + 60_000;
    const asksOf = async (id: string) =>
      (await w.capJson<{ items: Ask[] }>`ask list --task-id ${id}`).items;
    const intentOf = async (id: string) =>
      (await w.capJson<{ task: Task }>`task get ${id}`).task.intent;
    while (
      !(await asksOf(a.task.id)).some((x) => x.kind === 'verify_fail') ||
      (await intentOf(b.task.id)) !== 'done'
    ) {
      if (Date.now() > end) throw new Error('timed out waiting for both verifications');
      await new Promise((r) => setTimeout(r, 250));
    }
    // alpha's own command failed; beta, with no entry, used the shared one and passed.
    const [ask] = await asksOf(a.task.id);
    expect(ask?.body).toMatch(/alpha-check broke/);
    await w.cap`run stop ${a.run.id} --yes`;
    expect((await checkInvariants(w)).violations).toEqual([]);
  });
});
