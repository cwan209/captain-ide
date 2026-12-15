import { mkdir, readdir, realpath, rm, rmdir, stat } from 'node:fs/promises';
import { isAbsolute, join, relative } from 'node:path';
import type { CleanupJob, Core, WorktreeRecord } from '@captain/core';
import { CaptainError, type TaskId } from '@captain/protocol';
import type { Logger } from '../../log.ts';
import { git, gitOk, type GitOptions } from './git.ts';

export interface WorktreeDeps {
  core: Core;
  /** The repository runs work in (§15: one workspace per daemon). */
  workspace: string;
  /** ~/.captain/worktrees: the only place Captain creates or removes worktrees. */
  worktreesDir: string;
  log: Logger;
  gitEnv?: GitOptions['env'];
  /** A worktree directory is gone: drop what was granted for it (Claude trust, §8.2). */
  onRemoved?: (path: string) => Promise<void>;
  now?: () => string;
}

export interface EnsuredWorktree {
  path: string;
  branch: string;
  baseSha: string;
  created: boolean;
}

/** What a subtree's worktrees look like before an archive or delete (§5.9 preview). */
export interface SubtreeWorktrees {
  /** Directories still on disk. */
  live: WorktreeRecord[];
  /** Live worktrees with uncommitted or untracked files: `path: file, file…`. */
  dirty: { path: string; files: string[] }[];
  /** Task branches that still exist, split by whether the default branch contains them. */
  merged: string[];
  unmerged: string[];
}

export const branchOf = (taskId: string): string => `captain/${taskId}`;

/**
 * One git worktree per task (issue #58; §19.3 minimal): `<worktreesDir>/<task>` on branch
 * `captain/<task>`, cut from the repository's default branch. A run's cwd is its task's worktree.
 * Integration branches, leases and commit scanning stay in M3.
 */
export class Worktrees {
  private readonly d: WorktreeDeps;
  private readonly now: () => string;
  /** One ensure per task at a time: two runs started together must not both `worktree add`. */
  private readonly inflight = new Map<string, Promise<EnsuredWorktree>>();

  constructor(deps: WorktreeDeps) {
    this.d = deps;
    this.now = deps.now ?? (() => new Date().toISOString());
  }

  private g(cwd: string, args: readonly string[]) {
    return gitOk(cwd, args, this.d.gitEnv === undefined ? {} : { env: this.d.gitEnv });
  }

  private raw(cwd: string, args: readonly string[]) {
    return git(cwd, args, this.d.gitEnv === undefined ? {} : { env: this.d.gitEnv });
  }

  /**
   * The repository's common git directory for a working directory, absolute; undefined when it is
   * not in a repository. The agent sandbox needs it: a worktree commits into it (§22.2).
   */
  async commonDir(cwd: string): Promise<string | undefined> {
    const r = await this.raw(cwd, ['rev-parse', '--path-format=absolute', '--git-common-dir']);
    const dir = r.stdout.trim();
    return r.code === 0 && dir !== '' ? dir : undefined;
  }

  pathFor(taskId: string): string {
    return join(this.d.worktreesDir, taskId);
  }

  isOwned(path: string): boolean {
    const rel = relative(this.d.worktreesDir, path);
    return rel !== '' && !rel.startsWith('..') && !isAbsolute(rel) && !rel.includes('/');
  }

  ensure(taskId: TaskId): Promise<EnsuredWorktree> {
    const running = this.inflight.get(taskId);
    if (running !== undefined) return running;
    const p = this.doEnsure(taskId).finally(() => this.inflight.delete(taskId));
    this.inflight.set(taskId, p);
    return p;
  }

  private async doEnsure(taskId: TaskId): Promise<EnsuredWorktree> {
    const rec = this.d.core.query.worktrees.forTask(taskId);
    const path = this.pathFor(taskId);
    const branch = branchOf(taskId);
    if (rec?.removedAt === null && (await this.isWorktree(rec.path))) {
      return { path: rec.path, branch: rec.branch, baseSha: rec.baseSha, created: false };
    }
    const repo = await this.repoRoot();
    // A worktree directory deleted by hand leaves a registration that blocks `worktree add`.
    await this.g(repo, ['worktree', 'prune']);
    await this.clearStaleDir(path);
    await mkdir(this.d.worktreesDir, { recursive: true, mode: 0o700 });

    let baseSha: string;
    if (await this.branchExists(repo, branch)) {
      // Unarchived (or the row was lost): the branch holds the task's work, check it out again.
      baseSha = rec?.baseSha ?? (await this.g(repo, ['rev-parse', `refs/heads/${branch}`]));
      await this.g(repo, ['worktree', 'add', '--quiet', path, branch]);
    } else {
      baseSha = await this.defaultSha(repo);
      await this.g(repo, ['worktree', 'add', '--quiet', '-b', branch, path, baseSha]);
    }
    this.d.core.cmd.worktrees.record(
      { actor: 'system', now: this.now() },
      { taskId, repo, path, branch, baseSha },
    );
    this.d.log.info('worktree ready', { taskId, path, branch, baseSha });
    return { path, branch, baseSha, created: true };
  }

  /** The workspace's top level; a workspace that is not a git repository cannot host task runs. */
  async repoRoot(): Promise<string> {
    const r = await this.raw(this.d.workspace, ['rev-parse', '--show-toplevel']);
    if (r.code !== 0) {
      throw new CaptainError(
        'validation',
        `workspace ${this.d.workspace} is not a git repository`,
        'task runs work in a git worktree; start captaind in a repository (CAPTAIN_WORKSPACE)',
      );
    }
    return r.stdout.trim();
  }

  /** The default branch: origin/HEAD's name when set, else main/master, else HEAD. Local first. */
  async defaultRef(repo: string): Promise<string> {
    const head = await this.raw(repo, [
      'symbolic-ref',
      '--quiet',
      '--short',
      'refs/remotes/origin/HEAD',
    ]);
    const names = head.code === 0 ? [head.stdout.trim().replace(/^origin\//, '')] : [];
    names.push('main', 'master');
    for (const name of names) {
      if (await this.branchExists(repo, name)) return `refs/heads/${name}`;
    }
    if (head.code === 0) return head.stdout.trim();
    return 'HEAD';
  }

  private async defaultSha(repo: string): Promise<string> {
    const ref = await this.defaultRef(repo);
    const r = await this.raw(repo, ['rev-parse', '--verify', '--quiet', `${ref}^{commit}`]);
    if (r.code !== 0) {
      throw new CaptainError(
        'validation',
        `${repo} has no commit on its default branch to start a worktree from`,
      );
    }
    return r.stdout.trim();
  }

  private async branchExists(repo: string, name: string): Promise<boolean> {
    const r = await this.raw(repo, ['rev-parse', '--verify', '--quiet', `refs/heads/${name}`]);
    return r.code === 0;
  }

  private async isWorktree(path: string): Promise<boolean> {
    if (!(await exists(path))) return false;
    const r = await this.raw(path, ['rev-parse', '--show-toplevel']);
    return r.code === 0 && r.stdout.trim() !== '' && (await samePath(r.stdout.trim(), path));
  }

  /** An empty leftover directory is removed; anything else is the person's to look at. */
  private async clearStaleDir(path: string): Promise<void> {
    if (!(await exists(path))) return;
    const entries = await readdir(path);
    if (entries.length === 0) {
      await rmdir(path);
      return;
    }
    throw new CaptainError(
      'conflict',
      `${path} exists but is not a worktree of this repository`,
      'move it away; Captain does not delete directories it cannot account for',
    );
  }

  /** Uncommitted and untracked files in a worktree; [] when it is gone. */
  async dirtyFiles(path: string): Promise<string[]> {
    if (!(await exists(path))) return [];
    const out = await this.g(path, ['status', '--porcelain=v1', '--untracked-files=all']);
    return out === '' ? [] : out.split('\n').map((l) => l.slice(3));
  }

  async inspect(taskRef: string): Promise<SubtreeWorktrees> {
    const recs = this.d.core.query.worktrees.inSubtree(taskRef);
    const out: SubtreeWorktrees = { live: [], dirty: [], merged: [], unmerged: [] };
    if (recs.length === 0) return out;
    const repo = await this.repoRoot();
    const base = await this.defaultRef(repo);
    for (const w of recs) {
      if (w.removedAt === null && (await exists(w.path))) {
        out.live.push(w);
        const files = await this.dirtyFiles(w.path);
        if (files.length > 0) out.dirty.push({ path: w.path, files });
      }
      if (!(await this.branchExists(repo, w.branch))) continue;
      const anc = await this.raw(repo, [
        'merge-base',
        '--is-ancestor',
        `refs/heads/${w.branch}`,
        base,
      ]);
      (anc.code === 0 ? out.merged : out.unmerged).push(w.branch);
    }
    return out;
  }

  /** Refuse unless clean or forced (§5.9): uncommitted work is never removed silently. */
  static refuseDirty(state: SubtreeWorktrees, force: boolean | undefined): void {
    if (force === true || state.dirty.length === 0) return;
    throw new CaptainError(
      'forbidden',
      `${state.dirty.length} worktree(s) have uncommitted changes: ${state.dirty.map((d) => d.path).join(', ')}`,
      'commit or stash them, or pass --force to remove them anyway',
      { dirtyWorktrees: state.dirty },
    );
  }

  /** Remove one worktree directory (archive or a delete's cleanup). The branch stays. */
  async remove(path: string, opts: { force: boolean }): Promise<void> {
    if (!this.isOwned(path)) throw new Error(`${path} is not under ${this.d.worktreesDir}`);
    const repo = await this.repoRoot();
    if (await exists(path)) {
      const r = await this.raw(repo, [
        'worktree',
        'remove',
        ...(opts.force ? ['--force'] : []),
        path,
      ]);
      if (r.code !== 0 && (await exists(path))) {
        throw new CaptainError('conflict', `git could not remove ${path}: ${r.stderr.trim()}`);
      }
    }
    await this.g(repo, ['worktree', 'prune']);
    await this.d.onRemoved?.(path);
    this.d.log.info('worktree removed', { path });
  }

  /** Archive: every live worktree of the subtree goes; rows stay with their branches. */
  async removeSubtree(state: SubtreeWorktrees, force: boolean): Promise<number> {
    let n = 0;
    for (const w of state.live) {
      await this.remove(w.path, { force });
      this.d.core.cmd.worktrees.markRemoved(
        { actor: 'system', now: this.now() },
        { taskId: w.taskId },
      );
      n++;
    }
    return n;
  }

  async deleteBranch(name: string): Promise<void> {
    const repo = await this.repoRoot();
    if (!(await this.branchExists(repo, name))) return;
    await this.g(repo, ['branch', '-D', name]);
  }

  /** Worktree and branch items of a delete's cleanup job (§5.9 step 3); files are the runs domain's. */
  async purge(job: CleanupJob): Promise<{ target: string; error?: string }[]> {
    const results: { target: string; error?: string }[] = [];
    for (const item of job.items) {
      if (item.done || (item.kind !== 'worktree' && item.kind !== 'branch')) continue;
      try {
        if (item.kind === 'worktree') await this.remove(item.target, { force: true });
        else await this.deleteBranch(item.target);
        results.push({ target: item.target });
      } catch (err) {
        results.push({
          target: item.target,
          error: err instanceof Error ? err.message : String(err),
        });
      }
    }
    return results;
  }

  /** Remove one orphaned worktree directory, after checking again that it still is one. */
  async removeOrphan(path: string): Promise<boolean> {
    if (!(await this.orphans()).includes(path)) return false;
    const repo = await this.repoRoot().catch(() => null);
    // Registered with the repository: let git drop it; otherwise it is just a directory.
    if (repo !== null) await this.raw(repo, ['worktree', 'remove', '--force', path]);
    await rm(path, { recursive: true, force: true });
    if (repo !== null) await this.raw(repo, ['worktree', 'prune']);
    await this.d.onRemoved?.(path);
    return true;
  }

  /**
   * Directories under worktreesDir no task accounts for (§5.9 step 4). Listed, never deleted: a
   * wrong guess would destroy work.
   */
  async orphans(): Promise<string[]> {
    let names: string[];
    try {
      names = await readdir(this.d.worktreesDir);
    } catch {
      return [];
    }
    const known = new Set(
      this.d.core.query.worktrees
        .all()
        .filter((w) => w.removedAt === null)
        .map((w) => w.path),
    );
    const out: string[] = [];
    for (const name of names.sort()) {
      const path = join(this.d.worktreesDir, name);
      if (!known.has(path)) out.push(path);
    }
    return out;
  }
}

async function exists(path: string): Promise<boolean> {
  try {
    await stat(path);
    return true;
  } catch {
    return false;
  }
}

async function samePath(a: string, b: string): Promise<boolean> {
  try {
    return (await realpath(a)) === (await realpath(b));
  } catch {
    return false;
  }
}
