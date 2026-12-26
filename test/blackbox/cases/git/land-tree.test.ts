// #347 (dogfood r3): with no PR host, a finished tree that was only pushed to a local origin left
// main behind, so the next tree started from old code and its workers blocked. Now the tree lands
// on main by fast-forward when the main checkout is clean on main, and the person is asked
// otherwise. Rust only: the TS daemon is frozen and stops at the push.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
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

const sha = (cwd: string, ref: string): string =>
  execFileSync('git', ['rev-parse', ref], { cwd, encoding: 'utf8' }).trim();

async function begin(w: World, title: string): Promise<Task> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${title} --phase approved --brief ${'write a file'} --acceptance ${'file exists'}`;
  await w.capJson<{ run: Run }>`run start ${task.id}`;
  return task;
}

const landings = async (w: World, id: string) =>
  (await notes(w, id)).filter((t) => t.includes('merged quoll/'));

async function finish(w: World, title: string): Promise<Task> {
  const task = await begin(w, title);
  await until('the task to pass verification', async () =>
    Promise.resolve((await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent === 'done'),
  );
  return task;
}

const opts = {
  agents: { worker: 'commit-task', verifier: 'verify-pass' },
  env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
};

describe.skipIf(!realDaemonAvailable())(
  'finished tree with no PR host lands on main',
  { timeout: 180_000 },
  () => {
    test('fast-forwards main, records the old sha, and the next tree starts from it', async () => {
      const w = await world(opts);
      const before = sha(w.repo, 'main');
      const first = await finish(w, 'First');
      await until('the landing note', async () =>
        (await notes(w, first.id)).some((t) => t.includes('merged quoll/')),
      );
      expect(sha(w.repo, 'main')).toBe(sha(w.repo, branchOf(first)));
      expect(sha(w.remote, 'main')).toBe(sha(w.repo, 'main'));
      expect((await notes(w, first.id)).join('\n')).toContain(before);

      const second = await finish(w, 'Second');
      const found = (await notes(w, second.id)).find((t) => t.includes('found:'));
      expect(found).toContain(`${first.id}.txt`);
      const asks = (await w.capJson<{ items: Ask[] }>`ask list`).items;
      expect(asks.filter((a) => a.body.includes('no PR host'))).toEqual([]);
    });

    // Exploratory MR6 (12/23): the worker's next commit had no parent, the check passed, and the
    // merge failed with "refusing to merge unrelated histories".
    test("a task's branch deleted while it runs: its work still lands", async () => {
      const w = await world({
        ...opts,
        agents: { worker: 'commit-more', verifier: 'verify-pass' },
      });
      writeFileSync(join(w.repo, 'README.md'), 'mine\n');
      const task = await finish(w, 'First');
      await until('the card', async () =>
        (await w.capJson<{ items: Ask[] }>`ask list`).items.some((a) =>
          a.body.includes('has uncommitted changes'),
        ),
      );
      const git = (...args: string[]) => execFileSync('git', args, { cwd: w.repo });
      git('checkout', '-q', '--', 'README.md');
      git('update-ref', '-d', `refs/heads/${branchOf(task)}`);

      const [run] = (await w.capJson<{ items: Run[] }>`run list --limit 200`).items.filter(
        (r) => r.taskId === task.id && r.role === 'worker',
      );
      const now = (await w.capJson<{ task: Task }>`task get ${task.id}`).task;
      await w.capJson`task set ${task.id} --intent todo --expect-version ${now.version}`;
      await w.capJson`run send ${run?.id ?? ''} --text ${'one more'}`;
      await until('the landing', async () => (await landings(w, task.id)).length === 1);
      expect(sha(w.repo, 'main')).toBe(sha(w.repo, branchOf(task)));
      expect((await notes(w, task.id)).join('\n')).toContain('was deleted while its agent worked');
    });

    // Luke 12/21: a message with 重新打开并发送 has a finished task's agent change more. Main had moved
    // on, so the second landing was refused and the change stayed on its branch (Mac mini 12/22).
    test('reopened after other work landed: its branch catches up and lands again', async () => {
      const w = await world({
        ...opts,
        agents: { worker: 'commit-more', verifier: 'verify-pass' },
      });
      const first = await finish(w, 'First');
      const landed = async (t: Task, n: number) =>
        (await notes(w, t.id)).filter((x) => x.includes('merged quoll/')).length === n;
      await until('the first landing', () => landed(first, 1));
      const second = await finish(w, 'Second');
      await until('the second landing', () => landed(second, 1));

      const [run] = (await w.capJson<{ items: Run[] }>`run list --limit 200`).items.filter(
        (r) => r.taskId === first.id && r.role === 'worker',
      );
      const { task } = await w.capJson<{ task: Task }>`task get ${first.id}`;
      await w.capJson`task set ${first.id} --intent todo --expect-version ${task.version}`;
      await w.capJson`run send ${run?.id ?? ''} --text ${'one more'}`;
      await until('it to land again', () => landed(first, 2));
      expect(sha(w.repo, 'main')).toBe(sha(w.repo, branchOf(first)));
      const files = execFileSync('git', ['ls-tree', '--name-only', 'main'], {
        cwd: w.repo,
        encoding: 'utf8',
      });
      expect(files).toContain(`${second.id}.txt`);
      const log = execFileSync('git', ['log', '--format=%s', 'main'], {
        cwd: w.repo,
        encoding: 'utf8',
      });
      expect(log.split('\n').filter((l) => l === `work on ${first.id}`)).toHaveLength(2);
      // Real Claude, 12/22: the second task's file counted as the first one's, and failed it.
      const { files: shown } = await w.capJson<{
        files: { path: string }[];
      }>`code diff ${first.id}`;
      expect(shown.map((f) => f.path)).toEqual([`${first.id}.txt`]);
      const brief = w
        .agentLog()
        .filter((e) => e.t === 'input' && String(e['text']).includes('What changed:'))
        .map((e) => String(e['text']))
        .at(-1);
      const range = /What changed:.*`git diff (\w+)`/.exec(brief ?? '')?.[1] ?? 'no range';
      const judged = execFileSync('git', ['diff', '--name-only', range, branchOf(first)], {
        cwd: w.repo,
        encoding: 'utf8',
      });
      expect(judged.trim()).toBe(`${first.id}.txt`);
      expect(brief).toContain('came from other tasks');
      expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
    });

    // Exploratory G37 (12/22): git takes the short name for the tag, and every landing failed.
    test('a tag named main does not stop landings', async () => {
      const w = await world(opts);
      execFileSync('git', ['tag', 'main', 'refs/heads/main'], { cwd: w.repo });
      const task = await finish(w, 'Tagged');
      await until('the landing note', async () => (await landings(w, task.id)).length === 1);
      const landed = sha(w.repo, `refs/heads/${branchOf(task)}`);
      expect(sha(w.repo, 'refs/heads/main')).toBe(landed);
      expect(sha(w.remote, 'refs/heads/main')).toBe(landed);
      expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
    });

    // Exploratory X6 (12/22): of two main tasks running at once, the second to finish never landed,
    // also when it touched other files.
    test('main tasks that run at once all land', async () => {
      const w = await world(opts);
      const tasks = await Promise.all(['One', 'Two', 'Three'].map((t) => begin(w, t)));
      for (const t of tasks) {
        await until(`${t.title} to land`, async () => (await landings(w, t.id)).length === 1);
      }
      const files = execFileSync('git', ['ls-tree', '--name-only', 'main'], {
        cwd: w.repo,
        encoding: 'utf8',
      });
      for (const t of tasks) expect(files).toContain(`${t.id}.txt`);
      expect(sha(w.remote, 'main')).toBe(sha(w.repo, 'main'));
      expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
    });

    test('main tasks that change the same lines: the second goes back to its worker, then lands', async () => {
      const w = await world({
        ...opts,
        agents: { worker: 'landing-conflict', verifier: 'verify-pass' },
      });
      // Many people have this, and git then refused each merge the worker was sent back for (12/26).
      writeFileSync(join(w.home, '..', '.gitconfig'), '[merge]\n\tff = only\n');
      const tasks = await Promise.all(['One', 'Two'].map((t) => begin(w, t)));
      for (const t of tasks) {
        await until(`${t.title} to land`, async () => (await landings(w, t.id)).length === 1);
      }
      const shared = execFileSync('git', ['show', 'main:shared.txt'], {
        cwd: w.repo,
        encoding: 'utf8',
      });
      expect(shared.trim().split('\n').sort()).toEqual(tasks.map((t) => t.id).sort());
      const back = (await Promise.all(tasks.map((t) => notes(w, t.id))))
        .flat()
        .filter((t) => t.startsWith('note: landing: '));
      expect(back).toHaveLength(1);
      expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items).toEqual([]);
    });

    test('uncommitted changes in the main checkout: main untouched, the person is asked', async () => {
      const w = await world(opts);
      const before = sha(w.repo, 'main');
      writeFileSync(join(w.repo, 'README.md'), '# edited by the person\n');
      const task = await finish(w, 'Dirty');
      await until('the person to be asked', async () => {
        const asks = (await w.capJson<{ items: Ask[] }>`ask list --task-id ${task.id}`).items;
        return asks.some((a) => a.body.includes('uncommitted changes'));
      });
      expect(sha(w.repo, 'main')).toBe(before);

      // The person does what the card says: it closes by itself.
      execFileSync('git', ['stash', '-q'], { cwd: w.repo });
      const merge = `git -C ${w.repo} merge --ff --no-edit ${branchOf(task)}`;
      expect((await w.capJson<{ items: Ask[] }>`ask list --state open`).items[0]?.body).toContain(
        merge,
      );
      execFileSync('sh', ['-c', `${merge} -q`]);
      await until('the card to close', async () => {
        const open = (await w.capJson<{ items: Ask[] }>`ask list --state open`).items;
        return open.length === 0;
      });
      expect((await notes(w, task.id)).join('\n')).toContain('Merged by hand: ');
    });
  },
);
