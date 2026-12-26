// Round 151 (12/26): a repository with Git LFS, or a partial clone, downloads files when a task's
// worktree is made. One moment without a network then, and the task and everything behind it stood
// still until somebody touched it, while a push in the same moment was tried again by itself.
import { execFileSync } from 'node:child_process';
import { existsSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Task } from '@captain/protocol';
import { afterEach, expect, test } from 'vitest';
import { closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

const git = (cwd: string, ...args: string[]) =>
  execFileSync('git', args, { cwd, encoding: 'utf8' }).trim();

test.skipIf(!realDaemonAvailable())(
  'a subtask whose files cannot be downloaded for now starts once the network is back',
  { timeout: 120_000 },
  async () => {
    const w = await world({
      agents: { leader: 'says-lead', worker: 'commit-task', verifier: 'verify-pass' },
      env: { CAPTAIN_SCHEDULER: '1' },
    });
    const away = join(w.home, 'away');
    const tried = join(w.home, 'tried');
    writeFileSync(join(w.repo, '.gitattributes'), '*.bin filter=far\n');
    writeFileSync(join(w.repo, 'big.bin'), 'x\n');
    git(w.repo, 'add', '-A');
    git(w.repo, '-c', 'user.name=t', '-c', 'user.email=t@t', 'commit', '-q', '-m', 'files');
    git(w.repo, 'push', '-q', 'origin', 'HEAD');
    const download = `if [ -f ${away} ]; then touch ${tried}; echo "dial tcp: lookup lfs.test: no such host" >&2; exit 1; fi; cat`;
    git(w.repo, 'config', 'filter.far.smudge', download);
    git(w.repo, 'config', 'filter.far.clean', 'cat');
    git(w.repo, 'config', 'filter.far.required', 'true');

    const add = async (title: string, ...more: string[]) => {
      const args = ['task', 'new', title, '--phase', 'approved', '--brief', 'go'];
      const r = await w.capArgv([...args, '--acceptance', 'ok', '--yes', '--json', ...more]);
      return (JSON.parse(r.stdout) as { data: { task: Task } }).data.task;
    };
    const root = await add('Root');
    await w.capJson`run start ${root.id} --role leader`;
    writeFileSync(away, '');
    const part = await add('Part', '--parent', root.id);

    const intent = async () => (await w.capJson<{ task: Task }>`task get ${part.id}`).task.intent;
    await expect.poll(() => existsSync(tried), { timeout: 30_000 }).toBe(true);
    await new Promise((r) => setTimeout(r, 1500));
    expect(await intent()).toBe('todo');
    rmSync(away);
    await expect.poll(intent, { timeout: 40_000 }).not.toBe('todo');
    expect((await w.capJson<{ items: Ask[] }>`ask list`).items).toEqual([]);
  },
);
