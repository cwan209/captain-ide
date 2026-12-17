import type {
  Ask,
  AskTree,
  CaptainMessage,
  CostSum,
  DisplayState,
  Run,
  TaskDep,
  TaskNode,
} from '@captain/protocol';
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
  connected: boolean;
  /** False until the first refresh lands: "no tasks" before that would be a lie. */
  loaded: boolean;
  error: string | null;
}

export interface Link {
  group: 'PR' | '证据' | 'Wiki' | '计划';
  label: string;
  status: string;
  /** Opened with `o` (browser) when set. */
  url: string | null;
  /** A verdict row: the task `t` verifies again. */
  verifyTaskId?: string;
}

export const EMPTY: Data = {
  nodes: [],
  deps: [],
  asks: [],
  askTrees: [],
  runs: new Map(),
  captain: { mode: 'off', state: null, ctxPct: null, pendingTurns: 0 },
  chat: [],
  captainCost: null,
  links: new Map(),
  prs: new Map(),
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
    if (r.taskId === n.id && r.role === 'verifier' && r.endedAt === null) return true;
  return false;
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
  else if (verdict !== null) parts.push(verdict);
  if (run) parts.push(run.role, run.model);
  else if (n.model !== null) parts.push(n.model);
  if (n.badges.total > 0) parts.push(`${n.badges.done}/${n.badges.total}`);
  if (n.badges.costUsd > 0) parts.push(usd(n.badges.costUsd, n.badges.costIsEstimate));
  return parts.join(' · ');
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
      isVerifying(d, n) && !d.asks.some((a) => a.taskId === n.id)
        ? '🔍'
        : iconOf(n, d.asks, runOf(d, n)),
    title: n.title,
    meta: metaOf(d, n),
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

/** One 证据 row per verified node: its newest verdict, re-run with `t`. */
function verdictLinks(nodes: readonly TaskNode[]): Link[] {
  const out: Link[] = [];
  for (const n of nodes) {
    const text = verdictText(n);
    if (text === null) continue;
    out.push({ group: '证据', label: n.title, status: text, url: null, verifyTaskId: n.id });
  }
  return out;
}

const GROUP_ORDER: readonly Link['group'][] = ['PR', '证据', 'Wiki', '计划'];

/** Links of a set of nodes as the panel lists them: grouped, and each URL once (several nodes often cite one PR). */
export function linksOf(d: Data, nodes: readonly TaskNode[]): Link[] {
  const seen = new Set<string>();
  const out: Link[] = [];
  for (const n of nodes)
    for (const l of d.links.get(n.id) ?? []) {
      const key = l.url ?? `${l.group}:${l.label}`;
      if (seen.has(key)) continue;
      seen.add(key);
      out.push(l.group === 'PR' && l.url ? { ...l, status: prStatusText(d.prs.get(l.url)) } : l);
    }
  out.push(...verdictLinks(nodes));
  return GROUP_ORDER.flatMap((g) => out.filter((l) => l.group === g));
}
