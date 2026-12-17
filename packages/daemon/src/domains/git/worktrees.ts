import { lstat, mkdir, readdir, realpath, rm, rmdir, stat } from 'node:fs/promises';
import { isAbsolute, join, relative } from 'node:path';
import type { CleanupJob, Core, WorktreeRecord } from '@captain/core';
import { CaptainError, type Task, type TaskId } from '@captain/protocol';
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

/**
 * Where a task runs (§15.2): its git worktree, or, when its tree works in no repository, the plain
 * directory Captain made for the whole tree.
 */
export type TaskPlace =
  | { kind: 'git'; path: string; branch: string; baseSha: string; repo: string }
  | { kind: 'plain'; path: string; rootId: TaskId };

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
  /**
   * The plain directory of a tree without a repository (§15.2), when the subtree is that whole tree
   * and the directory exists. Its files are the tree's only copy of the work: archive keeps it, and
   * delete removes it only when it is empty or forced.
   */
  plain: { path: string; files: string[] } | null;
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

  /**
   * The git directory of `origin` when it is a repository on this disk (a path or file:// URL),
   * absolute; undefined for a network remote or none. A worker's `git push` writes into it.
   */
  async localOriginDir(cwd: string): Promise<string | undefined> {
    const r = await this.raw(cwd, ['remote', 'get-url', '--push', 'origin']);
    const url = r.stdout.trim();
    if (r.code !== 0 || url === '') return undefined;
    const path = url.startsWith('file://')
      ? decodeURIComponent(url.slice('file://'.length))
      : isAbsolute(url)
        ? url
        : undefined;
    if (path === undefined) return undefined;
    const dir = await this.raw(path, ['rev-parse', '--path-format=absolute', '--git-common-dir']);
    const out = dir.stdout.trim();
    if (dir.code !== 0 || out === '') return undefined;
    // Seatbelt matches real paths: /tmp is /private/tmp on macOS.
    return realpath(out).catch(() => out);
  }

  pathFor(taskId: string): string {
    return join(this.d.worktreesDir, taskId);
  }

  isOwned(path: string): boolean {
    const rel = relative(this.d.worktreesDir, path);
    return rel !== '' && !rel.startsWith('..') && !isAbsolute(rel) && !rel.includes('/');
  }

  /** The top-level task of a task's tree. */
  private rootOf(taskId: string): Task {
    let { task } = this.d.core.query.tasks.get({ id: taskId });
    while (task.parentId !== null) task = this.d.core.query.tasks.get({ id: task.parentId }).task;
    return task;
  }

  /**
   * Every directory the task's tree runs agents in, made or not: its plain directory, or the
   * worktree of each of its tasks still to be finished (finished ones have run already).
   */
  treeDirs(taskId: string): string[] {
    const root = this.rootOf(taskId);
    if (root.noRepo) return [this.pathFor(root.id)];
    const { nodes } = this.d.core.query.tasks.tree({ rootId: root.id });
    return nodes
      .filter((n) => n.id === taskId || (n.intent !== 'done' && n.intent !== 'cancelled'))
      .map((n) => this.pathFor(n.id));
  }

  /** The task's tree works in no repository (§15.2). */
  isPlain(taskId: string): boolean {
    return this.rootOf(taskId).noRepo;
  }

  /**
   * Where a task runs, made if missing: its worktree, or its tree's plain directory (§15.2). The
   * plain directory sits where the root's worktree would, so trust, orphan scans and removal treat
   * it like one.
   */
  async place(taskId: TaskId): Promise<TaskPlace> {
    const root = this.rootOf(taskId);
    if (!root.noRepo)
      return { kind: 'git', ...(await this.ensure(taskId)), repo: await this.repoFor(taskId) };
    const path = this.pathFor(root.id);
    await mkdir(this.d.worktreesDir, { recursive: true, mode: 0o700 });
    await mkdir(path, { recursive: true, mode: 0o700 });
    return { kind: 'plain', path, rootId: root.id };
  }

  ensure(taskId: TaskId): Promise<EnsuredWorktree> {
    if (this.isPlain(taskId)) {
      // Every git caller must go through place() for such a tree; this one did not.
      return Promise.reject(
        new CaptainError('validation', `task ${taskId}'s tree works in no repository`),
      );
    }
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
    // Cleanup only: callers handle the failure. A bare `.finally` would rethrow it into a promise
    // nobody awaits, and an unhandled rejection ends captaind (archive during a merge, 12/17).
    const done = () => {
      if (this.merging.get(parentId) === next) this.merging.delete(parentId);
    };
    next.then(done, done);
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

  /** The task worktree's HEAD, or null without a live worktree: merge commits move it too. */
  async head(taskId: TaskId): Promise<string | null> {
    const rec = this.d.core.query.worktrees.forTask(taskId);
    if (rec?.removedAt !== null || !(await this.isWorktree(rec.path))) return null;
    const r = await this.raw(rec.path, ['rev-parse', 'HEAD']);
    return r.code === 0 ? r.stdout.trim() : null;
  }

  /**
   * What a verifier must not change: for a worktree, HEAD and `git status --porcelain` (ignored
   * files left out); for a plain directory, every file's path, size and modification time.
   */
  async stateOf(place: TaskPlace): Promise<string> {
    return place.kind === 'git' ? this.state(place.path) : plainState(place.path);
  }

  /**
   * Undo what a verifier changed in a worktree, given `state` from before it ran (#175: `xxd a b`
   * overwrote b). Only paths that were clean before are touched, so a worker's uncommitted work is
   * never thrown away; a moved HEAD or a path that was already dirty is left for the person.
   * True when the worktree is back to `before`.
   */
  async restore(place: TaskPlace, before: string): Promise<boolean> {
    if (place.kind !== 'git') return false;
    const now = await this.state(place.path);
    if (now === before) return true;
    const [headBefore = '', ...was] = before.split('\n');
    const [headNow = '', ...is] = now.split('\n');
    if (headBefore !== headNow) return false;
    const pathOf = (line: string) => line.slice(3).split('\t')[0] ?? '';
    const dirtyBefore = new Set(was.filter((l) => l !== '').map(pathOf));
    const tracked: string[] = [];
    const untracked: string[] = [];
    for (const line of is.filter((l) => l !== '' && !was.includes(l))) {
      const path = pathOf(line);
      // A rename, a path dirty before, or one outside the tree: not ours to undo.
      if (
        path.includes(' -> ') ||
        path.startsWith('"') ||
        dirtyBefore.has(path) ||
        path.startsWith('..')
      ) {
        return false;
      }
      if (line.startsWith('??')) untracked.push(path);
      else tracked.push(path);
    }
    if (tracked.length > 0) {
      const r = await this.raw(place.path, ['checkout', 'HEAD', '--', ...tracked]);
      if (r.code !== 0) return false;
    }
    for (const path of untracked) {
      await rm(join(place.path, path), { recursive: true, force: true });
    }
    return (await this.state(place.path)) === before;
  }

  /**
   * HEAD and `git status --porcelain` (ignored files left out): what a verifier must not change.
   * Each dirty file also carries its content hash: a file already modified stays ` M` whatever is
   * appended to it, so status alone missed a verifier's edit to it (#177).
   */
  async state(path: string): Promise<string> {
    const head = await this.raw(path, ['rev-parse', 'HEAD']);
    const status = await this.raw(path, ['status', '--porcelain', '--untracked-files=all']);
    const lines = status.stdout.split('\n').filter((l) => l !== '');
    const hashable: string[] = [];
    for (const l of lines) {
      const p = statusPath(l);
      if (p !== null && !isDeletion(l) && hashable.length < HASHED_PATHS_LIMIT) hashable.push(p);
    }
    const hashes = new Map<string, string>();
    for (let i = 0; i < hashable.length; i += HASH_BATCH) {
      const batch = hashable.slice(i, i + HASH_BATCH);
      const r = await this.raw(path, ['hash-object', '--no-filters', '--', ...batch]);
      // A file gone between status and hashing leaves no hash; the line still compares by status.
      if (r.code !== 0) continue;
      r.stdout
        .split('\n')
        .filter((h) => h !== '')
        .forEach((h, j) => {
          const p = batch[j];
          if (p !== undefined) hashes.set(p, h);
        });
    }
    const out = lines.map((l) => {
      const p = statusPath(l);
      const h = p === null ? undefined : hashes.get(p);
      return h === undefined ? l : `${l}\t${h}`;
    });
    return `${head.stdout.trim()}\n${out.map((l) => `${l}\n`).join('')}`;
  }

  /**
   * The repository a task's tree works in (§15.1): where its worktree was made, else its top-level
   * task's `repo` resolved against the workspace. null: the workspace itself.
   */
  async repoFor(taskId: string | null): Promise<string> {
    if (taskId === null) return this.resolveRepo(null);
    const rec = this.d.core.query.worktrees.forTask(taskId);
    if (rec !== null) return rec.repo;
    const root = this.rootOf(taskId);
    if (root.noRepo) {
      throw new CaptainError(
        'validation',
        `task ${taskId}'s tree works in no repository`,
        'it has no branch, diff or commits; its files are in its plain directory',
      );
    }
    // The person reads this error in a stuck ask: it names the command that fixes it (Mac mini 12/17).
    await this.requireRepo({ taskId });
    return this.resolveRepo(root.repo);
  }

  /**
   * A tree's repository must be settled before its work can run (§15.2; Luke 12/17: a tree
   * approved in a workspace of repositories failed only when its first subtask started). Passes
   * for a tree with no repository; otherwise the repository must resolve. `title` names a task
   * that does not exist yet.
   */
  async requireRepo(
    of: { taskId: string } | { title: string; repo: string | null; noRepo: boolean },
  ): Promise<void> {
    const root = 'taskId' in of ? this.rootOf(of.taskId) : null;
    const want = root ?? ('taskId' in of ? null : of);
    if (want === null) return;
    if (want.noRepo) return;
    try {
      await this.resolveRepo(want.repo);
    } catch (err) {
      if (!(err instanceof CaptainError) || err.code !== 'validation') throw err;
      const name = root === null ? `"${want.title}"` : `"${root.title}" (${root.id})`;
      throw new CaptainError(
        'validation',
        `${name} has no repository to run in: ${err.message}`,
        root === null
          ? 'give it --repo <directory under the workspace>, or --no-repo when the work is not code in a repository (`capi repos` lists them)'
          : `capi task set ${root.id} --repo <directory under the workspace> --expect-version ${String(root.version)}, or --no-repo when the work is not code in a repository (\`capi repos\` lists them)`,
      );
    }
  }

  /** The workspace and the repositories directly under it (system.repos). */
  async repos(): Promise<{ workspace: string; workspaceIsRepo: boolean; repos: string[] }> {
    const ws = this.d.workspace;
    const isRepo = async (dir: string) => {
      const r = await this.raw(dir, ['rev-parse', '--git-dir']);
      if (r.code !== 0) return false;
      // A directory inside the workspace's own repository is not a repository of its own.
      const top = await this.raw(dir, ['rev-parse', '--show-toplevel']);
      if (top.code === 0 && top.stdout.trim() !== '') return samePath(top.stdout.trim(), dir);
      const bare = await this.raw(dir, ['rev-parse', '--is-bare-repository']);
      return bare.code === 0 && bare.stdout.trim() === 'true';
    };
    let names: string[];
    try {
      names = (await readdir(ws, { withFileTypes: true }))
        .filter((e) => e.isDirectory() && !e.name.startsWith('.'))
        .map((e) => e.name);
    } catch {
      names = [];
    }
    const repos: string[] = [];
    for (const name of names.sort()) if (await isRepo(join(ws, name))) repos.push(name);
    return { workspace: ws, workspaceIsRepo: await isRepo(ws), repos };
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
    const out: SubtreeWorktrees = {
      repo: null,
      live: [],
      dirty: [],
      merged: [],
      unmerged: [],
      plain: null,
    };
    const { task } = this.d.core.query.tasks.get({ id: taskRef });
    if (task.parentId === null && task.noRepo && (await exists(this.pathFor(task.id)))) {
      const path = this.pathFor(task.id);
      out.plain = { path, files: await plainFiles(path, 20) };
    }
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

  /** Remove a tree's plain directory (§15.2): no git is involved, whatever encloses it. */
  async removePlain(path: string): Promise<void> {
    if (!this.isOwned(path)) throw new Error(`${path} is not under ${this.d.worktreesDir}`);
    await rm(path, { recursive: true, force: true });
    await this.d.onRemoved?.(path);
    this.d.log.info('plain directory removed', { path });
  }

  /**
   * The repository a task's tree works in, for showing it (task.delete --dry-run): null for a tree
   * without one, or when its repository doesn't resolve (gone, or never set in a workspace that
   * isn't a repository).
   */
  async repoOfTree(taskId: string): Promise<string | null> {
    const root = this.rootOf(taskId);
    if (root.noRepo) return null;
    try {
      return await this.resolveRepo(root.repo);
    } catch {
      return null;
    }
  }

  /** A task's tree's plain directory, when the tree works in no repository (§15.2); not made here. */
  plainPathOf(taskId: string): string | null {
    const root = this.rootOf(taskId);
    return root.noRepo ? this.pathFor(root.id) : null;
  }

  /** Files under a plain directory, relative and sorted, at most `limit` (code.tree). */
  listPlain(path: string, limit: number): Promise<string[]> {
    return plainFiles(path, limit);
  }

  /** `path` is the plain directory of a tree without a repository (§15.2). */
  isPlainPath(path: string): boolean {
    return this.isOwned(path) && this.isPlainDirOf(relative(this.d.worktreesDir, path));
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
      if (!known.has(path) && !this.isPlainDirOf(name)) out.push(path);
    }
    return out;
  }

  /** `name` is a top-level task without a repository: the directory is its tree's (§15.2). */
  private isPlainDirOf(name: string): boolean {
    try {
      const { task } = this.d.core.query.tasks.get({ id: name });
      return task.id === name && task.parentId === null && task.noRepo;
    } catch {
      return false;
    }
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

/** Up to `limit` files under a directory, relative, sorted; [] when it is gone. */
async function plainFiles(dir: string, limit: number): Promise<string[]> {
  const out: string[] = [];
  await walk(dir, '', (rel) => {
    out.push(rel);
    return out.length < limit;
  });
  return out.sort();
}

/** Every file's path, size and mtime under a plain directory: changes when any file does. */
/** The path of a porcelain v1 line, or null for a rename or a quoted (unusual) path. */
function statusPath(line: string): string | null {
  const p = line.slice(3);
  return p.includes(' -> ') || p.startsWith('"') ? null : p;
}

function isDeletion(line: string): boolean {
  return line.startsWith('D') || line[1] === 'D';
}

const HASH_BATCH = 200;
/** A worktree with more dirty files than this compares the rest by status only. */
const HASHED_PATHS_LIMIT = 5_000;

async function plainState(dir: string): Promise<string> {
  const lines: string[] = [];
  await walk(dir, '', (rel, st) => {
    lines.push(`${rel}\t${String(st.size)}\t${String(st.mtimeMs)}`);
    return lines.length < PLAIN_STATE_LIMIT;
  });
  return lines.sort().join('\n');
}
const PLAIN_STATE_LIMIT = 50_000;

/** Depth-first over files (links are not followed); `visit` returns false to stop. */
async function walk(
  dir: string,
  rel: string,
  visit: (rel: string, st: { size: number; mtimeMs: number }) => boolean,
): Promise<boolean> {
  let entries;
  try {
    entries = await readdir(join(dir, rel), { withFileTypes: true });
  } catch {
    return true;
  }
  for (const e of entries.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0))) {
    const r = rel === '' ? e.name : `${rel}/${e.name}`;
    if (e.isDirectory()) {
      if (!(await walk(dir, r, visit))) return false;
      continue;
    }
    const st = await lstat(join(dir, r)).catch(() => null);
    if (st !== null && !visit(r, st)) return false;
  }
  return true;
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
