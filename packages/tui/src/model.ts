import type {
  Ask,
  AskTree,
  CaptainMessage,
  CodeDiff,
  CommentThread,
  CostSum,
  DisplayState,
  PlanSection,
  Run,
  TaskDep,
  TaskNode,
} from '@captain/protocol';
import { planFields } from './planedit.ts';
import type { TreeItem } from './tree.ts';
import { type PrStatus, prStatusText } from './pr.ts';

/** Everything the views draw, as the daemon last told us. */
export interface Data {
  nodes: TaskNode[];
  deps: TaskDep[];
  /**
   * Open asks routed to the person in the order to work through them: tree by tree (`askTrees`,
   * design §2), then the ones about no task.
   */
  asks: Ask[];
  /** The same asks per top-level tree, for the grouped Needs you list and `}`/`{`. */
  askTrees: AskTree[];
  /** Runs by id, live and recent, for role/model labels and the terminal pane. */
  runs: Map<string, Run>;
  captain: {
    mode: 'off' | 'headless' | 'terminal';
    /** Captain's current run: the pane attaches to it in terminal mode. */
    runId: string | null;
    model: string | null;
    lastCheckpointAt: string | null;
    state: string | null;
    ctxPct: number | null;
    pendingTurns: number;
  };
  chat: CaptainMessage[];
  /** What Captain's own runs cost, kept apart from the tasks' (run.cost). Null until loaded. */
  captainCost: CostSum | null;
  /** Links per task id, from its history (T1: PR URLs and evidence). */
  links: Map<string, Link[]>;
  /** PR status per URL; null = no github-pr source follows it. Missing = not loaded yet. */
  prs: Map<string, PrStatus | null>;
  /** code.diff per task the panels look at (#107); missing = not loaded yet. */
  diffs: Map<string, CodeDiff>;
  /** plan.get per top-level task whose plan tab was opened (#162); missing = not loaded yet. */
  plans: Map<string, PlanDoc>;
  /** comment.list per tree whose plan is watched (#164). */
  comments: Map<string, CommentThread[]>;
  connected: boolean;
  /** False until the first refresh lands: "no tasks" before that would be a lie. */
  loaded: boolean;
  error: string | null;
}

export interface Link {
  group: '改动' | 'PR' | '证据' | 'Wiki' | '计划';
  label: string;
  status: string;
  /** Opened with `o` (browser) when set. */
  url: string | null;
  /** 改动: enter shows this file's patch in that task's diff. */
  file?: { taskId: string; path: string };
  /** 改动: a subtask not merged yet; enter selects it in the tree. */
  child?: string;
  /** A verdict row: the task `t` verifies again. */
  verifyTaskId?: string;
  /** 计划: `p` / enter opens this tree's plan tab. */
  planRoot?: string;
}

/** What plan.get returns: PLAN.md generated from the prose and the tree. */
export interface PlanDoc {
  prose: string;
  version: number;
  markdown: string;
  sections: PlanSection[];
}

export const EMPTY: Data = {
  nodes: [],
  deps: [],
  asks: [],
  askTrees: [],
  runs: new Map(),
  captain: {
    mode: 'off',
    runId: null,
    model: null,
    lastCheckpointAt: null,
    state: null,
    ctxPct: null,
    pendingTurns: 0,
  },
  chat: [],
  captainCost: null,
  links: new Map(),
  prs: new Map(),
  diffs: new Map(),
  plans: new Map(),
  comments: new Map(),
  connected: false,
  loaded: false,
  error: null,
};

/**
 * Status emoji (canvas). Only characters that are emoji-presentation on their own: a VS16
 * sequence like ⏸️ is two cells in iTerm2 but one in some terminals, which shifts a whole row.
 */
const ICON: Record<DisplayState, string> = {
  draft: '📝',
  todo: '⚪',
  ready: '⚪',
  running: '🔄',
  failed: '❌',
  blocked: '⏳',
  verify: '🔍',
  done: '✅',
  cancelled: '⛔',
  archived: '📦',
};

export function iconOf(n: TaskNode, asks: readonly Ask[], run: Run | null = null): string {
  if (asks.some((a) => a.taskId === n.id)) return '🙋';
  // A plan option (#108) never runs: it is a choice, marked as one.
  if (n.isOption && n.archivedAt === null) return '🔀';
  // A running leaf whose agent sits at its prompt is waiting for input, not working; a parent's
  // leader idles while its children work, so it keeps 🔄.
  if (n.displayState === 'running' && n.childCount === 0 && run?.state === 'idle') return '💤';
  return ICON[n.displayState];
}

export function topLevel(d: Data): TaskNode[] {
  return d.nodes.filter((n) => n.parentId === null);
}

/** The node and all its descendants, in tree order (task.tree returns depth-first). */
export function subtree(d: Data, rootId: string): TaskNode[] {
  const ids = new Set<string>([rootId]);
  const out: TaskNode[] = [];
  for (const n of d.nodes) {
    if (n.id === rootId || (n.parentId !== null && ids.has(n.parentId))) {
      ids.add(n.id);
      out.push(n);
    }
  }
  return out;
}

export function rootOf(d: Data, id: string): string {
  const byId = new Map<string, TaskNode>(d.nodes.map((n) => [n.id, n]));
  let cur = byId.get(id);
  while (cur?.parentId) {
    const up = byId.get(cur.parentId);
    if (!up) break;
    cur = up;
  }
  return cur?.id ?? id;
}

/** The run whose terminal a node shows: the live one, else the one that did the work. */
export function runOf(d: Data, n: TaskNode): Run | null {
  const id = n.currentRunId ?? n.leaderRunId ?? n.pickedRunId;
  return id === null ? null : (d.runs.get(id) ?? null);
}

/** The nearest live leader above (or on) a node: where `r` sends a permission ask. */
export function leaderFor(d: Data, n: TaskNode): string | null {
  const byId = new Map<string, TaskNode>(d.nodes.map((x) => [x.id, x]));
  let cur: TaskNode | undefined = n;
  while (cur) {
    const id = cur.leaderRunId;
    const run = id === null ? undefined : d.runs.get(id);
    if (run?.endedAt === null) return run.id;
    cur = cur.parentId === null ? undefined : byId.get(cur.parentId);
  }
  return null;
}

export function progress(n: TaskNode): number | null {
  return n.badges.total > 0 ? n.badges.done / n.badges.total : null;
}

/** `PASS`, `PARTIAL 10/12`, `FAIL`; a failed verify command reads `FAIL 检查`. Null = never verified. */
export function verdictText(n: TaskNode): string | null {
  const v = n.verdict;
  if (v === null) return null;
  const score = v.passed !== null && v.total !== null ? ` ${v.passed}/${v.total}` : '';
  const stage = v.stage === 'commands' && v.result !== 'pass' ? ' 检查' : '';
  return `${v.result.toUpperCase()}${score}${stage}`;
}

/** A verifier is checking the node right now (after `t`, or an agent handing it over). */
export function isVerifying(d: Data, n: TaskNode): boolean {
  for (const r of d.runs.values())
    if (r.taskId === n.id && r.role === 'verifier' && !isPlanCheck(r) && r.endedAt === null)
      return true;
  return false;
}

/**
 * A plan check (K, or Captain's submit) is reading the node's split right now. It runs as a
 * verifier, but a draft under review read as 验证中 (#194).
 */
export function isPlanChecking(d: Data, n: TaskNode): boolean {
  for (const r of d.runs.values())
    if (r.taskId === n.id && isPlanCheck(r) && r.endedAt === null) return true;
  return false;
}

export function isPlanCheck(r: Run): boolean {
  return r.purpose === 'plan_check';
}

/** A run's job in words: its role, or 计划检查 for the verifier that checks a plan. */
export function runLabel(r: Run): string {
  return isPlanCheck(r) ? '计划检查' : r.role;
}

/** A node the review lights up: something waits on the person, or its last check failed. */
export function isLit(d: Data, n: TaskNode): boolean {
  if (d.asks.some((a) => a.taskId === n.id)) return true;
  return (
    n.verdict !== null &&
    n.verdict.result !== 'pass' &&
    n.intent !== 'done' &&
    n.intent !== 'cancelled'
  );
}

export function metaOf(d: Data, n: TaskNode): string {
  // An option's brief is its one-line trade-off: the thing to read when picking.
  if (n.isOption) return `方案 · ${n.brief.split('\n')[0] ?? ''}`;
  const run = runOf(d, n);
  const parts: string[] = [];
  const verdict = verdictText(n);
  if (isVerifying(d, n)) parts.push('验证中…');
  else if (isPlanChecking(d, n)) parts.push('计划检查中…');
  else if (verdict !== null) parts.push(verdict);
  // Plan-time fields (#163); with a run, its own model stands in for the planned one.
  if (run) parts.push(runLabel(run), run.model, ...planFields({ ...n, model: null }));
  else parts.push(...planFields(n));
  if (n.badges.total > 0) parts.push(`${n.badges.done}/${n.badges.total}`);
  if (n.badges.costUsd > 0) parts.push(usd(n.badges.costUsd, n.badges.costIsEstimate));
  // Where a tree works (§15.1/§15.2), on its top-level task only: subtasks share it.
  if (n.parentId === null && n.noRepo) parts.push('无仓库');
  else if (n.parentId === null && n.repo !== null)
    parts.push(`仓库 ${n.repo.split('/').pop() ?? n.repo}`);
  return parts.join(' · ');
}

/** `批次 2 · 关键`: where a subtask sits in its tree's schedule (§5.6); empty for a top-level task. */
export function batchOf(n: TaskNode): string {
  if (n.parentId === null || n.wave === null) return '';
  return `批次 ${String(n.wave + 1)}${n.onCriticalPath ? ' · 关键' : ''}`;
}

/**
 * Dollars as the TUI shows them. `~` marks a client-side estimate (statusLine, §8.3). Haiku runs
 * cost cents or less, so small amounts keep a third decimal instead of reading $0.00.
 */
export function usd(amount: number, estimate: boolean): string {
  const s =
    amount >= 100 ? amount.toFixed(0) : amount >= 0.1 ? amount.toFixed(2) : amount.toFixed(3);
  return `${estimate ? '~' : ''}$${s}`;
}

export function treeItems(d: Data, nodes: readonly TaskNode[], withProgress: boolean): TreeItem[] {
  const title = new Map(d.nodes.map((n) => [n.id, n.title]));
  return nodes.map((n) => ({
    id: n.id,
    parentId: n.parentId,
    icon:
      (isVerifying(d, n) || isPlanChecking(d, n)) && !d.asks.some((a) => a.taskId === n.id)
        ? '🔍'
        : iconOf(n, d.asks, runOf(d, n)),
    title: n.title,
    meta: [batchOf(n), metaOf(d, n)].filter((x) => x !== '').join(' · '),
    critical: n.parentId !== null && n.onCriticalPath && n.intent !== 'done',
    waitsFor: d.deps.filter((x) => x.blockedId === n.id).map((x) => title.get(x.blockerId) ?? '?'),
    progress: withProgress && n.parentId === null ? progress(n) : null,
    lit: isLit(d, n),
  }));
}

const PR_URL = /https:\/\/github\.com\/[\w.-]+\/[\w.-]+\/pull\/\d+/g;

/** T1 links: PR URLs mentioned in a task's history, and its evidence entries. */
export function linksFrom(history: readonly { type: string; text: string }[]): Link[] {
  const out: Link[] = [];
  const seen = new Set<string>();
  for (const h of history) {
    for (const url of h.text.match(PR_URL) ?? []) {
      if (seen.has(url)) continue;
      seen.add(url);
      const m = /\/([\w.-]+)\/pull\/(\d+)$/.exec(url);
      out.push({ group: 'PR', label: m ? `${m[1] ?? ''}#${m[2] ?? ''}` : url, status: '', url });
    }
    if (h.type === 'task.logged' && /^evidence\b/i.test(h.text)) {
      out.push({
        group: '证据',
        label: h.text.replace(/^evidence:?\s*/i, ''),
        status: '',
        url: null,
      });
    }
  }
  return out;
}

/** The tree's PLAN.md: one row, for a tree that has a plan to read (children or prose). */
function planLinks(nodes: readonly TaskNode[]): Link[] {
  const root = nodes.find((n) => n.parentId === null) ?? nodes[0];
  if (!root || (nodes.length < 2 && root.phase !== 'draft')) return [];
  const drafts = nodes.some((n) => n.phase === 'draft' && n.archivedAt === null);
  return [
    {
      group: '计划',
      label: 'PLAN.md',
      status: drafts ? '草稿' : '已批准',
      url: null,
      planRoot: root.id,
    },
  ];
}

/**
 * The plan tab's tree (#162): plan-time facts only (size, model, effort, batch, critical path,
 * deps), never run state, so a running tree reads the same as when it was approved.
 */
export function planItems(d: Data, nodes: readonly TaskNode[]): TreeItem[] {
  const title = new Map(d.nodes.map((n) => [n.id, n.title]));
  const open = new Map<string, number>();
  for (const list of d.comments.values())
    for (const t of list)
      if (t.state !== 'resolved') open.set(t.taskId, (open.get(t.taskId) ?? 0) + 1);
  return nodes.map((n) => ({
    id: n.id,
    parentId: n.parentId,
    icon: n.isOption ? '🔀' : n.phase === 'draft' ? '📝' : '📋',
    // Open comment threads on the node (any field, #164).
    title: (open.get(n.id) ?? 0) > 0 ? `💬${String(open.get(n.id))} ${n.title}` : n.title,
    meta: [...planFields(n), batchOf(n)].filter((x) => x !== '').join(' · '),
    critical: n.parentId !== null && n.onCriticalPath,
    waitsFor: d.deps.filter((x) => x.blockedId === n.id).map((x) => title.get(x.blockerId) ?? '?'),
    progress: null,
  }));
}

/**
 * One 证据 row per verified node: its newest verdict, re-run with `t`. While a check runs the old
 * verdict is stale, so the row says so instead (#184): a PASS shown during a re-check misleads.
 */
function verdictLinks(d: Data, nodes: readonly TaskNode[]): Link[] {
  const out: Link[] = [];
  for (const n of nodes) {
    const text = isVerifying(d, n) ? '🔍 检查中…' : verdictText(n);
    if (text === null) continue;
    out.push({ group: '证据', label: n.title, status: text, url: null, verifyTaskId: n.id });
  }
  return out;
}

export const GROUP_ORDER: readonly Link['group'][] = ['改动', 'PR', '证据', 'Wiki', '计划'];

const STATUS_CHAR: Record<string, string> = {
  added: 'A',
  modified: 'M',
  deleted: 'D',
  renamed: 'R',
  copied: 'C',
  typechange: 'T',
  untracked: '?',
};

/** 改动 rows for the task in focus: its files (⚠ = two subtasks touched it), then unmerged subtasks. */
export function diffLinks(d: Data, focusId: string | null): Link[] {
  const diff = focusId === null ? undefined : d.diffs.get(focusId);
  if (!diff) return [];
  const overlap = new Set(diff.overlaps.map((o) => o.path));
  const out: Link[] = diff.files.map((f) => ({
    group: '改动',
    label: `${STATUS_CHAR[f.status] ?? '?'} ${f.path}`,
    status: `${f.binary ? '二进制' : `+${String(f.additions ?? 0)} −${String(f.deletions ?? 0)}`}${overlap.has(f.path) ? ' ⚠' : ''}`,
    url: null,
    file: { taskId: diff.taskId, path: f.path },
  }));
  for (const p of diff.pending)
    out.push({
      group: '改动',
      label: `⏳ ${p.title}`,
      status: `未合并 ${String(p.files.length)} 个`,
      url: null,
      child: p.taskId,
    });
  return out;
}

/**
 * Links of a set of nodes as the panel lists them: grouped, and each URL once (several nodes often
 * cite one PR). `focusId` adds that task's changed files.
 */
/** The ids under `focusId` (itself included), or every node when nothing is focused. */
function focusedIds(nodes: readonly TaskNode[], focusId: string | null): Set<string> {
  if (focusId === null || !nodes.some((n) => n.id === focusId))
    return new Set(nodes.map((n) => n.id));
  const ids = new Set<string>([focusId]);
  // nodes come depth-first, so a child always follows its parent.
  for (const n of nodes) if (n.parentId !== null && ids.has(n.parentId)) ids.add(n.id);
  return ids;
}

export function linksOf(
  d: Data,
  nodes: readonly TaskNode[],
  focusId: string | null = null,
): Link[] {
  const seen = new Set<string>();
  const out: Link[] = [...diffLinks(d, focusId)];
  // Evidence and verdicts belong to a node: show the focused node's subtree only (a leaf shows its
  // own). PRs, wiki and plan stay tree-wide: one PR usually carries the whole tree.
  const inFocus = focusedIds(nodes, focusId);
  for (const n of nodes)
    for (const l of d.links.get(n.id) ?? []) {
      if (l.group === '证据' && !inFocus.has(n.id)) continue;
      const key = l.url ?? `${l.group}:${l.label}`;
      if (seen.has(key)) continue;
      seen.add(key);
      out.push(l.group === 'PR' && l.url ? { ...l, status: prStatusText(d.prs.get(l.url)) } : l);
    }
  out.push(
    ...verdictLinks(
      d,
      nodes.filter((n) => inFocus.has(n.id)),
    ),
  );
  out.push(...planLinks(nodes));
  return GROUP_ORDER.flatMap((g) => out.filter((l) => l.group === g));
}
