// Exploratory G3 (12/22): a worker that committed on a detached HEAD, or on a branch of its own,
// ended done with nothing landed and no card, and archiving the task dropped the commit. Rust only:
// the TS daemon is frozen.
import { execFileSync } from 'node:child_process';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

const git = (cwd: string, ...args: string[]): string =>
  execFileSync('git', args, { cwd, encoding: 'utf8' }).trim();

const notes = async (w: World, id: string) =>
  (await w.capJson<{ items: { text: string }[] }>`task history ${id}`).items.map((i) => i.text);

async function until(what: string, fn: () => Promise<boolean>): Promise<void> {
  const end = Date.now() + 60_000;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 250));
  }
}

async function begin(env: Record<string, string>, title: string): Promise<[World, string]> {
  const w = await world({ agents: { worker: 'commit-off-branch', verifier: 'verify-pass' }, env });
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${title} --phase approved --brief ${'write a file'} --acceptance ${'file exists'}`;
  await w.capJson<{ run: Run }>`run start ${task.id}`;
  return [w, task.id];
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'work committed off the task branch',
  { timeout: 120_000 },
  () => {
    // `diverged` cannot simply be moved: the check fails and the worker brings the work in.
    test.each(['detached', 'own-branch', 'diverged'])('%s: it lands', async (how) => {
      const [w, id] = await begin({ CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' }, how);
      await until('the landing', async () =>
        (await notes(w, id)).some((t) => t.includes('merged captain/')),
      );
      expect(git(w.repo, 'ls-tree', '--name-only', 'main')).toContain(`${id}.txt`);
      const log = (await notes(w, id)).join('\n');
      expect(log).not.toContain('Nothing to open a PR for');
      if (how === 'diverged') {
        const asks = (await w.capJson<{ items: Ask[] }>`ask list`).items;
        expect(asks.map((a) => a.body).join('\n')).toContain('Nothing was checked');
      } else expect(log).toContain("not on the task's branch");
    });

    test.each(['detached', 'diverged'])('%s: archiving keeps the commit', async (how) => {
      const [w, id] = await begin({}, how);
      await until('the handover', async () =>
        Promise.resolve((await w.capJson<{ task: Task }>`task get ${id}`).task.intent === 'verify'),
      );
      await w.capJson`task archive ${id} --stop-runs`;
      const all = git(w.repo, 'log', '--branches', '--format=%s').split('\n');
      expect(all).toContain(`work on ${id}`);
    });

    test('a trial: each variant has its work on its branch, and the pick has it', async () => {
      const w = await world({
        agents: { worker: 'trial-work-detached', verifier: 'verify-pass' },
      });
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Try'} --phase approved --brief ${'write work.txt'} --acceptance ${'it exists'}`;
      const { trial } = await w.capJson<{
        trial: { id: string } | null;
      }>`trial start ${task.id} --variants ${'sonnet:medium,haiku:high'} --budget ${'2'} --verifier ${'opus'}`;
      const id = trial?.id ?? '';
      await until('the trial to end', async () =>
        Promise.resolve((await w.capJson<{ state: string }>`trial show ${id}`).state === 'done'),
      );
      await w.capJson`trial pick ${id} --variant ${'1'} --reason ${'first'}`;
      for (const branch of [`captain/${task.id}`, `captain/${task.id}-try-2`]) {
        expect(git(w.repo, 'ls-tree', '--name-only', branch)).toContain('work.txt');
      }
    });
  },
);
