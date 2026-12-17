import type { Ask, TaskNode } from '@captain/protocol';
import { type Data, rootOf, subtree, topLevel } from './model.ts';

/** Where the person is and what is focused. Pure data: views draw it, `keys` in app.ts change it. */
export interface Ui {
  screen: { kind: 'home' } | { kind: 'task'; rootId: string };
  homeFocus: 'needs' | 'chat' | 'tasks' | 'tree' | 'links';
  taskFocus: 'tree' | 'term' | 'links';
  /** Task page tab (TUI.md §3): 1 任务 (tree, terminal, links) or 2 plan (PLAN.md + plan tree). */
  taskTab: 'task' | 'plan';
  /** Plan tab: the document or the tree has the keys. */
  planFocus: 'md' | 'tree';
  /** Plan tab: `s` shows PLAN.md as written instead of rendered. */
  planSource: boolean;
  /** Plan tab: first document row shown. */
  planScroll: number;
  /** Plan tab: the document row the cursor is on (rows include inline comments). */
  planCursor: number;
  /** Plan tab: `v` pressed on this row; the selection runs from here to the cursor. */
  planSel: number | null;
  /** Selected top-level task on Home. */
  homeTask: string | null;
  /** Selected node per tree (by root id), so going back to a task keeps your place. */
  treeSel: Map<string, string>;
  treeMode: 'boxes' | 'list';
  treeScroll: { x: number; y: number };
  needsIdx: number;
  linkIdx: number;
  chatInput: string;
  /** Captain chat lines scrolled back from the newest (0 = following new messages). */
  chatBack: number;
  archived: Archived | null;
  /** `i` on a tree node: the message being typed inside the node's box. */
  inline: { nodeId: string; text: string } | null;
  /**
   * `n` on a permission card, `a` on a question, `n` on a plan review (send back to Captain): the
   * text being typed under the card.
   */
  reply: { askId: string; kind: 'deny' | 'answer' | 'sendback'; text: string } | null;
  /** `e` on a node with an ask: that ask's card shows the whole request (the command, the diff). */
  askExpanded: string | null;
  zoom: boolean;
  /** Right-click menu on a tree node; keys and clicks go to it while open. */
  menu: Menu | null;
  /**
   * `M` / `b` on a node (#163): the first press marks it (📌), the same key on another node moves the
   * marked one under it or toggles "marked blocks that one". Esc drops it.
   */
  mark: { kind: 'move' | 'dep'; id: string } | null;
  /** `^b [`: keys scroll the terminal pane's scrollback until q or Esc. */
  scrollMode: boolean;
  /** `^b c` / `^b ,`: a one-line prompt in the status bar. */
  prompt: Prompt | null;
  /** Top-level tasks that finished while you were looking elsewhere (🔵 until you look). */
  unseen: Set<string>;
  prefix: boolean;
  help: boolean;
  flash: { text: string; error: boolean } | null;
}

/** `^b h`: archived tasks, to look at, restore or delete for good. */
export interface Archived {
  /** Archived subtree roots, newest archive first, each with its archived subtree. */
  items: { root: TaskNode; nodes: TaskNode[] }[];
  index: number;
  /** Task id armed for permanent deletion (second D deletes) and what the dry run said. */
  armed: { id: string; summary: string } | null;
  loading: boolean;
}

export type MenuAction =
  | 'open'
  | 'message'
  | 'takeover'
  | 'allow'
  | 'deny'
  | 'browser'
  // Task actions (m or right-click): the things the CLI could do and the TUI could not.
  | 'start'
  | 'rerun'
  | 'stop'
  | 'done'
  | 'cancel'
  | 'blocked'
  | 'reopen'
  | 'verify'
  | 'child'
  | 'rename'
  | 'brief'
  | 'acceptance'
  | 'model'
  | 'move'
  | 'dep'
  | 'archive'
  | 'delete';

export interface Menu {
  x: number;
  y: number;
  nodeId: string;
  items: { label: string; action: MenuAction }[];
  index: number;
  /** Archive and delete take a second enter on the same item; this is the first one. */
  armed?: MenuAction;
}

export interface Prompt {
  /** repo: the second step of a new task when the workspace is not itself a repository (§15.2). */
  kind: 'new' | 'rename' | 'command' | 'edit' | 'child' | 'rerun' | 'repo' | 'comment' | 'reply';
  /** comment: where the new thread goes (#164). */
  comment?: {
    taskId: string;
    field: 'title' | 'brief' | 'acceptance' | 'plan_prose' | 'node';
    quote?: string;
    prefix?: string;
    suffix?: string;
  };
  /** reply: the thread answered. */
  threadId?: string;
  /** edit: which field of taskId the text replaces. */
  field?: 'title' | 'brief' | 'acceptance' | 'model';
  label: string;
  text: string;
  /** repo: the title typed in the first step. */
  title?: string;
  /** rename: the task and the version read when the prompt opened (task.update is CAS). */
  taskId?: string;
  version?: number;
}

export function initialUi(): Ui {
  return {
    screen: { kind: 'home' },
    homeFocus: 'tasks',
    taskFocus: 'tree',
    taskTab: 'task',
    planFocus: 'md',
    planSource: false,
    planScroll: 0,
    planCursor: 0,
    planSel: null,
    homeTask: null,
    treeSel: new Map(),
    treeMode: 'boxes',
    treeScroll: { x: 0, y: 0 },
    needsIdx: 0,
    linkIdx: 0,
    chatInput: '',
    chatBack: 0,
    archived: null,
    inline: null,
    reply: null,
    askExpanded: null,
    zoom: false,
    menu: null,
    mark: null,
    scrollMode: false,
    prompt: null,
    unseen: new Set(),
    prefix: false,
    help: false,
    flash: null,
  };
}

/** The top-level task Home shows: the selected one if it still exists, else the first. */
export function homeRoot(d: Data, ui: Ui): TaskNode | null {
  const tops = topLevel(d);
  return tops.find((t) => t.id === ui.homeTask) ?? tops[0] ?? null;
}

/** The tree the current screen shows, and its selected node. */
export function currentTree(
  d: Data,
  ui: Ui,
): { rootId: string; nodes: TaskNode[]; sel: TaskNode | null } | null {
  const rootId = ui.screen.kind === 'task' ? ui.screen.rootId : homeRoot(d, ui)?.id;
  if (rootId === undefined) return null;
  const nodes = subtree(d, rootId);
  if (nodes.length === 0) return null;
  const selId = ui.treeSel.get(rootId);
  return { rootId, nodes, sel: nodes.find((n) => n.id === selId) ?? nodes[0] ?? null };
}

export function asksFor(d: Data, taskId: string): Ask[] {
  return d.asks.filter((a) => a.taskId === taskId);
}

/**
 * The ask a node's card shows: the one `]` stepped to when it is this node's (a node can hold
 * several, #175), else its first, else its tree's plan review, so the plan can be approved or sent
 * back from whichever node is being read.
 */
export function cardAsk(d: Data, nodeId: string, ui?: Ui): Ask | undefined {
  const stepped = ui ? d.asks[ui.needsIdx] : undefined;
  if (stepped?.taskId === nodeId) return stepped;
  return asksFor(d, nodeId)[0] ?? planReview(d, rootOf(d, nodeId));
}

export function planReview(d: Data, rootId: string): Ask | undefined {
  return d.asks.find((a) => a.kind === 'plan_review' && a.taskId === rootId);
}

/** What a reviewer should know before pressing y: size of the draft and leaves approve would refuse. */
export function planSummary(
  d: Data,
  rootId: string,
): { drafts: number; missing: string[]; options: number } {
  const all = subtree(d, rootId).filter((n) => n.intent !== 'cancelled' && n.archivedAt === null);
  // Unpicked split options (#108) are alternatives, not parts of the plan: counted apart.
  const options = all.filter((n) => n.isOption).length;
  const inOption = new Set<string>();
  for (const n of all) {
    if (n.isOption || (n.parentId !== null && inOption.has(n.parentId))) inOption.add(n.id);
  }
  const live = all.filter((n) => !inOption.has(n.id));
  const nodes = live.filter((n) => n.phase === 'draft');
  const parents = new Set(live.map((n) => n.parentId));
  const missing = nodes
    .filter((n) => !parents.has(n.id))
    .filter((n) => n.brief.trim() === '' || n.acceptance.trim() === '')
    .map((n) => n.title);
  return { drafts: nodes.length, missing, options };
}

/** Open a task page with `nodeId` selected (Needs you, enter on Home). */
export function openTask(d: Data, ui: Ui, nodeId: string): void {
  const rootId = rootOf(d, nodeId);
  ui.screen = { kind: 'task', rootId };
  ui.treeSel.set(rootId, nodeId);
  ui.taskFocus = 'tree';
  ui.inline = null;
  ui.reply = null;
  ui.linkIdx = 0;
  ui.treeScroll = { x: 0, y: 0 };
  ui.taskTab = 'task';
}

/** A tree's plan tab (#162): from the Links 计划 row, the 2 key or a click on the tab. */
export function openPlan(d: Data, ui: Ui, rootId: string): void {
  if (ui.screen.kind !== 'task' || ui.screen.rootId !== rootId) openTask(d, ui, rootId);
  ui.taskTab = 'plan';
  ui.planFocus = 'md';
  ui.planScroll = 0;
  ui.planCursor = 0;
  ui.planSel = null;
  ui.menu = null;
}

/** `]`/`^b a`: the next open ask after the one on screen, wrapping; asks without a task go Home. */
export function nextNeedsYou(d: Data, ui: Ui): void {
  if (d.asks.length === 0) {
    ui.flash = { text: '没有等你的事', error: false };
    return;
  }
  const tree = currentTree(d, ui);
  const selId = tree?.sel?.id;
  // Home opens the ask highlighted in its list; a task page moves on from the ask on screen, not
  // the node's first, so a second ask on the same node is reached too (#175).
  const onHome = ui.screen.kind === 'home';
  const cur = onHome
    ? Math.min(ui.needsIdx, d.asks.length - 1) - 1
    : selId === undefined
      ? -1
      : d.asks[ui.needsIdx]?.taskId === selId
        ? ui.needsIdx
        : d.asks.findIndex((a) => a.taskId === selId);
  const next = d.asks[(cur + 1) % d.asks.length];
  if (!next) return;
  ui.needsIdx = d.asks.indexOf(next);
  if (next.taskId === null) {
    ui.screen = { kind: 'home' };
    ui.homeFocus = 'needs';
  } else {
    openTask(d, ui, next.taskId);
  }
}

/**
 * `}` / `{`: the next or previous tree with something open (design §2, review tree by tree), at its
 * first ask. Wraps; with one tree it stays on it.
 */
export function stepTree(d: Data, ui: Ui, dir: 1 | -1): void {
  const trees = d.askTrees;
  if (trees.length === 0) {
    ui.flash = { text: '没有哪棵树在等你', error: false };
    return;
  }
  const askTask = d.asks[ui.needsIdx]?.taskId ?? null;
  const cur =
    ui.screen.kind === 'task' ? ui.screen.rootId : askTask === null ? null : rootOf(d, askTask);
  const i = trees.findIndex((t) => t.rootId === cur);
  const next =
    i < 0 ? (dir === 1 ? trees[0] : trees.at(-1)) : trees[(i + dir + trees.length) % trees.length];
  const first = next?.asks[0];
  if (!next || !first || first.taskId === null) return;
  ui.needsIdx = d.asks.indexOf(first);
  openTask(d, ui, first.taskId);
}

/** Where an ask sits in its tree's review: `2/3` of this tree, and which tree of how many. */
export function reviewPos(
  d: Data,
  ask: Ask,
): { inTree: number; ofTree: number; tree: number; trees: number } | null {
  const t = d.askTrees.findIndex((x) => x.asks.some((a) => a.id === ask.id));
  const tree = d.askTrees[t];
  if (!tree) return null;
  return {
    inTree: tree.asks.findIndex((a) => a.id === ask.id) + 1,
    ofTree: tree.asks.length,
    tree: t + 1,
    trees: d.askTrees.length,
  };
}
