import { mkdir, readdir, realpath, rm, rmdir, stat } from 'node:fs/promises';
import { isAbsolute, join, relative } from 'node:path';
import type { CleanupJob, Core, WorktreeRecord } from '@captain/core';
import { CaptainError, type TaskId } from '@captain/protocol';
import type { Logger } from '../../log.ts';
import { git, gitOk, type GitOptions } from './git.ts';

export interface WorktreeDeps {
  core: Core;
  /**
   * The directory Captain works in (§15.1): a repository, or a directory of repositories that
   * top-level tasks pick from with `repo`.
   */
  workspace: string;
  /** ~/.captain/worktrees: the only place Captain creates or removes worktrees. */
  worktreesDir: string;
  log: Logger;
  gitEnv?: GitOptions['env'];
  /** A worktree directory is gone: drop what was granted for it (Claude trust, §8.2). */
  onRemoved?: (path: string) => Promise<void>;
  now?: () => string;
  /**
   * `tree` (default, §19.3): a subtask's branch is cut from its parent's branch, and a finished
   * subtask is merged back into it. `direct`: every task branch is cut from the default branch.
   */
  integration?: () => IntegrationMode;
}

export type IntegrationMode = 'tree' | 'direct';

/** Why a finished subtask is not on its parent's branch yet. */
export interface MergeProblem {
  taskId: TaskId;
  parentId: TaskId;
  branch: string;
  into: string;
  /** Files both sides changed, when it is a conflict. */
  conflicts: string[];
  detail: string;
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
  /** The subtree's repository; null when it has no worktree. */
  repo: string | null;
  /** Live worktrees with uncommitted or untracked files: `path: file, file…`. */
  dirty: { path: string; files: string[] }[];
  /** Task branches that still exist, split by whether the default branch contains them. */
  merged: string[];
  unmerged: string[];
}

export const branchOf = (taskId: string): string => `captain/${taskId}`;

/**
 * One git worktree per task (issue #58, §19.3): `<worktreesDir>/<task>` on branch `captain/<task>`.
 * A top-level task's branch is cut from the default branch and is its tree's integration branch; a
 * subtask's is cut from its parent's, after every finished sibling has been merged into it, so a
 * task that waits on another starts with that work (Mac mini 12/16: without it, workers
 * cherry-picked from each other and no branch held the whole result). A run's cwd is its worktree.
 */
export class Worktrees {
  private readonly d: WorktreeDeps;
  private readonly now: () => string;
  /** One ensure per task at a time: two runs started together must not both `worktree add`. */
  private readonly inflight = new Map<string, Promise<EnsuredWorktree>>();
  /** Merges into one parent branch run one at a time. */
  private readonly merging = new Map<string, Promise<unknown>>();
  /** Told about a finished subtask that could not be merged (an ask, set at startup). */
  onMergeProblem: ((problem: MergeProblem) => void) | null = null;
  private readonly reported = new Set<string>();

  constructor(deps: WorktreeDeps) {
    this.d = deps;
    this.now = deps.now ?? (() => new Date().toISOString());
  }

  /** The environment git runs with, for other read-only git callers (code.*). */
  get gitEnv(): GitOptions['env'] {
    return this.d.gitEnv;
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
    const repo = rec?.repo ?? (await this.repoFor(taskId));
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
      baseSha = await this.cutPoint(repo, taskId);
      await this.g(repo, ['worktree', 'add', '--quiet', '-b', branch, path, baseSha]);
    }
    this.d.core.cmd.worktrees.record(
      { actor: 'system', now: this.now() },
      { taskId, repo, path, branch, baseSha },
    );
    this.d.log.info('worktree ready', { taskId, path, branch, baseSha });
    return { path, branch, baseSha, created: true };
  }

  /** `tree` unless config.json says `git.integration: "direct"`. */
  mode(): IntegrationMode {
    return this.d.integration?.() ?? 'tree';
  }

  /** Where a new task branch starts: its parent's branch with finished siblings merged in. */
  private async cutPoint(repo: string, taskId: TaskId): Promise<string> {
    const { task } = this.d.core.query.tasks.get({ id: taskId });
    if (task.parentId === null || this.mode() === 'direct') return this.defaultSha(repo);
    const parent = await this.ensure(task.parentId);
    await this.integrate(task.parentId);
    return this.g(repo, ['rev-parse', `refs/heads/${parent.branch}`]);
  }

  /**
   * Merge every finished (done) child of `parentId` that is not on the parent's branch yet, in its
   * worktree, one merge commit each (§19.3). A conflict is aborted and reported, never resolved here.
   */
  integrate(parentId: TaskId): Promise<MergeProblem[]> {
    const prev = this.merging.get(parentId) ?? Promise.resolve();
    const next = prev.catch(() => undefined).then(() => this.doIntegrate(parentId));
    this.merging.set(parentId, next);
    void next.finally(() => {
      if (this.merging.get(parentId) === next) this.merging.delete(parentId);
    });
    return next;
  }

  private async doIntegrate(parentId: TaskId): Promise<MergeProblem[]> {
    if (this.mode() === 'direct') return [];
    const core = this.d.core;
    const children = core.query.worktrees.all().filter((w) => {
      const { task } = core.query.tasks.get({ id: w.taskId });
      return task.parentId === parentId && task.intent === 'done';
    });
    if (children.length === 0) return [];
    const parent = await this.ensure(parentId);
    const repo = await this.repoFor(parentId);
    const problems: MergeProblem[] = [];
    for (const child of children) {
      if (!(await this.branchExists(repo, child.branch))) continue;
      const contained = await this.raw(repo, [
        'merge-base',
        '--is-ancestor',
        `refs/heads/${child.branch}`,
        `refs/heads/${parent.branch}`,
      ]);
      if (contained.code === 0) continue;
      const { task } = core.query.tasks.get({ id: child.taskId });
      const problem = await this.mergeOne(parent.path, child.branch, task.title);
      if (problem === null) {
        const sha = await this.g(parent.path, ['rev-parse', 'HEAD']);
        core.cmd.worktrees.markMerged(
          { actor: 'system', now: this.now() },
          { taskId: child.taskId, mergedSha: sha },
        );
        this.d.log.info('subtask merged into its parent branch', {
          task: child.taskId,
          into: parent.branch,
          sha,
        });
        continue;
      }
      const p: MergeProblem = {
        taskId: child.taskId,
        parentId,
        branch: child.branch,
        into: parent.branch,
        ...problem,
      };
      problems.push(p);
      const head = await this.g(repo, ['rev-parse', `refs/heads/${child.branch}`]);
      const into = await this.g(repo, ['rev-parse', `refs/heads/${parent.branch}`]);
      const key = `${child.taskId}:${head}:${into}`;
      if (!this.reported.has(key)) {
        this.reported.add(key);
        this.onMergeProblem?.(p);
      }
    }
    return problems;
  }

  /** One `git merge --no-ff`; null when it merged, else what went wrong (the merge is aborted). */
  private async mergeOne(
    cwd: string,
    branch: string,
    title: string,
  ): Promise<{ conflicts: string[]; detail: string } | null> {
    // The person's identity when git has one, else a plain Captain one: the merge must not fail
    // for want of user.name on a fresh machine.
    const ident = await this.raw(cwd, ['var', 'GIT_COMMITTER_IDENT']);
    const who =
      ident.code === 0 ? [] : ['-c', 'user.name=Captain', '-c', 'user.email=captain@localhost'];
    const r = await this.raw(cwd, [
      ...who,
      'merge',
      '--no-ff',
      '--no-edit',
      '-m',
      `Merge ${branch}: ${title}`,
      `refs/heads/${branch}`,
    ]);
    if (r.code === 0) return null;
    const unmerged = await this.raw(cwd, ['diff', '--name-only', '--diff-filter=U']);
    const conflicts = unmerged.stdout.split('\n').filter((l) => l.trim() !== '');
    const merging = await this.raw(cwd, ['rev-parse', '--verify', '--quiet', 'MERGE_HEAD']);
    if (merging.code === 0) await this.raw(cwd, ['merge', '--abort']);
    return { conflicts, detail: `${r.stdout}${r.stderr}`.trim() };
  }

  /**
   * Record the commits on a task's own line of work: first-parent, without merges, from its base.
   * On a parent's branch that leaves its own commits, not the subtasks merged into it.
   */
  async scanCommits(taskId: TaskId, runId: string | null): Promise<number> {
    const rec = this.d.core.query.worktrees.forTask(taskId);
    if (rec?.removedAt !== null || !(await this.isWorktree(rec.path))) return 0;
    const r = await this.raw(rec.path, [
      'rev-list',
      '--reverse',
      '--first-parent',
      '--no-merges',
      `${rec.baseSha}..HEAD`,
    ]);
    if (r.code !== 0) return 0;
    const shas = r.stdout.split('\n').filter((l) => /^[0-9a-f]{40,64}$/.test(l.trim()));
    if (shas.length === 0) return 0;
    return this.d.core.cmd.worktrees.recordCommits(
      { actor: 'system', now: this.now() },
      { taskId, runId, shas },
    ).result.added;
  }

  /** HEAD and `git status --porcelain` (ignored files left out): what a verifier must not change. */
  async state(path: string): Promise<string> {
    const head = await this.raw(path, ['rev-parse', 'HEAD']);
    const status = await this.raw(path, ['status', '--porcelain', '--untracked-files=all']);
    return `${head.stdout.trim()}\n${status.stdout}`;
  }

  /**
   * The repository a task's tree works in (§15.1): where its worktree was made, else its top-level
   * task's `repo` resolved against the workspace. null: the workspace itself.
   */
  async repoFor(taskId: string | null): Promise<string> {
    if (taskId === null) return this.resolveRepo(null);
    const rec = this.d.core.query.worktrees.forTask(taskId);
    if (rec !== null) return rec.repo;
    let { task } = this.d.core.query.tasks.get({ id: taskId });
    while (task.parentId !== null) task = this.d.core.query.tasks.get({ id: task.parentId }).task;
    return this.resolveRepo(task.repo);
  }

  /**
   * A repository's top level, or its git directory when it is bare (worktrees can be added to a
   * bare repository: Luke's ~/repos holds some). A name is a directory under the workspace.
   */
  async resolveRepo(repo: string | null): Promise<string> {
    const dir =
      repo === null ? this.d.workspace : isAbsolute(repo) ? repo : join(this.d.workspace, repo);
    const top = await this.raw(dir, ['rev-parse', '--show-toplevel']);
    if (top.code === 0 && top.stdout.trim() !== '') return top.stdout.trim();
    const bare = await this.raw(dir, ['rev-parse', '--is-bare-repository']);
    if (bare.code === 0 && bare.stdout.trim() === 'true') {
      return this.g(dir, ['rev-parse', '--absolute-git-dir']);
    }
    if (repo === null) {
      throw new CaptainError(
        'validation',
        `workspace ${this.d.workspace} is not a git repository`,
        'give the top-level task the repository to work in: capi task set <id> --repo <directory under the workspace>',
      );
    }
    throw new CaptainError(
      'validation',
      `${dir} is not a git repository`,
      'repo is a directory under the workspace, or an absolute path, holding a git repository',
    );
  }

  /** The repository a worktree directory belongs to: its row, else git's own record in it. */
  private async repoOfWorktree(path: string): Promise<string | null> {
    const rec = this.d.core.query.worktrees.all().find((w) => w.path === path);
    if (rec !== undefined) return rec.repo;
    if (!(await exists(path))) return null;
    const common = await this.commonDir(path);
    return common !== undefined && !(await samePath(common, join(path, '.git'))) ? common : null;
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

  async branchExists(repo: string, name: string): Promise<boolean> {
    const r = await this.raw(repo, ['rev-parse', '--verify', '--quiet', `refs/heads/${name}`]);
    return r.code === 0;
  }

  /** The directory exists and is the top level of a git worktree (not a leftover folder). */
  async isWorktree(path: string): Promise<boolean> {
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
    const first = recs[0];
    const out: SubtreeWorktrees = { repo: null, live: [], dirty: [], merged: [], unmerged: [] };
    if (first === undefined) return out;
    // A tree has one repository (core refuses changing it once a worktree exists).
    const repo = first.repo;
    out.repo = repo;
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
    const repo = await this.repoOfWorktree(path);
    if (repo === null) {
      // Neither a row nor git knows it: only a directory is left.
      await rm(path, { recursive: true, force: true });
      await this.d.onRemoved?.(path);
      return;
    }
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

  /** `<repo>::<branch>` from branchTarget, or a bare branch name of the workspace's repository. */
  async deleteBranch(target: string): Promise<void> {
    const at = target.lastIndexOf('::');
    const repo = at === -1 ? await this.repoFor(null) : target.slice(0, at);
    const name = at === -1 ? target : target.slice(at + 2);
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
    const repo = await this.repoOfWorktree(path);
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

/** A cleanup item for a task branch: the branch name alone is ambiguous across repositories. */
export function branchTarget(repo: string | null, branch: string): string {
  return repo === null ? branch : `${repo}::${branch}`;
}
