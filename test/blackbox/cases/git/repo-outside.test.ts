// Luke 12/19: an agent may point a tree only at a repository under the workspace. `git worktree add`
// runs the repository's own filters and hooks as the person, so a repo elsewhere is the person's
// call: Captain's `task set --repo` becomes a permission ask in Needs you, and Allow applies it.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Ask, Task } from '@captain/protocol';
import { afterEach, describe, expect, test } from 'vitest';
import {
  IMPL,
  asCaptain,
  closeAllWorlds,
  realDaemonAvailable,
  world,
  type World,
} from '../../harness.ts';

const made: string[] = [];
afterEach(async () => {
  await closeAllWorlds();
  for (const d of made.splice(0)) rmSync(d, { recursive: true, force: true });
});

const ident = {
  GIT_AUTHOR_NAME: 't',
  GIT_AUTHOR_EMAIL: 't@example.com',
  GIT_COMMITTER_NAME: 't',
  GIT_COMMITTER_EMAIL: 't@example.com',
};

function outsideRepo(): string {
  const dir = realpathSync(mkdtempSync('/tmp/cpt-bb-outside-'));
  made.push(dir);
  const git = (...args: string[]) =>
    execFileSync('git', args, { cwd: dir, stdio: 'pipe', env: { ...process.env, ...ident } });
  git('init', '-q', '-b', 'main');
  writeFileSync(join(dir, 'README.md'), '# outside\n');
  git('add', '-A');
  git('commit', '-q', '-m', 'initial');
  return dir;
}

async function until<T>(fn: () => Promise<T | undefined>, what: string, ms = 20_000): Promise<T> {
  const end = Date.now() + ms;
  for (;;) {
    const v = await fn();
    if (v !== undefined) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await new Promise((r) => setTimeout(r, 200));
  }
}

const getTask = async (w: World, id: string) =>
  (await w.capJson<{ task: Task }>`task get ${id}`).task;

describe.skipIf(IMPL === 'ts' || !realDaemonAvailable())(
  'repo outside the workspace',
  { timeout: 90_000 },
  () => {
    test("Captain's repo outside the workspace waits for the person's Allow", async () => {
      const outside = outsideRepo();
      const w = await world({ agents: { captain: 'captain-exec' } });
      await asCaptain(w, 'capi task new "Elsewhere" --json');
      const root = (await w.capJson<{ nodes: Task[] }>`task tree --depth 1`).nodes.find(
        (t) => t.title === 'Elsewhere',
      );
      if (root === undefined) throw new Error('Captain made no task');
      await asCaptain(
        w,
        `capi task set ${root.id} --repo ${outside} --expect-version ${root.version} --json || true`,
      );

      const ask = await until(async () => {
        const { items } = await w.capJson<{ items: Ask[] }>`ask list --task-id ${root.id}`;
        return items.find((a) => a.kind === 'permission' && a.state === 'open');
      }, 'a repo ask');
      expect(ask).toMatchObject({ routeTo: 'user', author: 'system', taskId: root.id });
      expect(ask.body).toContain(outside);
      expect((await getTask(w, root.id)).repo).toBeNull();

      await w.capJson`ask decide ${ask.id} --decision allow`;
      const repo = await until(async () => {
        const t = await getTask(w, root.id);
        return t.repo ?? undefined;
      }, 'the repo to be set');
      expect(repo).toBe(outside);
    });

    test('a repo under the workspace is applied at once', async () => {
      const w = await world({ agents: { captain: 'captain-exec' } });
      await asCaptain(w, 'capi task new "Here" --json');
      const root = (await w.capJson<{ nodes: Task[] }>`task tree --depth 1`).nodes.find(
        (t) => t.title === 'Here',
      );
      if (root === undefined) throw new Error('Captain made no task');
      await asCaptain(
        w,
        `capi task set ${root.id} --repo ${w.repo} --expect-version ${root.version} --json`,
      );
      expect((await getTask(w, root.id)).repo).toBe(w.repo);
      const { items } = await w.capJson<{ items: Ask[] }>`ask list --task-id ${root.id}`;
      expect(items.filter((a) => a.kind === 'permission')).toHaveLength(0);
    });
  },
);
