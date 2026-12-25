// Exploratory G24 (12/22): a task whose PR was merged is reopened and finished again. GitHub freezes
// a merged PR at the commit it had, so the new work was pushed and reached nobody.
import { execFileSync } from 'node:child_process';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { branchOf, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const notes = async (w: World, id: string) =>
  (await w.capJson<{ items: { text: string }[] }>`task history ${id}`).items.map((i) => i.text);

const creates = (w: World) =>
  (w.github?.calls() ?? []).filter((a) => a[0] === 'pr' && a[1] === 'create');

/** A finished task with its PR opened, as #1. */
async function shipped(
  env: Record<string, string> = {},
): Promise<{ w: World; task: Task; branch: string }> {
  const w = await world({
    github: { viewer: 'luke' },
    agents: { worker: 'commit-more', verifier: 'verify-pass' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1', ...env },
  });
  const { task } = await w.capJson<{
    task: Task;
  }>`task new Greeting --phase approved --brief hi --acceptance ok`;
  await w.capJson`run start ${task.id}`;
  await until('the first PR', async () =>
    (await notes(w, task.id)).some((t) => t.includes('opened by Quoll, draft')),
  );
  return { w, task, branch: branchOf(task) };
}

/** Somebody else's clone of what is on GitHub. */
function hubOf(w: World): (...args: string[]) => string {
  const hub = join(w.home, '..', 'hub');
  execFileSync('git', ['clone', '-q', w.remote, hub]);
  const who = ['-c', 'user.name=hub', '-c', 'user.email=hub@example.com'];
  return (...args) =>
    execFileSync('git', ['-C', hub, ...who, ...args], { encoding: 'utf8' }).trim();
}

async function oneMore(w: World, task: Task): Promise<void> {
  const [run] = (await w.capJson<{ items: Run[] }>`run list --limit 200`).items.filter(
    (r) => r.taskId === task.id && r.role === 'worker',
  );
  const now = (await w.capJson<{ task: Task }>`task get ${task.id}`).task;
  await w.capJson`task set ${task.id} --intent todo --expect-version ${now.version}`;
  await w.capJson`run send ${run?.id ?? ''} --text ${'one more'}`;
}

const past = (branch: string, state: 'OPEN' | 'MERGED' | 'CLOSED', headSha: string) => ({
  repo: 'acme/app',
  number: 1,
  headRef: branch,
  state,
  headSha,
});

// Real Claude, 12/25: "desk: add 'renewals --by-street' …" became "Sort renewals by street" on main.
test.skipIf(!realDaemonAvailable())(
  'an open PR keeps the title that says what it changes when its task gets a small subtask',
  { timeout: 180_000 },
  async () => {
    const { w, task } = await shipped({ CAPTAIN_SCHEDULER: '1' });
    const { task: part } = await w.capJson<{
      task: Task;
    }>`task new Tidy --parent ${task.id} --phase approved --brief hi --acceptance ok`;
    const edits = () => (w.github?.calls() ?? []).filter((a) => a[2] === 'PATCH');
    const body = () =>
      edits()
        .at(-1)
        ?.find((a) => a.startsWith('body=')) ?? '';
    await until('its text to tell of the subtask', () => Promise.resolve(body().includes(part.id)));
    expect(edits().at(-1)).toContain(`title=work on ${task.id}`);
  },
);

// Real Claude, 12/23: the second PR showed the first one's work, and its text did not say so.
test.skipIf(!realDaemonAvailable())(
  'a PR that builds on the open PR of another tree names it as the one to merge first',
  { timeout: 180_000 },
  async () => {
    const { w, task, branch } = await shipped();
    const { task: next } = await w.capJson<{
      task: Task;
    }>`task new Farewell --phase approved --brief hi --acceptance ok`;
    execFileSync('git', ['-C', w.repo, 'branch', branchOf(next), branch]);
    await w.capJson`run start ${next.id}`;
    await until('its PR', () => Promise.resolve(creates(w).length === 2));
    const pr = creates(w)[1] ?? [];
    const text = pr[pr.indexOf('--body') + 1] ?? '';
    expect(text).toContain('Merge first: https://github.com/acme/app/pull/1 ("Greeting").');
    expect(text).toContain(`- work on ${next.id}`);
    expect(text).not.toContain(`- work on ${task.id}`);
  },
);

describe.skipIf(!realDaemonAvailable())(
  'a task finished again after its PR ended',
  { timeout: 180_000 },
  () => {
    test('squash-merged: the new work gets a new PR that shows only itself', async () => {
      const { w, task, branch } = await shipped();
      const git = hubOf(w);
      const merged = git('rev-parse', `origin/${branch}`);
      git('checkout', '-q', 'main');
      git('merge', '-q', '--squash', merged);
      git('commit', '-q', '-m', 'Greeting (#1)');
      git('push', '-q', 'origin', 'main', `:${branch}`);
      w.github?.set([past(branch, 'MERGED', merged)]);

      await oneMore(w, task);
      await until('the second PR', () => Promise.resolve(creates(w).length === 2));
      await until('it to be noted', async () =>
        (await notes(w, task.id)).some((t) => t.includes('/pull/2')),
      );
      // It speaks of the new work only: the first PR's title came back word for word (12/23).
      const second = creates(w)[1] ?? [];
      const text = second[second.indexOf('--body') + 1] ?? '';
      expect(text.match(/^- /gm)).toHaveLength(1);
      expect(text).not.toContain('Greeting (#1)');
      const said = (await notes(w, task.id)).join('\n');
      expect(said).toContain('gets a new one: https://github.com/acme/app/pull/1 is merged');
      // The same line's file changed on both sides, and still: one added line, no conflict.
      git('fetch', '-q');
      expect(git('diff', '--numstat', `origin/main...origin/${branch}`)).toBe(
        `1\t0\t${task.id}.txt`,
      );
      git('merge', '-q', '--no-edit', `origin/${branch}`);

      // So does its text after more work: #1's commits came back into it then.
      await oneMore(w, task);
      const edits = () => (w.github?.calls() ?? []).filter((c) => c[2] === 'PATCH');
      await until('its text to follow', () => Promise.resolve(edits().length === 1));
      const now = edits()[0]?.find((c) => c.startsWith('body=')) ?? '';
      expect(now.match(/^- work on /gm)).toHaveLength(2);
    });

    test('reverted after the merge: the new PR has all of the work again', async () => {
      const { w, task, branch } = await shipped();
      const git = hubOf(w);
      const merged = git('rev-parse', `origin/${branch}`);
      const files = git('diff', '--name-only', `origin/main...${merged}`).split('\n');
      git('checkout', '-q', 'main');
      git('merge', '-q', '--squash', merged);
      git('commit', '-q', '-m', 'Greeting (#1)');
      const mergeSha = git('rev-parse', 'HEAD');
      git('revert', '--no-edit', 'HEAD');
      git('push', '-q', 'origin', 'main');
      w.github?.set([{ ...past(branch, 'MERGED', merged), mergeSha }]);

      await oneMore(w, task);
      await until('the second PR', () => Promise.resolve(creates(w).length === 2));
      await until('it to be noted', async () =>
        (await notes(w, task.id)).some((t) => t.includes('merged and then reverted on main')),
      );
      const second = creates(w)[1] ?? [];
      const text = second[second.indexOf('--body') + 1] ?? '';
      expect(text.match(/^- work on /gm)).toHaveLength(2);
      git('fetch', '-q');
      const shown = git('diff', '--name-only', `origin/main...origin/${branch}`).split('\n');
      expect(shown).toEqual(expect.arrayContaining(files));
      git('merge', '-q', '--no-edit', `origin/${branch}`);
    });

    test('closed without merging: a new PR; still open: the same one', async () => {
      const { w, task, branch } = await shipped();
      const git = hubOf(w);
      await oneMore(w, task);
      await until('the open PR to be found', async () =>
        (await notes(w, task.id)).some((t) => t.includes('it already has a PR')),
      );
      expect(creates(w)).toHaveLength(1);
      // Its text is Captain's own, so it tells of the new commit too.
      const edits = () => (w.github?.calls() ?? []).filter((a) => a[2] === 'PATCH');
      await until('its text to follow', () => Promise.resolve(edits().length === 1));
      const line = `- work on ${task.id}`;
      expect(edits()[0]?.find((a) => a.startsWith('body='))).toContain(`${line}\n${line}\n`);
      git('fetch', '-q');
      w.github?.set([past(branch, 'CLOSED', git('rev-parse', `origin/${branch}`))]);
      await oneMore(w, task);
      await until('the second PR', () => Promise.resolve(creates(w).length === 2));
    });

    test('a reviewer pushed to the open PR: both their commit and the new work are in it', async () => {
      const { w, task, branch } = await shipped();
      const git = hubOf(w);
      git('checkout', '-q', branch);
      git('commit', '-q', '--allow-empty', '-m', 'Apply suggestion from code review');
      git('push', '-q', 'origin', branch);
      const theirs = git('rev-parse', 'HEAD');
      w.github?.set([past(branch, 'OPEN', theirs)]);

      await oneMore(w, task);
      await until('the open PR to be found', async () =>
        (await notes(w, task.id)).some((t) => t.includes('it already has a PR')),
      );
      git('fetch', '-q');
      git('merge-base', '--is-ancestor', theirs, `origin/${branch}`);
      expect(git('rev-parse', `origin/${branch}`)).not.toBe(theirs);
      expect((await notes(w, task.id)).join('\n')).toContain('Somebody pushed 1 commit(s)');
      expect((await w.capJson<{ items: unknown[] }>`ask list --state open`).items).toEqual([]);
    });

    test('nothing new since the merge: no second PR', async () => {
      const { w, task, branch } = await shipped();
      const git = hubOf(w);
      w.github?.set([past(branch, 'MERGED', git('rev-parse', `origin/${branch}`))]);
      const now = (await w.capJson<{ task: Task }>`task get ${task.id}`).task;
      await w.capJson`task set ${task.id} --intent todo --expect-version ${now.version}`;
      await w.cap`task verify ${task.id}`;
      await until('it to say so', async () =>
        (await notes(w, task.id)).some((t) => t.includes('No new PR: everything on')),
      );
      expect(creates(w)).toHaveLength(1);
    });
  },
);
