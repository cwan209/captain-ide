// Luke 12/20 ("captain改成可以建repo"): work that needs a repository that does not exist yet gets
// one under the workspace (repo.create), instead of only an existing one or --no-repo. The local
// repository is made at once; a GitHub copy is the person's call: their own `--github` makes it, an
// agent's waits in Needs you and Allow makes it. Rust only: the TS daemon is frozen.
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import { IMPL, asCaptain, closeAllWorlds, realDaemonAvailable, world } from '../../harness.ts';

afterEach(closeAllWorlds);

const git = (cwd: string, ...args: string[]): string => {
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([k]) => !k.startsWith('GIT_')),
  );
  return execFileSync('git', args, { cwd, encoding: 'utf8', env, stdio: 'pipe' }).trim();
};

async function until<T>(
  fn: () => Promise<T | undefined> | T | undefined,
  what: string,
  ms = 20_000,
): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

interface Created {
  repo: string;
  path: string;
  remote: { state: string; url: string | null; askId: string | null; error: string | null };
}

describe.skipIf(IMPL === 'ts' || !realDaemonAvailable())('repo.create', { timeout: 90_000 }, () => {
  test("the person's new repo is a place a task can run, and --github pushes it", async () => {
    const w = await world({ github: { viewer: 'viewer' } });
    const r = await w.capJson<Created>`repo create notes-app --description ${'Notes'} --github`;
    expect(r.repo).toBe('notes-app');
    expect(r.remote).toMatchObject({
      state: 'created',
      url: 'https://github.com/viewer/notes-app',
    });
    expect(git(r.path, 'log', '--format=%s')).toBe('Initial commit');
    expect(readFileSync(join(r.path, 'README.md'), 'utf8')).toBe('# notes-app\n\nNotes\n');
    // main reached the stand-in for GitHub.
    const origin = git(r.path, 'remote', 'get-url', 'origin');
    expect(git(origin, 'rev-parse', 'main')).toBe(git(r.path, 'rev-parse', 'main'));
    const { repos } = await w.capJson<{ repos: string[] }>`repos`;
    expect(repos).toContain('notes-app');
    const { task } = await w.capJson<{ task: Task }>`task new ${'Write notes'} --repo notes-app`;
    expect(task.repo).toBe('notes-app');
    // #416: a repository made locally first gets its GitHub copy later with the same command.
    await w.capJson`repo create plain`;
    const later = await w.capJson<Created>`repo create plain --github`;
    expect(later.remote.state).toBe('created');
    const again = await w.cap`repo create notes-app`;
    expect(again.code).not.toBe(0);
    expect(again.stderr).toContain('--repo notes-app');
  });

  test("Captain's GitHub copy waits for the person's Allow", async () => {
    const w = await world({ agents: { captain: 'captain-exec' }, github: { viewer: 'viewer' } });
    await asCaptain(w, 'capi repo create site --github --json');
    const path = join(w.repo, 'site');
    expect(git(path, 'branch', '--show-current')).toBe('main');
    expect(git(path, 'remote')).toBe('');
    expect(w.github?.calls().some((c) => c[0] === 'repo')).toBe(false);
    const ask = await until(async () => {
      const { items } = await w.capJson<{ items: Ask[] }>`ask list --state open`;
      return items.find((a) => a.kind === 'permission' && a.body.includes('site'));
    }, 'a GitHub ask');
    expect(ask).toMatchObject({ routeTo: 'user', author: 'system' });
    await w.capJson`ask decide ${ask.id} --decision allow`;
    const origin = await until(() => {
      try {
        return git(path, 'remote', 'get-url', 'origin');
      } catch {
        return undefined;
      }
    }, 'origin to be set');
    await until(() => {
      try {
        return git(origin, 'rev-parse', 'main') === git(path, 'rev-parse', 'main') || undefined;
      } catch {
        return undefined;
      }
    }, 'main to be pushed');
  });
});
