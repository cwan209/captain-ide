import { readFile, stat } from 'node:fs/promises';
import type { Core, WorktreeRecord } from '@captain/core';
import {
  CODE_DEFAULT_MAX_BYTES,
  CaptainError,
  type CodeDiff,
  type DiffFile,
  type DiffView,
  type ParsedParamsOf,
  type ResultOf,
  type TaskId,
} from '@captain/protocol';
import { git, gitOk, type GitOptions, type Worktrees } from '../git/index.ts';
import { cleanRel, inside, isFile, looksBinary } from './paths.ts';

export interface CodeDeps {
  core: Core;
  worktrees: Worktrees;
  gitEnv?: GitOptions['env'];
}

/** Every diff: git's own output only, never a driver from the repository (§22.5). */
const DIFF = ['diff', '--no-ext-diff', '--no-textconv', '--no-color', '-M'];
const TREE_LIMIT = 20_000;
const UNTRACKED_LIMIT = 2_000;
const SEARCH_TEXT_MAX = 400;

type Root =
  /** plain: a tree's directory without git (§15.2), read from the file system. */
  | { kind: 'worktree'; cwd: string; taskId: TaskId; plain?: true }
  | { kind: 'revision'; cwd: string; rev: string; taskId: TaskId | null };

interface Computed {
  view: DiffView;
  /** Where git runs: the live worktree, or the repository. */
  cwd: string;
  base: string | null;
  /** null: the working tree. */
  head: string | null;
  files: DiffFile[];
  note: string | null;
}

/**
 * The read-only code methods (§19.2–19.4): diffs per task by the branch model of §19.3, and files
 * as a task sees them. Nothing here writes to a worktree, the index or a ref.
 */
export class CodeService {
  private readonly d: CodeDeps;

  constructor(deps: CodeDeps) {
    this.d = deps;
  }

  private opts(timeoutMs?: number): GitOptions {
    return {
      ...(this.d.gitEnv === undefined ? {} : { env: this.d.gitEnv }),
      ...(timeoutMs === undefined ? {} : { timeoutMs }),
    };
  }

  private g(cwd: string, args: readonly string[]): Promise<string> {
    return gitOk(cwd, ['--literal-pathspecs', ...args], this.opts());
  }

  private raw(cwd: string, args: readonly string[], timeoutMs?: number) {
    return git(cwd, ['--literal-pathspecs', ...args], this.opts(timeoutMs));
  }

  /**
   * `-c` overrides that switch off every filter driver the repository configures. Reading a
   * working tree may run a clean filter, and the agent can write the repository's config.
   */
  private async noFilters(cwd: string): Promise<string[]> {
    const r = await git(cwd, ['config', '--name-only', '--get-regexp', '^filter\\.'], this.opts());
    const names = new Set<string>();
    for (const key of r.stdout.split('\n')) {
      const m = /^filter\.(.+)\.[^.]+$/.exec(key.trim());
      if (m?.[1] !== undefined) names.add(m[1]);
    }
    return [...names].flatMap((n) => [
      ...['clean', 'smudge', 'process'].flatMap((k) => ['-c', `filter.${n}.${k}=`]),
      ...['-c', `filter.${n}.required=false`],
    ]);
  }

  // --- code.diff ---------------------------------------------------------------------------------

  async diff(p: ParsedParamsOf<'code.diff'>): Promise<CodeDiff> {
    const { task } = this.d.core.query.tasks.get({ id: p.taskId });
    const path = p.path === undefined ? null : cleanRel(p.path);
    const max = p.maxBytes ?? CODE_DEFAULT_MAX_BYTES;
    if (this.d.worktrees.isPlain(task.id)) {
      return {
        taskId: task.id,
        view: 'none',
        base: null,
        head: null,
        files: [],
        pending: [],
        overlaps: [],
        patch: null,
        truncated: false,
        note: 'this tree works in no repository: no diff; its files are in its directory (code.tree)',
      };
    }
    // A tree lives in one repository (§15.1): the task's own.
    const repo = await this.d.worktrees.repoFor(task.id);
    const children = this.childWorktrees(task.id);

    if (children.length > 0) return this.treeDiff(repo, task.id, children, path, max);

    const c = await this.compute(repo, task.id);
    const out: CodeDiff = {
      taskId: task.id,
      view: c.view,
      base: c.base,
      head: c.head ?? (c.view === 'worktree' ? 'worktree' : null),
      files: c.files,
      pending: [],
      overlaps: [],
      patch: null,
      truncated: false,
      note: c.note,
    };
    if (path !== null && c.view !== 'none') Object.assign(out, await this.patchOf(c, path, max));
    return out;
  }

  /** The task's children that have had a worktree: the ones with a branch to show. */
  private childWorktrees(taskId: TaskId): WorktreeRecord[] {
    const core = this.d.core;
    return core.query.worktrees
      .all()
      .filter((w) => core.query.tasks.get({ id: w.taskId }).task.parentId === taskId);
  }

  /** The ref a task's branch is compared with: its parent's branch, else the default branch. */
  private async against(repo: string, taskId: TaskId): Promise<string> {
    const { task } = this.d.core.query.tasks.get({ id: taskId });
    if (task.parentId !== null && this.d.worktrees.mode() === 'tree') {
      const parent = this.d.core.query.worktrees.forTask(task.parentId);
      if (parent !== null && (await this.d.worktrees.branchExists(repo, parent.branch))) {
        return `refs/heads/${parent.branch}`;
      }
    }
    return this.d.worktrees.defaultRef(repo);
  }

  /** Where `head` left `against`; the recorded base when git can't tell (unrelated history). */
  private async forkPoint(
    cwd: string,
    against: string,
    head: string,
    fallback: string,
  ): Promise<string> {
    const r = await this.raw(cwd, ['merge-base', against, head]);
    return r.code === 0 && r.stdout.trim() !== '' ? r.stdout.trim() : fallback;
  }

  private async live(rec: WorktreeRecord | null): Promise<boolean> {
    return rec?.removedAt === null && (await this.d.worktrees.isWorktree(rec.path));
  }

  /** One task's own diff (no children): merged, live worktree, branch, or nothing. */
  private async compute(repo: string, taskId: TaskId): Promise<Computed> {
    const rec = this.d.core.query.worktrees.forTask(taskId);
    const none = (note: string): Computed => ({
      view: 'none',
      cwd: repo,
      base: null,
      head: null,
      files: [],
      note,
    });
    if (rec === null) return none('no worktree yet: the task has not run');

    if (rec.mergedSha !== null) {
      const head = rec.mergedSha;
      const base = `${head}^1`;
      const files = await this.listFiles(repo, [base, head]);
      return { view: 'merged', cwd: repo, base, head, files, note: null };
    }
    const against = await this.against(repo, taskId);
    if (await this.live(rec)) {
      const base = await this.forkPoint(rec.path, against, 'HEAD', rec.baseSha);
      const files = [
        ...(await this.listFiles(rec.path, [base], true)),
        ...(await this.untracked(rec.path)),
      ];
      return { view: 'worktree', cwd: rec.path, base, head: null, files, note: null };
    }
    if (await this.d.worktrees.branchExists(repo, rec.branch)) {
      const head = await this.g(repo, ['rev-parse', `refs/heads/${rec.branch}`]);
      const base = await this.forkPoint(repo, against, head, rec.baseSha);
      const files = await this.listFiles(repo, [base, head]);
      return { view: 'branch', cwd: repo, base, head, files, note: null };
    }
    return none(`branch ${rec.branch} is gone`);
  }

  /** §19.3 parent view: the whole branch, files marked by child, unmerged children listed apart. */
  private async treeDiff(
    repo: string,
    taskId: TaskId,
    children: readonly WorktreeRecord[],
    path: string | null,
    max: number,
  ): Promise<CodeDiff> {
    const core = this.d.core;
    const direct = this.d.worktrees.mode() === 'direct';
    const own = core.query.worktrees.forTask(taskId);
    let whole: Computed | null = null;
    if (own !== null && own.mergedSha !== null && !direct) {
      // Merged into its own parent: the branch now sits on the parent's, so a fork-point diff is
      // empty. Its merge commit holds the whole subtree's work, as for a merged leaf.
      const head = own.mergedSha;
      const base = `${head}^1`;
      whole = {
        view: 'tree',
        cwd: repo,
        base,
        head,
        files: await this.listFiles(repo, [base, head]),
        note: null,
      };
    } else if (own !== null && (await this.d.worktrees.branchExists(repo, own.branch))) {
      const head = await this.g(repo, ['rev-parse', `refs/heads/${own.branch}`]);
      const base = await this.forkPoint(repo, await this.against(repo, taskId), head, own.baseSha);
      whole = {
        view: 'tree',
        cwd: repo,
        base,
        head,
        files: await this.listFiles(repo, [base, head]),
        note: null,
      };
    }

    // Which children changed each file: merged ones mark the branch's files, all count for overlaps.
    const merged = new Map<string, Set<TaskId>>();
    const byFile = new Map<string, Set<TaskId>>();
    const touch = (file: string, id: TaskId, isMerged: boolean) => {
      for (const m of isMerged ? [byFile, merged] : [byFile]) {
        const s = m.get(file) ?? new Set<TaskId>();
        s.add(id);
        m.set(file, s);
      }
    };
    const pending: CodeDiff['pending'] = [];
    for (const child of children) {
      const { task } = core.query.tasks.get({ id: child.taskId });
      if (child.mergedSha !== null && !direct) {
        const names = await this.g(repo, [
          ...DIFF,
          '--name-only',
          '-z',
          `${child.mergedSha}^1`,
          child.mergedSha,
        ]);
        for (const f of names.split('\0')) if (f !== '') touch(f, task.id, true);
        continue;
      }
      if (task.intent === 'cancelled') continue;
      const c = await this.compute(repo, task.id);
      if (c.view === 'none') continue;
      for (const f of c.files) touch(f.path, task.id, false);
      pending.push({ taskId: task.id, title: task.title, view: c.view, files: c.files });
    }

    const files = (whole?.files ?? []).map((f) => ({
      ...f,
      tasks: [...(merged.get(f.path) ?? merged.get(f.oldPath ?? '') ?? [])],
    }));
    const overlaps = [...byFile]
      .filter(([, ids]) => ids.size > 1)
      .map(([file, ids]) => ({ path: file, taskIds: [...ids] }))
      .sort((a, b) => a.path.localeCompare(b.path));
    const out: CodeDiff = {
      taskId,
      view: 'tree',
      base: whole?.base ?? null,
      head: whole?.head ?? null,
      files,
      pending,
      overlaps,
      patch: null,
      truncated: false,
      note: direct
        ? 'git.integration is direct: no combined diff, each subtask is listed on its own'
        : whole === null
          ? 'this task has no branch yet'
          : null,
    };
    if (path !== null && whole !== null) Object.assign(out, await this.patchOf(whole, path, max));
    return out;
  }

  /** `git diff --name-status` and `--numstat` of one range, joined by path. */
  private async listFiles(
    cwd: string,
    range: readonly string[],
    workingTree = false,
  ): Promise<DiffFile[]> {
    const safe = workingTree ? await this.noFilters(cwd) : [];
    const run = (fmt: string) =>
      gitOk(cwd, [...safe, '--literal-pathspecs', ...DIFF, fmt, '-z', ...range], this.opts());
    const [names, nums] = await Promise.all([run('--name-status'), run('--numstat')]);
    const stats = parseNumstat(nums);
    return parseNameStatus(names).map((f) => {
      const n = stats.get(f.path);
      const binary = n?.binary ?? false;
      return {
        ...f,
        additions: binary ? null : (n?.additions ?? 0),
        deletions: binary ? null : (n?.deletions ?? 0),
        binary,
        tasks: [],
      };
    });
  }

  /** Untracked files of a live worktree, counted as all-new lines. */
  private async untracked(cwd: string): Promise<DiffFile[]> {
    const out = await this.g(cwd, ['ls-files', '-z', '--others', '--exclude-standard']);
    const files: DiffFile[] = [];
    for (const path of out.split('\0').slice(0, UNTRACKED_LIMIT)) {
      if (path === '') continue;
      let additions: number | null = null;
      let binary = false;
      try {
        const real = await inside(cwd, path);
        const st = await stat(real);
        if (st.isFile() && st.size <= CODE_DEFAULT_MAX_BYTES) {
          const buf = await readFile(real);
          binary = looksBinary(buf);
          if (!binary) {
            const text = buf.toString('utf8');
            additions = text === '' ? 0 : text.split('\n').length - (text.endsWith('\n') ? 1 : 0);
          }
        }
      } catch {
        // A link out of the worktree or a file gone meanwhile: listed, not counted.
      }
      files.push({
        path,
        oldPath: null,
        status: 'untracked',
        additions,
        deletions: binary ? null : 0,
        binary,
        tasks: [],
      });
    }
    return files;
  }

  private async patchOf(
    c: Computed,
    path: string,
    max: number,
  ): Promise<{ patch: string | null; truncated: boolean }> {
    const f = c.files.find((x) => x.path === path || x.oldPath === path);
    if (f === undefined) {
      throw new CaptainError('not_found', `${path} is not in this diff`);
    }
    if (f.binary) return { patch: null, truncated: false };
    let text: string;
    if (f.status === 'untracked') {
      await inside(c.cwd, f.path);
      const safe = await this.noFilters(c.cwd);
      // --no-index exits 1 when the files differ, which is the point here.
      const r = await git(
        c.cwd,
        [
          ...safe,
          'diff',
          '--no-index',
          '--no-ext-diff',
          '--no-textconv',
          '--no-color',
          '--',
          '/dev/null',
          f.path,
        ],
        this.opts(),
      );
      if (r.code > 1) throw new CaptainError('internal', `git diff failed: ${r.stderr.trim()}`);
      text = r.stdout;
    } else {
      const range = c.head === null ? [c.base ?? 'HEAD'] : [c.base ?? 'HEAD', c.head];
      const paths = f.oldPath === null ? [f.path] : [f.oldPath, f.path];
      const safe = c.head === null ? await this.noFilters(c.cwd) : [];
      text = await gitOk(
        c.cwd,
        [...safe, '--literal-pathspecs', ...DIFF, ...range, '--', ...paths],
        this.opts(),
      );
    }
    const buf = Buffer.from(text, 'utf8');
    if (buf.length <= max) return { patch: text, truncated: false };
    return {
      patch: buf
        .subarray(0, max)
        .toString('utf8')
        .replace(/\uFFFD$/, ''),
      truncated: true,
    };
  }

  // --- code.read / code.tree / code.search ----------------------------------------------------------

  /** A task's live worktree, else its branch (or merge commit); without a task, the default branch. */
  private async root(ref: string | undefined): Promise<Root> {
    const plain = ref === undefined ? null : this.d.worktrees.plainPathOf(ref);
    if (plain !== null && ref !== undefined) {
      const { task } = this.d.core.query.tasks.get({ id: ref });
      if (!(await isDir(plain))) {
        throw new CaptainError(
          'not_found',
          `task ${task.id} has no files yet`,
          'its directory is made when it first runs',
        );
      }
      return { kind: 'worktree', cwd: plain, taskId: task.id, plain: true };
    }
    const repo = await this.d.worktrees.repoFor(
      ref === undefined ? null : this.d.core.query.tasks.get({ id: ref }).task.id,
    );
    if (ref === undefined) {
      const rev = await this.g(repo, [
        'rev-parse',
        `${await this.d.worktrees.defaultRef(repo)}^{commit}`,
      ]);
      return { kind: 'revision', cwd: repo, rev, taskId: null };
    }
    const { task } = this.d.core.query.tasks.get({ id: ref });
    const rec = this.d.core.query.worktrees.forTask(task.id);
    if (await this.live(rec)) return { kind: 'worktree', cwd: rec?.path ?? repo, taskId: task.id };
    if (rec !== null && (await this.d.worktrees.branchExists(repo, rec.branch))) {
      const rev = await this.g(repo, ['rev-parse', `refs/heads/${rec.branch}`]);
      return { kind: 'revision', cwd: repo, rev, taskId: task.id };
    }
    throw new CaptainError(
      'not_found',
      `task ${task.id} has no worktree or branch yet`,
      'it gets one when it first runs',
    );
  }

  private rootOut(r: Root): ResultOf<'code.read'>['root'] {
    return r.kind === 'worktree'
      ? { kind: 'worktree', rev: null, taskId: r.taskId }
      : { kind: 'revision', rev: r.rev, taskId: r.taskId };
  }

  async read(p: ParsedParamsOf<'code.read'>): Promise<ResultOf<'code.read'>> {
    const rel = cleanRel(p.path);
    const max = p.maxBytes ?? CODE_DEFAULT_MAX_BYTES;
    const r = await this.root(p.taskId);
    const base = { root: this.rootOut(r), path: rel };
    if (r.kind === 'worktree') {
      const real = await inside(r.cwd, rel);
      if (!(await isFile(real))) throw new CaptainError('validation', `${rel} is not a file`);
      const size = (await stat(real)).size;
      if (size > max) return { ...base, size, binary: false, tooLarge: true, content: null };
      const buf = await readFile(real);
      const binary = looksBinary(buf);
      return {
        ...base,
        size,
        binary,
        tooLarge: false,
        content: binary ? null : buf.toString('utf8'),
      };
    }
    const obj = `${r.rev}:${rel}`;
    const type = await this.raw(r.cwd, ['cat-file', '-t', obj]);
    if (type.code !== 0) throw new CaptainError('not_found', `no such file: ${rel}`);
    if (type.stdout.trim() !== 'blob') throw new CaptainError('validation', `${rel} is not a file`);
    const size = Number(await this.g(r.cwd, ['cat-file', '-s', obj]));
    if (size > max) return { ...base, size, binary: false, tooLarge: true, content: null };
    // Not gitOk: it trims, and a file's last newline is part of it.
    const raw = await this.raw(r.cwd, ['cat-file', 'blob', obj]);
    if (raw.code !== 0)
      throw new CaptainError('internal', `git cat-file failed: ${raw.stderr.trim()}`);
    const content = raw.stdout;
    const binary = looksBinary(content);
    return { ...base, size, binary, tooLarge: false, content: binary ? null : content };
  }

  async tree(p: ParsedParamsOf<'code.tree'>): Promise<ResultOf<'code.tree'>> {
    const prefix = p.prefix === undefined ? [] : [cleanRel(p.prefix)];
    const r = await this.root(p.taskId);
    if (r.kind === 'worktree' && r.plain === true) {
      const under = prefix[0];
      const files = (await this.d.worktrees.listPlain(r.cwd, TREE_LIMIT + 1)).filter(
        (f) => under === undefined || f === under || f.startsWith(`${under}/`),
      );
      return {
        root: this.rootOut(r),
        files: files.slice(0, TREE_LIMIT),
        truncated: files.length > TREE_LIMIT,
      };
    }
    const out =
      r.kind === 'worktree'
        ? await this.g(r.cwd, [
            'ls-files',
            '-z',
            '--cached',
            '--others',
            '--exclude-standard',
            '--',
            ...prefix,
          ])
        : await this.g(r.cwd, ['ls-tree', '-r', '-z', '--name-only', r.rev, '--', ...prefix]);
    const all = [...new Set(out.split('\0').filter((f) => f !== ''))].sort();
    return {
      root: this.rootOut(r),
      files: all.slice(0, TREE_LIMIT),
      truncated: all.length > TREE_LIMIT,
    };
  }

  async search(p: ParsedParamsOf<'code.search'>): Promise<ResultOf<'code.search'>> {
    const prefix = p.prefix === undefined ? [] : [cleanRel(p.prefix)];
    const limit = p.limit ?? 200;
    const r = await this.root(p.taskId);
    if (r.kind === 'worktree' && r.plain === true) return this.searchPlain(r, p, prefix[0], limit);
    const args = [
      'grep',
      '-n',
      '-I',
      '--null',
      '--no-color',
      '--no-textconv',
      `--max-count=${String(limit + 1)}`,
      p.regex === true ? '-E' : '-F',
      ...(p.ignoreCase === true ? ['-i'] : []),
      ...(r.kind === 'worktree' ? ['--untracked'] : []),
      '-e',
      p.query,
      ...(r.kind === 'revision' ? [r.rev] : []),
      '--',
      ...prefix,
    ];
    const res = await this.raw(r.cwd, args, 15_000);
    // 1: no match. Anything else is a bad pattern or a timeout.
    if (res.code > 1) {
      throw new CaptainError('validation', `search failed: ${res.stderr.trim() || 'timed out'}`);
    }
    const lead = r.kind === 'revision' ? `${r.rev}:` : '';
    const items: ResultOf<'code.search'>['items'] = [];
    for (const rec of res.stdout.split('\n')) {
      const [file, line, ...rest] = rec.split('\0');
      if (file === undefined || line === undefined || rest.length === 0) continue;
      const n = Number(line);
      if (!Number.isInteger(n) || n < 1) continue;
      const path = file.startsWith(lead) ? file.slice(lead.length) : file;
      items.push({ path, line: n, text: rest.join('\0').slice(0, SEARCH_TEXT_MAX) });
    }
    return {
      root: this.rootOut(r),
      engine: 'git-grep',
      items: items.slice(0, limit),
      truncated: items.length > limit,
    };
  }

  /** code.search in a plain directory (§15.2): a line scan of text files, no git. */
  private async searchPlain(
    r: Root & { kind: 'worktree' },
    p: ParsedParamsOf<'code.search'>,
    under: string | undefined,
    limit: number,
  ): Promise<ResultOf<'code.search'>> {
    let re: RegExp;
    try {
      re =
        p.regex === true
          ? new RegExp(p.query, p.ignoreCase === true ? 'i' : '')
          : new RegExp(
              p.query.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'),
              p.ignoreCase === true ? 'i' : '',
            );
    } catch (err) {
      throw new CaptainError(
        'validation',
        `search failed: ${err instanceof Error ? err.message : String(err)}`,
      );
    }
    const files = (await this.d.worktrees.listPlain(r.cwd, PLAIN_SEARCH_FILES)).filter(
      (f) => under === undefined || f === under || f.startsWith(`${under}/`),
    );
    const items: ResultOf<'code.search'>['items'] = [];
    for (const f of files) {
      if (items.length > limit) break;
      let real: string;
      try {
        real = await inside(r.cwd, f);
      } catch {
        continue;
      }
      const st = await stat(real).catch(() => null);
      if (st === null || !st.isFile() || st.size > PLAIN_SEARCH_BYTES) continue;
      const buf = await readFile(real);
      if (looksBinary(buf)) continue;
      const lines = buf.toString('utf8').split('\n');
      for (let i = 0; i < lines.length && items.length <= limit; i++) {
        const line = lines[i] ?? '';
        if (re.test(line))
          items.push({ path: f, line: i + 1, text: line.slice(0, SEARCH_TEXT_MAX) });
      }
    }
    return {
      root: this.rootOut(r),
      engine: 'scan',
      items: items.slice(0, limit),
      truncated: items.length > limit,
    };
  }
}

/** Files read per plain search, and the largest one: a scan, not an index. */
const PLAIN_SEARCH_FILES = 5_000;
const PLAIN_SEARCH_BYTES = 1_000_000;

async function isDir(path: string): Promise<boolean> {
  try {
    return (await stat(path)).isDirectory();
  } catch {
    return false;
  }
}

const STATUS: Record<string, DiffFile['status']> = {
  A: 'added',
  M: 'modified',
  D: 'deleted',
  R: 'renamed',
  C: 'copied',
  T: 'typechange',
};

/** `--name-status -z`: `X\0path\0`, or `R100\0old\0new\0` for renames and copies. */
export function parseNameStatus(
  out: string,
): { path: string; oldPath: string | null; status: DiffFile['status'] }[] {
  const tok = out.split('\0');
  const files: { path: string; oldPath: string | null; status: DiffFile['status'] }[] = [];
  for (let i = 0; i < tok.length;) {
    const code = tok[i++] ?? '';
    if (code === '') continue;
    const status = STATUS[code.charAt(0)] ?? 'modified';
    if (status === 'renamed' || status === 'copied') {
      const oldPath = tok[i++] ?? '';
      const path = tok[i++] ?? '';
      files.push({ path, oldPath, status });
    } else {
      files.push({ path: tok[i++] ?? '', oldPath: null, status });
    }
  }
  return files.filter((f) => f.path !== '');
}

/** `--numstat -z`: `a\td\tpath\0`, or `a\td\t\0old\0new\0` for renames; `-` counts mean binary. */
export function parseNumstat(
  out: string,
): Map<string, { additions: number; deletions: number; binary: boolean }> {
  const tok = out.split('\0');
  const stats = new Map<string, { additions: number; deletions: number; binary: boolean }>();
  for (let i = 0; i < tok.length;) {
    const rec = tok[i++] ?? '';
    if (rec === '') continue;
    const [a = '', d = '', path = ''] = rec.split('\t');
    let name = path;
    if (name === '') {
      i++; // old path
      name = tok[i++] ?? '';
    }
    const binary = a === '-' || d === '-';
    stats.set(name, {
      additions: binary ? 0 : Number(a),
      deletions: binary ? 0 : Number(d),
      binary,
    });
  }
  return stats;
}
