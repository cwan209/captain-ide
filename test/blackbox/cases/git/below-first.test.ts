// Round 8 with real Claude, 12/24: two PRs that build on each other met the same conflict. Two
// agents solved it at once in two ways, and that was the next conflict.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Task } from '@captain/protocol';
import { afterEach, expect, describe, test } from 'vitest';
import type { FakePr } from '../../../fake-gh/state.ts';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

async function twoPrs() {
  const w = await world({
    github: { viewer: 'luke' },
    agents: { worker: 'solve-main', verifier: 'verify-pass' },
    env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
  });
  const gh = w.github;
  if (gh === null) throw new Error('no fake GitHub');
  await w.capJson`source add gh-mine --kind github-pr`;
  gh.set([]);
  await w.capJson`source poll gh-mine`;
  const notes = async (id: string) =>
    (await w.capJson<{ items: { text: string }[] }>`task history ${id}`).items.map((i) => i.text);
  const deliver = async (title: string) => {
    const { task } = await w.capJson<{
      task: Task;
    }>`task new ${title} --phase approved --brief hi --acceptance ok`;
    await w.capJson`run start ${task.id}`;
    await until(`the PR of ${title}`, async () =>
      (await notes(task.id)).some((t) => t.includes('opened by Captain, draft')),
    );
    return task;
  };
  const git = (dir: string, ...args: string[]) =>
    execFileSync(
      'git',
      ['-C', dir, '-c', 'user.name=w', '-c', 'user.email=w@example.com', ...args],
      { encoding: 'utf8' },
    ).trim();
  const lower = await deliver('Greeting');
  const upper = await deliver('Farewell');
  const file = `${lower.id}.txt`;
  const at = (t: Task) => join(w.home, 'worktrees', t.id);
  const commit = (t: Task, text: string) => {
    writeFileSync(join(at(t), file), text);
    git(at(t), 'commit', '-qam', 'Say it');
    git(at(t), 'push', '-q', 'origin', 'HEAD');
  };
  commit(lower, 'top\n\nmiddle\n');
  git(at(upper), 'merge', '-q', '--no-edit', `captain/${lower.id}`);
  commit(upper, 'top\n\nmiddle\n\nmore\n');
  const hub = join(w.home, '..', 'hub');
  execFileSync('git', ['clone', '-q', w.remote, hub]);
  writeFileSync(join(hub, file), 'theirs\n');
  git(hub, 'add', '-A');
  git(hub, 'commit', '-qm', 'Theirs');
  git(hub, 'push', '-q', 'origin', 'HEAD:main');
  const show = async (state: Partial<FakePr>) => {
    gh.set(
      [lower, upper].map((t, i) => ({
        repo: 'acme/app',
        number: i + 1,
        headRef: `captain/${t.id}`,
        checks: 'SUCCESS',
        ...state,
      })),
    );
    await w.capJson`source poll gh-mine`;
  };
  const told = () =>
    w
      .agentLog()
      .filter((e) => e.t === 'input' && String(e['text']).includes('conflicts with main'))
      .map((e) => String(e['text']));
  return { w, lower, upper, file, git, hub, show, notes, told };
}

describe.skipIf(!realDaemonAvailable())(
  'two PRs on top of each other with the same conflict',
  { timeout: 150_000 },
  () => {
    test('the lower one is solved, and the upper one takes that over', async () => {
      const { w, lower, upper, file, git, hub, show, notes, told } = await twoPrs();
      await show({ mergeable: 'CONFLICTING' });
      await until('the upper one to be mended', async () =>
        (await notes(upper.id)).some((t) => t.includes('merged main in and pushed')),
      );
      // Whether the upper one had to wait depends on who was looked at first.
      expect(told()).toHaveLength(1);
      expect(told()[0]).toContain('"Greeting"');
      git(hub, 'fetch', '-q');
      expect(git(hub, 'show', `origin/captain/${upper.id}:${file}`)).toBe(
        `solved by ${lower.id}\n\nmiddle\n\nmore`,
      );
      expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
    });

    test('the upper one goes to its agent when the lower one is given up', async () => {
      const { w, lower, upper, show, notes, told } = await twoPrs();
      await w.capJson`task archive ${lower.id}`;
      await show({ mergeable: 'CONFLICTING' });
      await until('its agent to be told', () =>
        Promise.resolve(told().some((t) => t.includes('"Farewell"'))),
      );
      expect((await notes(upper.id)).some((t) => t.includes('That one is solved first'))).toBe(
        false,
      );
    });
  },
);
