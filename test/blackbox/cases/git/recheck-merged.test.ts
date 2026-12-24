// Round 8 with real Claude, 12/24: Captain merged main into a finished task's PR, nothing ran on
// the two together, and the person merged a PR whose tests were red after "all done, checked".
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, CaptainMessage, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { branchOf, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 40_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

const MERGED = 'merged main in and pushed';

/** A finished task with an open PR, in a repository without CI. */
async function finished() {
  const w = await world({
    github: { viewer: 'luke' },
    agents: { captain: 'captain', worker: 'mend-broken', verifier: 'verify-no-broken' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
  });
  const gh = w.github;
  if (gh === null) throw new Error('no fake GitHub');
  await w.capJson`captain send ${'hello'}`;
  await w.capJson`source add gh-mine --kind github-pr`;
  gh.set([]);
  await w.capJson`source poll gh-mine`;
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'Greeting'} --phase approved --brief hi --acceptance ok`;
  await w.capJson`run start ${task.id}`;
  const notes = async () =>
    (await w.capJson<{ items: { text: string }[] }>`task history ${task.id}`).items.map(
      (i) => i.text,
    );
  const count = async (what: string) => (await notes()).filter((t) => t.includes(what)).length;
  await until('the PR', async () => (await count('opened by Captain, draft')) > 0);
  const hub = join(w.home, '..', 'hub');
  execFileSync('git', ['clone', '-q', w.remote, hub]);
  const git = (...args: string[]) =>
    execFileSync(
      'git',
      ['-C', hub, '-c', 'user.name=w', '-c', 'user.email=w@example.com', ...args],
      { encoding: 'utf8' },
    ).trim();
  /** The person merges the PR as it is. */
  const mergePr = async () => {
    const [headSha, mergeSha] = [`origin/${branchOf(task)}`, 'origin/main'].map((r) => {
      git('fetch', '-q');
      return git('rev-parse', r);
    });
    gh.set([
      { repo: 'acme/app', number: 1, headRef: branchOf(task), headSha, mergeSha, state: 'MERGED' },
    ]);
    await w.capJson`source poll gh-mine`;
  };
  let merges = 0;
  /** Somebody lands `file` on main, and GitHub cannot merge the PR any more, but Captain can. */
  const land = async (file: string, checks: 'SUCCESS' | null = null) => {
    writeFileSync(join(hub, file), 'x\n');
    git('add', '-A');
    git('commit', '-qm', `Add ${file}`);
    git('push', '-q', 'origin', 'HEAD:main');
    const pr = {
      repo: 'acme/app',
      number: 1,
      headRef: branchOf(task),
      headSha: git('rev-parse', 'HEAD'),
      checks,
    };
    for (const mergeable of ['MERGEABLE', 'CONFLICTING'] as const) {
      gh.set([{ ...pr, mergeable }]);
      await w.capJson`source poll gh-mine`;
    }
    merges += 1;
    await until(`${file} in the branch`, async () => (await count(MERGED)) === merges);
  };
  const verifiers = async () =>
    (await w.capJson<{ items: { role: string }[] }>`run list --task-id ${task.id}`).items.filter(
      (r) => r.role === 'verifier',
    ).length;
  const intent = async () => (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent;
  const cards = async () => (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
  const heard = async (what: string) =>
    (await w.capJson<{ items: CaptainMessage[] }>`captain history`).items.filter(
      (m) => m.origin === 'agent' && m.kind === 'user_text' && m.body.includes(what),
    ).length;
  return { w, gh, heard, land, mergePr, count, verifiers, intent, cards, git, task };
}

describe.skipIf(!realDaemonAvailable())(
  'a finished PR into which Captain merged main',
  { timeout: 120_000 },
  () => {
    test('two merges are one more check, and a check that passes is no news', async () => {
      const { w, heard, land, count, verifiers, intent, cards } = await finished();
      await land('one.txt');
      await land('two.txt');
      expect(await verifiers()).toBe(1);
      await w.clock.advance('61s');
      await until('the second check', async () => (await verifiers()) === 2);
      await until('its result', async () => (await count('task.verdict_recorded')) === 2);
      await w.clock.advance('5m');
      await new Promise((r) => setTimeout(r, 6000));
      expect(await verifiers()).toBe(2);
      expect(await intent()).toBe('done');
      expect(await heard('is now done')).toBe(1);
      expect(await cards()).toEqual([]);
    });

    test('what breaks goes back to its agent, without a card', async () => {
      const { w, heard, land, count, verifiers, intent, cards, git, task } = await finished();
      await land('broken');
      await w.clock.advance('61s');
      await until('the agent to get it', async () => (await count('no longer passes with')) === 1);
      await until('Captain to hear it', async () => (await heard('not to merge this PR')) === 1);
      await until('it to be mended', async () => (await verifiers()) === 3);
      await until('it to be done', async () => (await intent()) === 'done');
      await until('it to be pushed', () => {
        git('fetch', '-q');
        const files = git('ls-tree', '--name-only', `origin/${branchOf(task)}`).split('\n');
        return Promise.resolve(!files.includes('broken'));
      });
      expect(await cards()).toEqual([]);
    });

    test('a GitHub that gives no answer when it is due does not cancel the check', async () => {
      const { w, gh, land, count } = await finished();
      await land('broken');
      gh.set([], { as: '' });
      await w.clock.advance('61s');
      await until('the agent to get it', async () => (await count('no longer passes with')) === 1);
    });

    test('a PR merged within the wait is still checked, and mended in a new one', async () => {
      const { w, heard, land, mergePr, count, intent, cards } = await finished();
      await land('broken');
      await mergePr();
      await w.clock.advance('61s');
      await until('the agent to get it', async () => (await count('is merged already')) === 1);
      await until('Captain to hear it', async () => (await heard('comes as a new PR')) === 1);
      expect(await heard('not to merge this PR')).toBe(0);
      await until('it to be done', async () => (await intent()) === 'done');
      await until('the new PR', async () => (await count('opened by Captain, draft')) === 2);
      expect(await cards()).toEqual([]);
    });

    test('with CI nothing is checked twice', async () => {
      const { w, land, count, verifiers } = await finished();
      await land('one.txt', 'SUCCESS');
      await w.clock.advance('61s');
      await new Promise((r) => setTimeout(r, 7000));
      expect(await verifiers()).toBe(1);
      expect(await count('Checked again')).toBe(0);
    });
  },
);
