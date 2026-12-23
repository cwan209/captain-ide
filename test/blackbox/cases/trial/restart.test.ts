// Exploratory D18 and C6 (12/23): a daemon restart failed every variant of a running trial, also one
// whose worker had finished and only waited for its verdict, so paid work was thrown away.
// Rust only: the TS daemon is frozen.
import { existsSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';
import { git, verifyWith } from './done-trial.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => boolean | Promise<boolean>): Promise<void> {
  const end = Date.now() + 60_000;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

async function start(w: World): Promise<{ task: Task; id: string; dir: string }> {
  verifyWith(w, 'test -f work.txt');
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'Add a greeting'} --brief ${'write work.txt'} --acceptance ${'work.txt exists'}`;
  const started = await w.capJson<{
    trial: { id: string } | null;
  }>`trial start ${task.id} --variants ${'haiku'} --budget ${'2'} --verifier ${'opus'}`;
  const dir = join(w.home, 'worktrees', `${task.id}-try-1`);
  return { task, id: started.trial?.id ?? '', dir };
}

async function restart(w: World, how: string): Promise<void> {
  await (how === 'killed' ? w.daemon.kill9() : w.daemon.stop());
  await w.daemon.start();
}

/** The trial's one variant once it has ended, and the runs of each role, oldest first. */
async function ended(w: World, task: Task, id: string) {
  interface View {
    state: string;
    variants: { outcome: string; costUsd: number; verify: { verdict: string } }[];
  }
  await until('the trial', async () => (await w.capJson<View>`trial show ${id}`).state === 'done');
  const view = await w.capJson<View>`trial show ${id}`;
  const runs = (await w.capJson<{ items: Run[] }>`run list --task-id ${task.id}`).items;
  const of = (role: string) =>
    runs.filter((r) => r.role === role).sort((a, b) => a.createdAt.localeCompare(b.createdAt));
  return { variant: view.variants[0], workers: of('worker'), verifiers: of('verifier') };
}

describe.skipIf(!realDaemonAvailable())(
  'a daemon restart during a trial',
  { timeout: 180_000 },
  () => {
    test.each(['stopped', 'killed'])('%s: finished work is only verified again', async (how) => {
      const w = await world({ agents: { worker: 'trial-work', verifier: 'trial-verify-cut' } });
      const { task, id, dir } = await start(w);
      await until('the verifier', () => existsSync(join(dir, 'left-by-verifier.txt')));
      await restart(w, how);
      const { variant, workers, verifiers } = await ended(w, task, id);
      expect(variant).toMatchObject({ outcome: 'finished', verify: { verdict: 'pass' } });
      expect(variant?.costUsd).toBeCloseTo(0.2, 2);
      expect(workers).toHaveLength(1);
      expect(verifiers).toHaveLength(2);
      // What the cut verifier left is not the variant's work.
      expect(git(dir, 'ls-files')).not.toContain('left-by-verifier');
    });

    test("a leader's trial over its budget still starts on the person's yes", async () => {
      const w = await world({
        agents: { leader: 'leader-wants-trial', worker: 'trial-work', verifier: 'verify-pass' },
      });
      verifyWith(w, 'test -f work.txt');
      const { task: root } = await w.capJson<{ task: Task }>`task new ${'Greetings'}`;
      const { task } = await w.capJson<{
        task: Task;
      }>`task new ${'Add a greeting'} --parent ${root.id} --brief ${'write work.txt'} --acceptance ${'work.txt exists'}`;
      await w.capJson`run start ${root.id} --role leader`;
      const open = async () =>
        (await w.capJson<{ items: Ask[] }>`ask list --state open`).items.find((a) =>
          a.body.includes('wants to run a trial'),
        );
      await until('the card', async () => (await open()) !== undefined);
      await restart(w, 'stopped');
      const ask = await open();
      expect(ask).toBeDefined();
      await w.capJson`ask answer ${ask?.id ?? ''} --text ${'yes'}`;
      await until(
        'the trial',
        async () =>
          (await w.capJson<{ items: unknown[] }>`trial list --task-id ${task.id}`).items.length > 0,
      );
      await until('its leader to hear', () =>
        w
          .agentLog()
          .some((e) => e.t === 'input' && String(e['text']).includes('The person approved your')),
      );
    });

    test.each(['stopped', 'killed'])('%s: a worker at work goes on', async (how) => {
      const w = await world({ agents: { worker: 'trial-work-cut', verifier: 'verify-pass' } });
      const { task, id, dir } = await start(w);
      await until('half the work', () => existsSync(join(dir, 'half.txt')));
      await restart(w, how);
      const { variant, workers } = await ended(w, task, id);
      expect(variant).toMatchObject({ outcome: 'finished', verify: { verdict: 'pass' } });
      expect(workers).toHaveLength(2);
      expect(workers[1]?.resumedFrom).toBe(workers[0]?.id);
      expect(workers[1]?.sessionRef).toBe(workers[0]?.sessionRef);
    });

    test('a worker that waits for an answer still waits, and gets it', async () => {
      const w = await world({ agents: { worker: 'trial-asks-idle', verifier: 'verify-pass' } });
      const { task, id } = await start(w);
      const asks = async () => (await w.capJson<{ items: Ask[] }>`ask list`).items;
      const idle = async (n: number) => {
        const runs = (await w.capJson<{ items: Run[] }>`run list --task-id ${task.id}`).items;
        return runs.length === n && runs.some((r) => r.state === 'idle');
      };
      await until('the question', async () => (await asks()).length === 1 && (await idle(1)));
      await restart(w, 'stopped');
      await until('the worker to be back', () => idle(2));
      // Not asked a second time.
      const [ask, ...more] = await asks();
      expect(more).toEqual([]);
      await w.capJson`ask answer ${ask?.id ?? ''} --text ${'port 8080'}`;
      const { variant } = await ended(w, task, id);
      expect(variant).toMatchObject({ outcome: 'finished', verify: { verdict: 'pass' } });
    });
  },
);
