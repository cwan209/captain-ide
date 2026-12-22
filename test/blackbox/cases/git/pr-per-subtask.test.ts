// Luke 12/22: a plan can ask for one PR per subtask. Each gets its own draft PR as it passes,
// stacked on the subtask it waits for or based on the default branch, and the top-level task opens
// none on top.
import { execFileSync } from 'node:child_process';
import { join } from 'node:path';
import type { Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, IMPL, realDaemonAvailable, world, type World } from '../../harness.ts';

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

describe.skipIf(IMPL === 'ts' || !realDaemonAvailable())(
  'one PR per subtask',
  { timeout: 180_000 },
  () => {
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
      const edits = (w.github?.calls() ?? []).filter((x) => x[2] === 'PATCH');
      expect(edits).toHaveLength(1);
      expect(edits[0]?.[3]).toBe(`repos/acme/app/pulls/${n(c)}`);
      expect(flag(edits[0] ?? [], '-f')).toBe('base=main');
      git('fetch', '-q');
      expect(git('diff', '--name-only', 'origin/main', `origin/captain/${c.id}`).trim()).toBe(
        `${c.id}.txt`,
      );
    });
  },
);
