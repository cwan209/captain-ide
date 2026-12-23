// Exploratory D18 and C6 (12/23): a daemon restarted in the middle of an eval failed every version,
// also one whose agent was done and paid for, and one that had not begun. Only a version cut in the
// middle of its work has numbers that do not compare. Rust only: the TS daemon is frozen.
import { existsSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { checkInvariants } from '../../invariants.ts';
import { until } from '../m3/live-tree.ts';
import { git } from './done-trial.ts';

afterEach(closeAllWorlds);

interface Shown {
  state: string;
  variants: {
    outcome: string;
    costUsd: number | null;
    verify: { commands: string | null; verdict: string | null; summary?: string | null };
  }[];
}

const show = (w: World, id: string) => w.capJson<Shown>`trial show ${id}`;

const runs = async (w: World, role: string) =>
  (await w.capJson<{ items: Run[] }>`run list --limit 200`).items.filter((r) => r.role === role);

const ended = (w: World, id: string) =>
  until('the trial to end', async () => (await show(w, id)).state === 'done', 90_000);

async function leaf(w: World): Promise<Task> {
  const made = await w.capJson<{
    task: Task;
  }>`task new ${'Add a greeting'} --brief ${'write work.txt'} --acceptance ${'work.txt exists'}`;
  return made.task;
}

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a daemon restarted in the middle of an eval',
  { timeout: 180_000 },
  () => {
    test.each(['stop', 'kill9'] as const)(
      'judges work that was done, and fails only the version it cut (%s)',
      async (how) => {
        const w = await world({
          agents: {
            worker_sonnet: 'trial-work',
            worker_haiku: 'trial-slow',
            verifier: 'verify-slow',
          },
        });
        const task = await leaf(w);
        // What the check leaves behind is not the version's work.
        writeFileSync(
          join(w.home, 'config.json'),
          JSON.stringify({ verify: { commands: ['echo made > left-by-check.txt'] } }),
        );
        const { trial } = await w.capJson<{
          trial: { id: string };
        }>`trial start ${task.id} --variants ${'sonnet,haiku'} --budget 2`;
        await until('a verifier at work', async () =>
          (await runs(w, 'verifier')).some((r) => r.state === 'working'),
        );
        await w.daemon[how]();
        // As a verifier cut in the middle might leave it.
        const dir = join(w.home, 'worktrees', `${task.id}-try-1`);
        writeFileSync(join(dir, 'left-by-verifier.txt'), 'x');
        await w.daemon.start();
        await ended(w, trial.id);

        const [done, cut] = (await show(w, trial.id)).variants;
        expect(done).toMatchObject({
          outcome: 'finished',
          verify: { commands: 'pass', verdict: 'pass' },
        });
        expect(done?.costUsd).toBeGreaterThan(0.19);
        expect(existsSync(join(dir, 'left-by-verifier.txt'))).toBe(false);
        expect(cut?.outcome).toBe('failed');
        expect(cut?.verify.summary).toContain('restarted');
        // Nobody did the work twice.
        expect(await runs(w, 'worker')).toHaveLength(2);
        const files = git(dir, 'ls-files');
        expect(files).toContain('work.txt');
        expect(files).not.toContain('left-by-check.txt');
        expect(existsSync(join(w.home, 'trials-in-flight.json'))).toBe(false);
        expect((await checkInvariants(w)).violations).toEqual([]);
      },
    );

    test.each(['stop', 'kill9'] as const)(
      'starts a version that had not begun (%s)',
      async (how) => {
        const w = await world({
          agents: { worker: 'trial-work', verifier: 'verify-pass' },
        });
        const task = await leaf(w);
        const start = w.capArgv([
          'trial',
          'start',
          task.id,
          '--variants',
          'sonnet,haiku',
          '--budget',
          '2',
          '--json',
        ]);
        const list = () => w.capJson<{ items: { id: string }[] }>`trial list`;
        // The second start waits a second after the first is up.
        await until('the first version to work', async () =>
          (await runs(w, 'worker')).some((r) => r.startedAt !== null),
        );
        const id = (await list()).items[0]?.id ?? '';
        expect((await runs(w, 'worker')).filter((r) => r.startedAt !== null)).toHaveLength(1);
        await w.daemon[how]();
        await start.catch(() => null);
        await w.daemon.start();
        await ended(w, id);
        const { variants } = await show(w, id);
        expect(variants[1]).toMatchObject({ outcome: 'finished', verify: { verdict: 'pass' } });
      },
    );
  },
);
