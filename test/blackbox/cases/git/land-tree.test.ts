// #347 (dogfood r3): with no PR host, a finished tree that was only pushed to a local origin left
// main behind, so the next tree started from old code and its workers blocked. Now the tree lands
// on main by fast-forward when the main checkout is clean on main, and the person is asked
// otherwise. Rust only: the TS daemon is frozen and stops at the push.
import { execFileSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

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

async function finish(w: World, title: string): Promise<Task> {
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${title} --phase approved --brief ${'write a file'} --acceptance ${'file exists'}`;
  await w.capJson<{ run: Run }>`run start ${task.id}`;
  await until('the task to pass verification', async () =>
    Promise.resolve((await w.capJson<{ task: Task }>`task get ${task.id}`).task.intent === 'done'),
  );
  return task;
}

const opts = {
  agents: { worker: 'commit-task', verifier: 'verify-pass' },
  env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
};

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'finished tree with no PR host lands on main',
  { timeout: 180_000 },
  () => {
    test('fast-forwards main, records the old sha, and the next tree starts from it', async () => {
      const w = await world(opts);
      const before = sha(w.repo, 'main');
      const first = await finish(w, 'First');
      await until('the landing note', async () =>
        (await notes(w, first.id)).some((t) => t.includes('merged captain/')),
      );
      expect(sha(w.repo, 'main')).toBe(sha(w.repo, `captain/${first.id}`));
      expect(sha(w.remote, 'main')).toBe(sha(w.repo, 'main'));
      expect((await notes(w, first.id)).join('\n')).toContain(before);

      const second = await finish(w, 'Second');
      const found = (await notes(w, second.id)).find((t) => t.includes('found:'));
      expect(found).toContain(`${first.id}.txt`);
      const asks = (await w.capJson<{ items: Ask[] }>`ask list`).items;
      expect(asks.filter((a) => a.body.includes('no PR host'))).toEqual([]);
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
    });
  },
);
