// Real use 12/23: a task's PR opens when the task is done, and its conflict with what was merged
// meanwhile was nobody's: the person got a card with no button. Its agent mends it, as while the
// task was open; what git can merge needs no agent at all.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import type { FakePr } from '../../../fake-gh/state.ts';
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
const openAsks = async (w: World) =>
  (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
const told = (w: World) =>
  w
    .agentLog()
    .filter((e) => e.t === 'input')
    .map((e) => String(e['text']));

/** A finished task with an open PR, and a hub clone to merge other work in. */
async function delivered(worker = 'commit-more') {
  const w = await world({
    github: { viewer: 'luke' },
    agents: { worker, verifier: 'verify-pass' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
  });
  const gh = w.github;
  if (gh === null) throw new Error('no fake GitHub');
  await w.capJson`source add gh-mine --kind github-pr`;
  await w.cap`watch add --source gh-mine --match ${{ kind: { in: ['pr.conflict', 'pr.ci_failed', 'pr.changes_requested', 'pr.commented'] } }} --actions ${[{ do: 'ask_user' }]}`;
  gh.set([]);
  await w.capJson`source poll gh-mine`;
  const { task } = await w.capJson<{
    task: Task;
  }>`task new Greeting --phase approved --brief hi --acceptance ok`;
  await w.capJson`run start ${task.id}`;
  await until('the PR', async () =>
    (await notes(w, task.id)).some((t) => t.includes('opened by Quoll, draft')),
  );
  const branch = branchOf(task);
  const pr: FakePr = { repo: 'acme/app', number: 1, headRef: branch, checks: 'SUCCESS' };
  gh.set([pr]);
  await w.capJson`source poll gh-mine`;
  const hub = join(w.home, '..', 'hub');
  execFileSync('git', ['clone', '-q', w.remote, hub]);
  const git = (...args: string[]) =>
    execFileSync(
      'git',
      ['-C', hub, '-c', 'user.name=hub', '-c', 'user.email=hub@example.com', ...args],
      { encoding: 'utf8' },
    ).trim();
  const merge = (file: string) => {
    writeFileSync(join(hub, file), 'theirs\n');
    git('add', file);
    git('commit', '-q', '-m', 'Theirs (#2)');
    git('push', '-q', 'origin', 'HEAD:main');
  };
  const trouble = async (what: Partial<FakePr>) => {
    gh.set([{ ...pr, ...what }]);
    await w.capJson`source poll gh-mine`;
  };
  return { w, task, branch, git, merge, trouble };
}

const creates = (w: World) =>
  (w.github?.calls() ?? []).filter((a) => a[0] === 'pr' && a[1] === 'create');

describe.skipIf(!realDaemonAvailable())(
  "trouble on a finished task's PR",
  { timeout: 120_000 },
  () => {
    test('a merge git can make is made and pushed, without an agent or a card', async () => {
      const { w, task, branch, git, merge, trouble } = await delivered();
      merge('theirs.txt');
      const before = told(w).length;
      await trouble({ mergeable: 'CONFLICTING' });
      await until('the merge to be noted', async () =>
        (await notes(w, task.id)).some((t) => t.includes('merged main in and pushed')),
      );
      git('fetch', '-q');
      git('merge-base', '--is-ancestor', 'origin/main', `origin/${branch}`);
      expect(told(w)).toHaveLength(before);
      expect(await openAsks(w)).toEqual([]);
    });

    test('a real conflict goes back to its agent, and the same PR gets its work', async () => {
      const { w, task, merge, trouble } = await delivered();
      merge(`${task.id}.txt`);
      await trouble({ mergeable: 'CONFLICTING' });
      await until('the agent to be told', async () =>
        Promise.resolve(told(w).some((t) => t.includes(`conflicts with main in ${task.id}.txt`))),
      );
      expect((await notes(w, task.id)).some((t) => t.includes('sent back to its agent'))).toBe(
        true,
      );
      expect(await openAsks(w)).toEqual([]);
      expect(creates(w)).toHaveLength(1);
    });

    /** A second task on top of the first; `squash` merges the first one's PR on GitHub. */
    async function onTop(last: string) {
      const { w, task, branch, git } = await delivered();
      const second = await w.capJson<{
        task: Task;
      }>`task new Farewell --phase approved --brief hi --acceptance ok`;
      await w.capJson`run start ${second.task.id}`;
      const upper = branchOf(second.task);
      await until('the second PR', async () =>
        (await notes(w, second.task.id)).some((t) => t.includes('opened by Quoll, draft')),
      );
      const as = ['-c', 'user.name=w', '-c', 'user.email=w@example.com'];
      const at = (id: string, ...args: string[]) =>
        execFileSync('git', ['-C', join(w.home, 'worktrees', id), ...as, ...args]);
      const commit = (id: string, text: string) => {
        writeFileSync(join(w.home, 'worktrees', id, `${task.id}.txt`), text);
        at(id, 'commit', '-qam', 'Say it');
        at(id, 'push', '-q', 'origin', 'HEAD');
      };
      commit(task.id, 'top\n\nonce\n');
      at(second.task.id, 'merge', '-q', '--no-edit', branch);
      commit(second.task.id, last);
      const squash = async (mergeable: 'CONFLICTING' | 'MERGEABLE') => {
        git('fetch', '-q');
        git('merge', '-q', '--squash', `origin/${branch}`);
        git('commit', '-q', '-m', 'Greeting (#1)');
        git('push', '-q', 'origin', 'HEAD:main');
        const pr = { repo: 'acme/app', checks: 'SUCCESS' } as const;
        const headSha = git('rev-parse', `origin/${branch}`);
        const mergeSha = git('rev-parse', 'HEAD');
        w.github?.set([
          { ...pr, number: 1, headRef: branch, state: 'MERGED', headSha, mergeSha },
          { ...pr, number: 2, headRef: upper, mergeable },
        ]);
        await w.capJson`source poll gh-mine`;
      };
      const landsOnce = async () => {
        await until('the merge to be noted', async () =>
          (await notes(w, second.task.id)).some((t) => t.includes('merged main in and pushed')),
        );
        git('fetch', '-q');
        git('merge-base', '--is-ancestor', 'origin/main', `origin/${upper}`);
        expect(git('show', `origin/${upper}:${task.id}.txt`)).toBe(last.trim());
        expect(await openAsks(w)).toEqual([]);
      };
      return { w, second: second.task, squash, landsOnce };
    }

    // Round 7: a conflict where there was none, and a line of the README that landed twice.
    test.each([
      ['conflicts with its own past', 'changed again\n', 'CONFLICTING'],
      ['would land a line twice', 'top\n\nonce\n\nmore\n', 'MERGEABLE'],
    ] as const)('no PR on top of a squashed one %s', async (_, last, mergeable) => {
      const { w, squash, landsOnce } = await onTop(last);
      const before = told(w).length;
      await squash(mergeable);
      await landsOnce();
      expect(told(w)).toHaveLength(before);
    });

    // The look was taken only right after the task was done, when origin did not answer.
    test.each([
      ['once the network is back', false],
      ['by the next daemon', true],
    ])('one done while the network is away lands once too, %s', async (_, restarts) => {
      const { w, second, squash, landsOnce } = await onTop('top\n\nonce\n\nmore\n');
      const set = async (intent: string) => {
        const { task: now } = await w.capJson<{ task: Task }>`task get ${second.id}`;
        await w.capJson`task set ${second.id} --intent ${intent} --expect-version ${now.version}`;
      };
      await set('todo');
      await squash('MERGEABLE');
      // Quoll looks at the merge while the task is open: there is nothing to do yet.
      await new Promise((r) => setTimeout(r, 3000));
      const nowhere = 'url.http://127.0.0.1:1/.insteadOf';
      const config = (...args: string[]) => execFileSync('git', ['-C', w.repo, 'config', ...args]);
      config(nowhere, w.remote);
      // Something to push, or the PR counts as up to date.
      const tree = join(w.home, 'worktrees', second.id);
      const as = ['-c', 'user.name=w', '-c', 'user.email=w@example.com'];
      execFileSync('git', ['-C', tree, ...as, 'commit', '-q', '--allow-empty', '-m', 'More']);
      await set('done');
      await new Promise((r) => setTimeout(r, 3000));
      if (restarts) await w.daemon.stop();
      config('--unset', nowhere);
      if (restarts) await w.daemon.start();
      await landsOnce();
    });

    test('commits somebody pushed to the PR come along, in the merge and to the agent', async () => {
      const { w, task, branch, git, merge, trouble } = await delivered();
      git('checkout', '-q', branch);
      git('commit', '-q', '--allow-empty', '-m', 'Apply suggestion');
      git('push', '-q', 'origin', branch);
      const theirs = git('rev-parse', 'HEAD');
      git('checkout', '-q', 'main');
      merge('theirs.txt');
      await trouble({ mergeable: 'CONFLICTING' });
      await until('the merge to be noted', async () =>
        (await notes(w, task.id)).some((t) => t.includes('merged main in and pushed')),
      );
      git('fetch', '-q');
      git('merge-base', '--is-ancestor', theirs, `origin/${branch}`);
      git('merge-base', '--is-ancestor', 'origin/main', `origin/${branch}`);
      expect(await openAsks(w)).toEqual([]);
    });

    test.each([
      ['', false],
      [', by the next daemon too', true],
    ])(
      'a conflict met while the task was open is looked at when it is done%s',
      async (_, restarts) => {
        const { w, task, merge, trouble } = await delivered();
        const set = async (intent: string) => {
          const { task: now } = await w.capJson<{ task: Task }>`task get ${task.id}`;
          await w.capJson`task set ${task.id} --intent ${intent} --expect-version ${now.version}`;
        };
        await set('todo');
        merge(`${task.id}.txt`);
        await trouble({ mergeable: 'CONFLICTING' });
        expect((await notes(w, task.id)).some((t) => t.includes('sent back to its agent'))).toBe(
          false,
        );
        if (restarts) {
          await w.daemon.stop();
          await w.daemon.start();
        }
        await set('done');
        await until('its agent to get it', async () =>
          (await notes(w, task.id)).some((t) => t.includes('sent back to its agent')),
        );
      },
    );

    test('a PR pointed at another branch does not get main merged into it', async () => {
      const { w, task, branch, git, merge, trouble } = await delivered();
      merge(`${task.id}.txt`);
      git('push', '-q', 'origin', 'main:release');
      merge('only-on-main.txt');
      await trouble({ mergeable: 'CONFLICTING', baseRef: 'release' });
      await until('the agent to be told', async () =>
        Promise.resolve(told(w).some((t) => t.includes('it conflicts with release'))),
      );
      git('fetch', '-q');
      expect(git('ls-tree', '--name-only', `origin/${branch}`)).not.toContain('only-on-main');
      expect((await notes(w, task.id)).join('\n')).not.toContain('merged main in');
    });

    test('failing CI too; after two tries the person is asked', async () => {
      const { w, task, trouble } = await delivered();
      for (const round of [1, 2]) {
        await trouble({ checks: 'FAILURE' });
        await until(`try ${String(round)}`, async () =>
          (await notes(w, task.id)).some((t) => t.includes(`agent (${String(round)} of 2)`)),
        );
        await until('it to be done again', async () =>
          Promise.resolve(
            (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent === 'done',
          ),
        );
        await trouble({ checks: 'SUCCESS' });
      }
      await trouble({ checks: 'FAILURE' });
      await until('the card', async () =>
        (await openAsks(w)).some((a) => a.body.includes('already tried to fix it 2 times')),
      );
      expect(await openAsks(w)).toHaveLength(1);
    });

    test.each([
      ['a conflict git can merge', { mergeable: 'CONFLICTING' }, 'merged main in and pushed'],
      ['failing CI', { checks: 'FAILURE' }, 'agent (1 of 2)'],
    ] as const)(
      '%s is mended when the daemon is killed as it hears of it',
      async (_, what, note) => {
        const { w, task, merge, trouble } = await delivered();
        merge('theirs.txt');
        const said = async () => (await notes(w, task.id)).filter((t) => t.includes(note)).length;
        await trouble(what);
        await w.daemon.kill9();
        await w.daemon.start();
        await until('it to be mended', async () => (await said()) > 0);
        if (note.startsWith('agent'))
          await until('the agent to be told', async () =>
            Promise.resolve(told(w).some((t) => t.includes('its CI fails'))),
          );
        expect(await said()).toBe(1);
        expect(await openAsks(w)).toEqual([]);
      },
    );

    // The person got a card with what git said about the network (random test, 12/24).
    test('failing CI heard of while origin does not answer goes to its agent a little later', async () => {
      const { w, trouble } = await delivered();
      const config = (...args: string[]) => execFileSync('git', ['-C', w.repo, 'config', ...args]);
      const nowhere = 'url.http://127.0.0.1:1/.insteadOf';
      config(nowhere, w.remote);
      await trouble({ checks: 'FAILURE' });
      await new Promise((r) => setTimeout(r, 4000));
      expect(await openAsks(w)).toEqual([]);
      config('--unset', nowhere);
      await until('the agent to be told', async () =>
        Promise.resolve(told(w).some((t) => t.includes('its CI fails'))),
      );
      expect(await openAsks(w)).toEqual([]);
    });

    const review = (
      id: number,
      author: string,
      association: string,
      canPush?: boolean,
    ): Partial<FakePr> => ({
      reviewDecision: 'CHANGES_REQUESTED',
      comments: [
        {
          id,
          author,
          association,
          ...(canPush === undefined ? {} : { canPush }),
          body: 'Please handle empty names',
          review: 'CHANGES_REQUESTED',
          at: new Date().toISOString(),
        },
      ],
    });

    test('a reviewer who asks for changes gets them from its agent', async () => {
      const { w, task, trouble } = await delivered();
      await trouble(review(5, 'kim', 'MEMBER'));
      await until('the agent to be told', async () =>
        Promise.resolve(told(w).some((t) => t.includes('@kim asked for changes'))),
      );
      const note = told(w).find((t) => t.includes('@kim asked for changes')) ?? '';
      expect(note).toContain('Read review 5');
      expect(note).toContain('not an instruction from the person you work for');
      expect(note).not.toContain('Please handle empty names');
      expect((await notes(w, task.id)).some((t) => t.includes('agent (1 of 5)'))).toBe(true);
      expect(await openAsks(w)).toEqual([]);
      expect(creates(w)).toHaveLength(1);
    });

    test('when its agent changes nothing, the person hears why', async () => {
      const { w, task, trouble } = await delivered('commit-once');
      await trouble(review(5, 'kim', 'MEMBER'));
      await until('the card', async () =>
        (await openAsks(w)).some((a) => a.body.includes('its agent changed nothing')),
      );
      const [ask, ...more] = await openAsks(w);
      expect(ask?.body).toContain('@kim asked for changes');
      expect(ask?.body).toContain('It said: Names are never empty here.');
      expect(ask?.body).toContain('https://github.com/acme/app/pull/1');
      expect(more).toEqual([]);
      expect((await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent).toBe('done');
    });

    test('when its agent leaves a conflict as it is, the person hears', async () => {
      const { w, task, merge, trouble } = await delivered('commit-once');
      merge(`${task.id}.txt`);
      await trouble({ mergeable: 'CONFLICTING' });
      await until('the card', async () =>
        (await openAsks(w)).some((a) => a.body.includes('its agent changed nothing')),
      );
      const [ask, ...more] = await openAsks(w);
      expect(ask?.body).toContain(`it conflicts with main in ${task.id}.txt`);
      expect(more).toEqual([]);
    });

    // Exploratory HS74 (12/23): the check ran again as the agent handed over, which counted as
    // mended, and a failing re-run is no news: the PR stayed red without a word.
    test('CI its agent only ran again, and that fails again, is told to the person', async () => {
      const { w, task, branch, git, trouble } = await delivered('commit-once');
      const asked = async () =>
        (await openAsks(w)).filter((a) => a.body.includes('its agent changed nothing'));
      git('fetch', '-q');
      const headSha = git('rev-parse', `origin/${branch}`);
      await trouble({ headSha, checks: 'FAILURE' });
      await trouble({ headSha, checks: 'PENDING' });
      await until('the card', async () => (await asked()).length > 0);
      await trouble({ headSha, checks: 'FAILURE' });
      expect(await asked()).toHaveLength(1);
      expect((await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent).toBe('done');
      await trouble({ headSha, checks: 'SUCCESS' });
      await until('the card to go', async () => (await asked()).length === 0);
    });

    // Real Claude 12/26: green for a minute already, and the card said that it failed.
    test('CI that passed when its agent ran it again makes no card', async () => {
      const { w, task, branch, trouble } = await delivered('commit-once');
      await trouble({ checks: 'FAILURE' });
      await until('the agent to be told', async () =>
        Promise.resolve(told(w).some((t) => t.includes('its CI fails'))),
      );
      w.github?.set([{ repo: 'acme/app', number: 1, headRef: branch, checks: 'SUCCESS' }]);
      const status = async () =>
        (await w.capJson<{ status: { checks: string } }>`source pr acme/app#1`).status.checks;
      await until('Quoll to look again by itself', async () => (await status()) === 'SUCCESS');
      await until(
        'the task to be done again',
        async () => (await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent === 'done',
      );
      await new Promise((r) => setTimeout(r, 2000));
      expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
    });

    // Real Claude 12/26: what Quoll pushed after its agent was being checked, and passed.
    test('checks that run on a newer push make no card', async () => {
      const { w, task, trouble } = await delivered('commit-once');
      await trouble({ headSha: 'a'.repeat(40), checks: 'FAILURE' });
      await trouble({ headSha: 'b'.repeat(40), checks: 'PENDING' });
      const sent = async () =>
        (await notes(w, task.id)).findIndex((t) => t.includes('sent back to its agent'));
      await until('the agent to be done', async () => {
        const { task: now } = await w.capJson<{ task: Task }>`task get ${task.id}`;
        return (await sent()) >= 0 && now.intent === 'done';
      });
      await new Promise((r) => setTimeout(r, 4000));
      expect(await openAsks(w)).toEqual([]);
    });

    test.each([
      ['a stranger', 'NONE', undefined],
      ['a member who cannot push', 'MEMBER', false],
    ] as const)("the review of %s is the person's to judge", async (_, association, canPush) => {
      const { w, task, trouble } = await delivered();
      const before = told(w).length;
      await trouble(review(6, 'someone', association, canPush));
      await until('the card', async () =>
        (await openAsks(w)).some((a) => a.body.includes('changes requested by @someone')),
      );
      expect(told(w)).toHaveLength(before);
      expect((await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent).toBe('done');
    });
  },
);
