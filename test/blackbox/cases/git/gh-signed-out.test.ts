// Exploratory round 159 (12/26): with gh signed out every finished task raised the same card, and
// after the sign-in each of them wanted its own "Try again".
import { execFileSync } from 'node:child_process';
import { renameSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>): Promise<void> {
  const end = Date.now() + 60_000;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

/** Origin is at GitHub as far as git can tell: one on this disk would take the work without a PR. */
function atGithub(w: World): void {
  const bin = (w.env['PATH'] ?? '').split(':')[0] ?? '';
  const script = `#!/bin/sh
case "$*" in
  *git-upload-pack*) exec git upload-pack "${w.remote}" ;;
  *git-receive-pack*) exec git receive-pack "${w.remote}" ;;
esac
exit 255
`;
  writeFileSync(join(bin, 'ssh'), script, { mode: 0o755 });
  const url = 'git@github.com:acme/app.git';
  execFileSync('git', ['-C', w.repo, 'remote', 'set-url', 'origin', url]);
}

/** `gh` is not signed in until the returned function is called. */
function signOut(w: World): () => void {
  const gh = join((w.env['PATH'] ?? '').split(':')[0] ?? '', 'gh');
  const out = join(w.home, 'gh-signed-out');
  writeFileSync(out, '');
  renameSync(gh, `${gh}.real`);
  writeFileSync(
    gh,
    `#!/bin/sh
[ -e "${out}" ] && { echo 'To get started with GitHub CLI, please run:  gh auth login' >&2; exit 4; }
exec "${gh}.real" "$@"
`,
    { mode: 0o755 },
  );
  return () => {
    rmSync(out);
  };
}

const creates = (w: World) =>
  (w.github?.calls() ?? []).filter((a) => a[0] === 'pr' && a[1] === 'create');

const cards = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.filter((a) =>
    a.body.includes('gh auth login'),
  );

describe.skipIf(!realDaemonAvailable())('gh is not signed in', { timeout: 120_000 }, () => {
  test('one card for all finished tasks, and one click sends them all', async () => {
    const w = await world({
      github: { viewer: 'luke' },
      agents: { worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
    });
    atGithub(w);
    const signIn = signOut(w);
    const ids: string[] = [];
    for (const title of ['One', 'Two', 'Three']) {
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${title} --phase approved --brief go --acceptance ok`;
      ids.push(task.id);
      await w.capJson`run start ${task.id}`;
    }
    const waits = async (id: string) =>
      (await cards(w)).some((a) => a.taskId === id) ||
      (await w.cap`task history ${id}`).stdout.includes('gh is not signed in to GitHub');
    await until('all three to wait for the sign-in', async () =>
      (await Promise.all(ids.map(waits))).every(Boolean),
    );
    const [card, ...more] = await cards(w);
    expect(more).toEqual([]);

    signIn();
    await w.cap`ask answer ${card?.id ?? ''} --text ${'Try again'}`;
    await until('three PRs', () => Promise.resolve(creates(w).length === 3));
    await until('no card', async () => (await cards(w)).length === 0);
  });
});
