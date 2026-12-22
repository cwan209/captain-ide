// Exploratory D1 (12/22): a daemon that stopped while a finished task was being pushed, or its PR
// opened, never came back to it. The task said done, its work was on its own branch only, and
// nobody was told. Rust only: the TS daemon is frozen.
import { execFileSync } from 'node:child_process';
import { chmodSync, existsSync, renameSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import type { Ask, Run, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, closeAllWorlds, realDaemonAvailable, world, type World } from '../../harness.ts';

afterEach(closeAllWorlds);

async function until(what: string, fn: () => Promise<boolean>, ms = 60_000): Promise<void> {
  const end = Date.now() + ms;
  while (!(await fn())) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 100));
  }
}

const notes = async (w: World, id: string) =>
  (await w.capJson<{ items: { text: string }[] }>`task history ${id}`).items.map((i) => i.text);

/** Makes the first `git push` or `gh pr create` hang, and returns whether it has begun. */
function hangOnce(w: World, tool: 'git' | 'gh'): () => boolean {
  const root = dirname(w.home);
  const fired = join(root, 'hung');
  const shim = join(root, 'bin', tool);
  const once = `[ ! -e "${fired}" ] && : > "${fired}"`;
  if (tool === 'git') {
    const real = execFileSync('which', ['git'], { encoding: 'utf8' }).trim();
    // Before the push: origin has nothing yet when the daemon stops.
    writeFileSync(
      shim,
      `#!/bin/sh\ncase " $* " in *" push origin refs/heads/captain/"*) ${once} && exec sleep 5 ;; esac\nexec "${real}" "$@"\n`,
    );
  } else {
    renameSync(shim, `${shim}-real`);
    // After the PR exists: GitHub has it and the daemon never hears.
    writeFileSync(
      shim,
      `#!/bin/sh\n"${shim}-real" "$@" || exit\ncase "$1 $2" in "pr create") ${once} && exec sleep 5 ;; esac\nexit 0\n`,
    );
  }
  chmodSync(shim, 0o755);
  return () => existsSync(fired);
}

async function stopWhileShipping(w: World, tool: 'git' | 'gh', how: 'kill9' | 'stop') {
  const hung = hangOnce(w, tool);
  const { task } = await w.capJson<{
    task: Task;
  }>`task new ${'Add greeting'} --phase approved --brief ${'say hi'} --acceptance ${'file exists'}`;
  await w.capJson<{ run: Run }>`run start ${task.id}`;
  await until('shipping to begin', () => Promise.resolve(hung()));
  await w.daemon[how]();
  await w.daemon.start();
  return task;
}

const opts = {
  agents: { worker: 'commit-task', verifier: 'verify-pass' },
  env: { CAPTAIN_AUTO_VERIFY: '1', CAPTAIN_AUTO_PR: '1' },
};

describe.skipIf(!realDaemonAvailable() || IMPL !== 'rust')(
  'a daemon stopped while it shipped a finished task finishes that when it is back',
  { timeout: 120_000 },
  () => {
    test.each(['kill9', 'stop'] as const)('no PR host, %s: lands once', async (how) => {
      const w = await world(opts);
      const task = await stopWhileShipping(w, 'git', how);
      const landed = async () =>
        (await notes(w, task.id)).filter((t) => t.includes('No PR host: merged ')).length;
      await until('the landing', async () => (await landed()) > 0);
      const files = execFileSync('git', ['ls-tree', '--name-only', 'main'], {
        cwd: w.repo,
        encoding: 'utf8',
      });
      expect(files).toContain(`${task.id}.txt`);
      // Another restart has nothing left to do.
      await w.daemon[how]();
      await w.daemon.start();
      expect(await landed()).toBe(1);
      expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
    });

    test.each([
      ['git', 'kill9'],
      ['git', 'stop'],
      ['gh', 'kill9'],
      ['gh', 'stop'],
    ] as const)('GitHub, during %s, %s: one PR, shown on the task', async (tool, how) => {
      const w = await world({ ...opts, github: { viewer: 'luke' } });
      const task = await stopWhileShipping(w, tool, how);
      await until('the PR on the task', async () =>
        (await notes(w, task.id)).some((t) => t.includes('https://github.com/')),
      );
      const creates = (w.github?.calls() ?? []).filter((a) => a[0] === 'pr' && a[1] === 'create');
      expect(creates).toHaveLength(1);
      expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
    });
  },
);
