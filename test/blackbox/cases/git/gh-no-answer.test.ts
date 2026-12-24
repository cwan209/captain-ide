// Exploratory MR47 (12/23): a look-up of PRs that got no answer counted as "no such PR", and a
// stacked PR was opened against the branch below it after that one was merged: its work would have
// reached nobody.
import { execFileSync } from 'node:child_process';
import { existsSync, renameSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { branchOf, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const git = (cwd: string, ...args: string[]) =>
  execFileSync('git', ['-C', cwd, ...args], { encoding: 'utf8', stdio: 'pipe' }).trim();

const creates = (w: World) =>
  (w.github?.calls() ?? []).filter((a) => a[0] === 'pr' && a[1] === 'create');

async function until(what: string, fn: () => Promise<boolean>): Promise<void> {
  const end = Date.now() + 60_000;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

/** From now on the first two `gh pr list` for `branch` fail as GitHub does when it is down. */
function twoBadAnswers(w: World, branch: string): string {
  const gh = join((w.env['PATH'] ?? '').split(':')[0] ?? '', 'gh');
  const failed = join(w.home, 'gh-failed');
  renameSync(gh, `${gh}.real`);
  writeFileSync(
    gh,
    `#!/bin/sh
case "$*" in "pr list"*"--head ${branch} "*) [ -e "${failed}2" ] || { [ -e "${failed}" ] && touch "${failed}2"; touch "${failed}"
  echo 'HTTP 502: Bad Gateway (https://api.github.com/graphql)' >&2; exit 1; } ;;
esac
exec "${gh}.real" "$@"
`,
    { mode: 0o755 },
  );
  return failed;
}

/** `gh` is not signed in when asked for the PRs of `branch`, until one is created. */
function signedOut(w: World, branch: string): void {
  const gh = join((w.env['PATH'] ?? '').split(':')[0] ?? '', 'gh');
  const back = join(w.home, 'gh-signed-in');
  renameSync(gh, `${gh}.real`);
  writeFileSync(
    gh,
    `#!/bin/sh
case "$*" in
  "pr list"*"--head ${branch} "*) [ -e "${back}" ] || {
    echo 'To get started with GitHub CLI, please run:  gh auth login' >&2; exit 4; } ;;
  "pr create"*"--head ${branch} "*) touch "${back}" ;;
esac
exec "${gh}.real" "$@"
`,
    { mode: 0o755 },
  );
}

/** A subtask with a merged PR, and one that builds on it. */
async function lowerMerged() {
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
  const [lower, upper] = [await sub('Lower'), await sub('Upper')];
  await w.capJson`task block ${lower.id} ${upper.id}`;
  await w.capJson`run start ${lower.id}`;
  await until('the lower PR', () => Promise.resolve(creates(w).length === 1));

  const headRef = branchOf(lower);
  const headSha = git(w.remote, 'rev-parse', headRef);
  git(w.remote, 'update-ref', 'refs/heads/main', headSha);
  const merged = { repo: 'acme/app', number: 1, headRef, headSha, mergeSha: headSha };
  return { w, upper, headRef, merged: { ...merged, state: 'MERGED' as const } };
}

describe.skipIf(!realDaemonAvailable())('gh gets no answer', { timeout: 120_000 }, () => {
  test('a stacked PR still goes against main once the one below is merged', async () => {
    const { w, upper, headRef, merged } = await lowerMerged();
    w.github?.set([merged]);
    const failed = twoBadAnswers(w, headRef);
    await w.capJson`run start ${upper.id}`;
    await until('the upper PR', () => Promise.resolve(creates(w).length === 2));
    expect(existsSync(`${failed}2`)).toBe(true);
    expect(creates(w)[1]).toEqual(
      expect.arrayContaining(['--head', branchOf(upper), '--base', 'main']),
    );
  });

  // Taken for "no PR", the look-up made it create one; the open one that GitHub named was kept with
  // the base it had, a branch that was merged (random test, 12/24).
  test('an open PR found only while creating one is pointed at main too', async () => {
    const { w, upper, headRef, merged } = await lowerMerged();
    const open = { repo: 'acme/app', number: 2, headRef: branchOf(upper), baseRef: headRef };
    w.github?.set([merged, open]);
    signedOut(w, branchOf(upper));
    await w.capJson`run start ${upper.id}`;
    await until('the PR to be pointed at main', () =>
      Promise.resolve(
        (w.github?.calls() ?? []).some((a) => a.includes('PATCH') && a.includes('base=main')),
      ),
    );
  });
});
