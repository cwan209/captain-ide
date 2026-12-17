import {
  decidableInCaptain,
  PLAN_REVIEW_SEND_BACK,
  type Ask,
  type TaskNode,
} from '@captain/protocol';
import { chatLines } from './dock.ts';
import type { HitTarget } from './hits.ts';
import {
  type Data,
  type Link,
  type PlanDoc,
  planItems,
  batchOf,
  GROUP_ORDER,
  leaderFor,
  linksOf,
  metaOf,
  progress,
  runLabel,
  runOf,
  subtree,
  topLevel,
  treeItems,
  isPlanChecking,
  isVerifying,
  verdictText,
  usd,
} from './model.ts';
import { type MdRow, type MdStyle, renderMarkdown, renderSource } from './markdown.ts';
import { type PlanRow, withComments } from './plancomments.ts';
import { type Grid, inner, type Rect, type Style } from './screen.ts';
import type { TermPane } from './termpane.ts';
import { S, TREE_STYLES } from './theme.ts';
import { drawBoxes, drawList, layoutBoxes, listOrder, scrollTo } from './tree.ts';
import {
  type Archived,
  cardAsk,
  currentTree,
  homeRoot,
  planSummary,
  reviewPos,
  type Ui,
} from './ui.ts';
import { fit, textWidth, truncate, wrap } from './width.ts';

export interface Frame {
  /** Where the terminal pane sits, so the app can size the run's pty to it. */
  termArea: Rect | null;
}

const bar = (p: number, w: number): [string, string] => {
  const n = Math.round(Math.max(0, Math.min(1, p)) * w);
  return ['█'.repeat(n), '░'.repeat(w - n)];
};

function panel(
  g: Grid,
  r: Rect,
  title: string,
  focused: boolean,
  extra?: string,
  target?: HitTarget,
): Rect {
  if (target) g.hit(r, target);
  g.box(r, focused ? S.borderFocus : S.border, {
    text: title,
    style: focused ? S.accentBold : S.title,
  });
  if (extra !== undefined && r.w > textWidth(title) + textWidth(extra) + 10) {
    const x = r.x + r.w - 2 - textWidth(extra) - 2;
    g.text(x, r.y, ` ${extra} `, S.dim);
  }
  return inner(r, 1);
}

export function captainLabel(d: Data, now = Date.now()): string {
  if (d.captain.mode === 'off') return 'captain ⚫ 未启动';
  const busy =
    d.captain.state === 'working' || d.captain.state === 'starting' || d.captain.pendingTurns > 0;
  const parts = [
    d.captain.model,
    d.captain.ctxPct === null ? null : `ctx ${String(Math.round(d.captain.ctxPct))}%`,
    d.captain.lastCheckpointAt === null
      ? null
      : `checkpoint ${ago(Date.parse(d.captain.lastCheckpointAt), now)}`,
  ].filter((x) => x !== null);
  // Captain's own spend, apart from the tasks': an idle Captain still costs (checkpoints, polls).
  const c = d.captainCost;
  if (c !== null && c.sessions > 0) parts.push(usd(c.usd, c.isEstimate));
  const rest = parts.length > 0 ? ` · ${parts.join(' · ')}` : '';
  return `captain ${busy ? '🔄' : '💤'}${d.captain.mode === 'terminal' ? ' 终端' : ''}${rest}`;
}

/** "3 分钟前"; the label is redrawn with every frame, often enough for minutes. */
export function ago(at: number, now: number): string {
  const s = Math.max(0, Math.round((now - at) / 1000));
  if (s < 60) return '刚刚';
  if (s < 3600) return `${String(Math.floor(s / 60))} 分钟前`;
  if (s < 86_400) return `${String(Math.floor(s / 3600))} 小时前`;
  return `${String(Math.floor(s / 86_400))} 天前`;
}

/** Permission cards carry a diff and may be marked as leaving the sandbox (#131). */
function cardLineStyle(ask: Ask, line: string): Style {
  if (ask.kind !== 'permission') return S.text;
  if (line.startsWith('⚠') || line.startsWith('- ')) return S.red;
  if (line.startsWith('+ ')) return S.green;
  return S.text;
}

/** Needs you rows: a header per tree (`▾ title · N`) with its asks, then asks about no task. */
function needsRows(d: Data): { text: string; index: number | null }[] {
  const out: { text: string; index: number | null }[] = [];
  const grouped = d.askTrees.length > 0;
  for (const t of d.askTrees) {
    out.push({ text: `▾ ${t.title} · ${String(t.asks.length)}`, index: null });
    for (const a of t.asks) out.push({ text: askLine(d, a), index: d.asks.indexOf(a) });
  }
  const loose = d.asks.filter((a) => !d.askTrees.some((t) => t.asks.includes(a)));
  if (grouped && loose.length > 0) out.push({ text: '▾ captain', index: null });
  for (const a of loose) out.push({ text: askLine(d, a), index: d.asks.indexOf(a) });
  return out;
}

function askLine(d: Data, a: Ask): string {
  const task = d.nodes.find((n) => n.id === a.taskId);
  const body = (a.body.split('\n')[0] ?? '').trim();
  return `${task ? task.title : 'captain'} · ${body}`;
}

// --- Home ----------------------------------------------------------------------------------------

export function drawHome(g: Grid, d: Data, ui: Ui, pane: TermPane | null = null): Frame {
  const W = g.cols;
  const H = g.rows - 1;
  const L = Math.max(30, Math.min(52, Math.floor(W * 0.34)));

  const tops = topLevel(d);
  // No tasks yet: no tree or links to show, so the chat takes the whole width under the top row
  // instead of leaving two big empty panels.
  const empty = d.loaded && tops.length === 0;
  const listH = Math.max(4, Math.min(tops.length + 2, Math.floor(H * 0.3)));

  // Left: Needs you over the Captain chat.
  let needsH = Math.max(4, Math.min(needsRows(d).length + 3, Math.floor(H * 0.4)));
  if (empty) needsH = Math.max(needsH, listH);
  const needs = panel(
    g,
    { x: 0, y: 0, w: L, h: needsH },
    `🙋 等你 (${d.asks.length})`,
    ui.homeFocus === 'needs',
    undefined,
    { kind: 'home-focus', focus: 'needs' },
  );
  if (d.asks.length === 0) g.text(needs.x, needs.y, '没有等你的事', S.dim, needs);
  // Grouped tree by tree (design §2): a header per tree, its asks under it.
  const rows = needsRows(d);
  const room = needs.h - (ui.homeFocus === 'needs' ? 1 : 0);
  // Keep the selected ask in view when the list is longer than the panel.
  const selRow = rows.findIndex((r) => r.index === ui.needsIdx);
  const top = Math.max(0, Math.min(selRow - room + 1, rows.length - room));
  rows.slice(top, top + room).forEach((r, i) => {
    const y = needs.y + i;
    if (r.index === null) {
      g.text(needs.x, y, r.text, S.title, needs);
      return;
    }
    const sel = ui.homeFocus === 'needs' && r.index === ui.needsIdx;
    const st = sel ? S.selected : S.text;
    if (sel) g.fill({ x: needs.x, y, w: needs.w, h: 1 }, st);
    g.hit({ x: needs.x, y, w: needs.w, h: 1 }, { kind: 'needs', index: r.index });
    g.text(needs.x, y, `${sel ? '▸ ' : '  '}${r.text}`, st, needs);
  });
  if (ui.homeFocus === 'needs' && d.asks.length > 0)
    g.text(needs.x, needs.y + needs.h - 1, 'enter 进详情', S.dim, needs);

  const chatR = { x: 0, y: needsH, w: empty ? W : L, h: H - needsH };
  // Captain in its real terminal (^b t): the same session, in the chat's place.
  const cap = captainTerminal(d) ? drawCaptainTerm(g, d, ui, chatR, pane) : null;
  const termArea = cap?.area ?? null;
  const cursor = cap ? cap.cursor : drawChat(g, d, ui, chatR);

  // Right: top-level tasks, then the selected one's tree and its links.
  const root = homeRoot(d, ui);
  const list = panel(
    g,
    { x: L, y: 0, w: W - L, h: empty ? needsH : listH },
    '主任务',
    ui.homeFocus === 'tasks',
    undefined,
    { kind: 'home-focus', focus: 'tasks' },
  );
  if (!d.loaded) g.text(list.x, list.y, '加载中…', S.dim, list);
  else if (tops.length === 0)
    g.text(list.x, list.y, '还没有任务。跟 captain 说要做什么，或 capi task new', S.dim, list);
  const scrollTop = Math.max(0, tops.findIndex((t) => t.id === root?.id) - list.h + 1);
  tops.slice(scrollTop, scrollTop + list.h).forEach((t, i) => {
    const y = list.y + i;
    const sel = t.id === root?.id;
    const st = sel && ui.homeFocus === 'tasks' ? S.selected : S.text;
    if (st === S.selected) g.fill({ x: list.x, y, w: list.w, h: 1 }, st);
    g.hit({ x: list.x, y, w: list.w, h: 1 }, { kind: 'top', id: t.id });
    const items = treeItems(d, [t], false)[0];
    const right = drawProgress(t);
    // One spare column before the border: Terminal.app draws 🙋 a little wider than its two cells.
    const rightW = textWidth(right.text) + 2;
    g.text(
      list.x,
      y,
      fit(
        `${sel ? '▸ ' : '  '}${ui.unseen.has(t.id) ? '🔵' : (items?.icon ?? '')} ${t.title}`,
        list.w - rightW,
      ),
      st,
      list,
    );
    const bx = list.x + list.w - rightW + 1;
    // A task without subtasks has nothing to count: no bar (an empty one read as 0%), its icon says.
    const [done, todo] =
      t.badges.total > 0
        ? bar(t.badges.done / t.badges.total, right.barW)
        : ['', ' '.repeat(right.barW)];
    let x = g.text(bx, y, done, { ...S.accent, bg: st.bg }, list);
    // faint ░ disappeared on the dark background in Terminal.app; dim stays readable.
    x = g.text(x, y, todo, { ...S.dim, bg: st.bg }, list);
    g.text(x, y, right.text.slice(right.barW), { ...S.dim, bg: st.bg }, list);
  });

  if (empty) {
    drawStatus(g, d, ui);
    g.cursor = ui.homeFocus === 'chat' ? cursor : null;
    return { termArea };
  }
  const linksW = Math.min(34, Math.max(24, Math.floor((W - L) * 0.3)));
  const treeR = { x: L, y: listH, w: W - L - linksW, h: H - listH };
  const linksR = { x: W - linksW, y: listH, w: linksW, h: H - listH };
  const treeCursor = drawTreePanel(
    g,
    d,
    ui,
    treeR,
    root ? `${root.title} 的树` : '树',
    ui.homeFocus === 'tree',
    false,
    { kind: 'home-focus', focus: 'tree' },
  );
  drawLinks(g, d, ui, linksR, root ? subtree(d, root.id) : [], ui.homeFocus === 'links', {
    kind: 'home-focus',
    focus: 'links',
  });

  drawStatus(g, d, ui);
  g.cursor = ui.homeFocus === 'chat' ? cursor : ui.inline ? treeCursor : null;
  return { termArea };
}

/** Captain runs in a pty the person types into (web Ctrl+` or ^b t), not as the headless chat. */
export function captainTerminal(d: Data): boolean {
  return d.captain.mode === 'terminal' && d.captain.runId !== null;
}

function drawCaptainTerm(
  g: Grid,
  d: Data,
  ui: Ui,
  r: Rect,
  pane: TermPane | null,
): { area: Rect; cursor: { x: number; y: number } | null } {
  const focused = ui.homeFocus === 'chat';
  panel(
    g,
    r,
    `captain · 终端${d.captain.state ? ` · ${d.captain.state}` : ''}`,
    focused,
    '^b t 回聊天',
    { kind: 'home-focus', focus: 'chat' },
  );
  const area = { x: r.x + 1, y: r.y + 1, w: r.w - 2, h: r.h - 2 };
  if (pane?.runId !== d.captain.runId) {
    g.text(area.x + 1, area.y, '连接中…', S.dim, area);
    return { area, cursor: null };
  }
  const c = pane.draw(g, area);
  if (pane.back > 0) {
    const tag = ` ↑ ${String(pane.back)} 行 · 滚到底回到实时 `;
    g.text(area.x + area.w - textWidth(tag), area.y, tag, { ...S.key, inverse: true }, area);
  }
  if (pane.ended !== null || pane.error !== null) {
    const msg = pane.error ?? `captain 已退出（${pane.ended ?? ''}）`;
    g.text(area.x, area.y + area.h - 1, fit(` ${msg}`, area.w), { ...S.dim, inverse: true }, area);
  }
  return { area, cursor: focused ? c : null };
}

function drawProgress(t: TaskNode): { text: string; barW: number } {
  const barW = 12;
  const asks = t.badges.asksForUser > 0 ? `  🙋${t.badges.asksForUser}` : '';
  const failed = t.badges.failed > 0 ? `  ❌${t.badges.failed}` : '';
  const spent = t.badges.costUsd > 0 ? `  ${usd(t.badges.costUsd, t.badges.costIsEstimate)}` : '';
  return {
    text: `${' '.repeat(barW)}${t.badges.total > 0 ? ` ${t.badges.done}/${t.badges.total}` : ''}${asks}${failed}${spent}`,
    barW,
  };
}

function drawChat(g: Grid, d: Data, ui: Ui, r: Rect): { x: number; y: number } | null {
  const focused = ui.homeFocus === 'chat';
  const body = panel(g, r, captainLabel(d), focused, undefined, {
    kind: 'home-focus',
    focus: 'chat',
  });
  // The input grows with what is typed (Alt+Enter / Ctrl+J add lines), up to a third of the panel.
  const inputLines = chatInputLines(ui.chatInput, body.w - 1);
  const inputH = Math.max(1, Math.min(inputLines.length, Math.floor(body.h / 3)));
  const area = { ...body, h: Math.max(0, body.h - inputH - 1) };
  const lines: { segs: { text: string; style: Style }[] }[] = [];
  const push = (text: string, style: Style): void => {
    lines.push({ segs: [{ text, style }] });
  };
  for (const l of chatLines(d.chat)) {
    switch (l.kind) {
      case 'you':
        wrap(l.text, area.w - 4).forEach((t, i) => {
          push(`${i === 0 ? 'you ' : '    '}${t}`, S.accent);
        });
        break;
      case 'captain':
        // Captain writes Markdown; raw ** and ` read as noise in a terminal (#194).
        renderMarkdown(l.text, area.w - 4).forEach((row, i) => {
          lines.push({
            segs: [
              { text: i === 0 ? 'cap ' : '    ', style: S.text },
              ...row.segs.map((seg) => ({ text: seg.text, style: MD_STYLE[seg.style] })),
            ],
          });
        });
        break;
      case 'tools':
        push(
          `    ▸ ${l.count} 个命令${l.failed > 0 ? `（${l.failed} 失败）` : ''} · ${l.last}`,
          l.failed > 0 ? S.red : S.dim,
        );
        break;
      case 'folded':
      case 'note':
        // Wrapped, not cut at the border: these were unreadable in a narrow chat column.
        wrap(l.kind === 'note' ? `── ${l.text} ──` : `┄ ${l.text}`, area.w - 6).forEach((t, i) => {
          push(`${i === 0 ? '  ' : '    '}${t}`, S.faint);
        });
        break;
    }
  }
  if (lines.length === 0) push('跟 captain 说要做什么（c 或 ^b C 到这里打字）', S.dim);
  const maxBack = Math.max(0, lines.length - area.h);
  ui.chatBack = Math.min(ui.chatBack, maxBack);
  const end0 = lines.length - ui.chatBack;
  lines.slice(Math.max(0, end0 - area.h), end0).forEach((l, i) => {
    let x = area.x;
    for (const seg of l.segs) x = g.text(x, area.y + i, seg.text, seg.style, area);
  });
  if (ui.chatBack > 0) {
    const hint = ` ↓ 还有 ${String(ui.chatBack)} 行 `;
    g.text(area.x + area.w - textWidth(hint), area.y + area.h - 1, hint, S.accent, area);
  }
  const iy = body.y + body.h - inputH;
  g.text(body.x, iy - 1, '─'.repeat(body.w), S.border, body);
  // The newest lines stay visible: that is where the cursor is.
  const shown = inputLines.slice(-inputH);
  let end = body.x;
  shown.forEach((l, i) => {
    end = g.text(body.x, iy + i, l, focused ? S.text : S.dim, body);
  });
  return { x: Math.min(end, body.x + body.w - 1), y: iy + shown.length - 1 };
}

/** The chat input as screen lines: "> " on the first, two spaces after a break, wrapped. */
function chatInputLines(text: string, w: number): string[] {
  return text.split('\n').flatMap((line, i) => {
    const prefixed = `${i === 0 ? '> ' : '  '}${line}`;
    const wrapped = wrap(prefixed, Math.max(4, w));
    return wrapped.length === 0 ? [prefixed] : wrapped;
  });
}

function drawTreePanel(
  g: Grid,
  d: Data,
  ui: Ui,
  r: Rect,
  title: string,
  focused: boolean,
  compact: boolean,
  target: HitTarget,
): { x: number; y: number } | null {
  const area = panel(g, r, title, focused, ui.treeMode === 'boxes' ? 'v 列表' : 'v 方框', target);
  const tree = currentTree(d, ui);
  if (!tree) return null;
  const sel = tree.sel?.id ?? null;
  const items = treeItems(d, tree.nodes, !compact).map((it) => {
    const marked = ui.mark?.id === it.id ? { ...it, icon: '📌', lit: true } : it;
    return ui.inline?.nodeId === it.id
      ? { ...marked, input: ui.inline.text.replace(/\n/g, ' ⏎ ') }
      : marked;
  });
  if (ui.treeMode === 'list') {
    const idx = listOrder(items).findIndex((x) => x.item.id === sel);
    drawList(
      g,
      area,
      items,
      TREE_STYLES,
      focused || compact ? sel : null,
      Math.max(0, idx - area.h + 1),
    );
    return null;
  }
  const layout = layoutBoxes(items, {
    compact,
    maxBoxWidth: compact ? 26 : 30,
    fitWidth: area.w,
  });
  ui.treeScroll = scrollTo(layout, sel, area, ui.treeScroll);
  return drawBoxes(g, area, layout, TREE_STYLES, sel, ui.treeScroll);
}

const ACTIONS: Record<Link['group'], string> = {
  改动: 'enter 看 diff',
  PR: 'u 刷新 o 打开 f 修 r ready',
  证据: 'enter 看',
  Wiki: 'enter 看',
  计划: 'p plan',
};

/** Red for what needs action, green for done or ready, dim otherwise. */
function statusStyle(status: string): Style {
  if (/❌|要改|冲突|⚠/.test(status)) return S.red;
  if (/✅|已合并/.test(status)) return S.green;
  return S.dim;
}

/** The task whose files and verdict the Links panel shows: the selected node. */
export function focusId(d: Data, ui: Ui): string | null {
  return currentTree(d, ui)?.sel?.id ?? null;
}

function drawLinks(
  g: Grid,
  d: Data,
  ui: Ui,
  r: Rect,
  nodes: readonly TaskNode[],
  focused: boolean,
  target: HitTarget,
): void {
  const area = panel(g, r, 'Links', focused, undefined, target);
  const links = linksOf(d, nodes, focusId(d, ui));
  if (links.length === 0) {
    g.text(area.x, area.y, '还没有链接', S.dim, area);
    return;
  }
  // Lay the rows out first, then scroll so the selected one (and its key hint) is in view.
  type Row =
    { kind: 'head'; text: string } | { kind: 'link'; i: number } | { kind: 'hint'; text: string };
  const rows: Row[] = [];
  let i = 0;
  let selRow = 0;
  for (const group of GROUP_ORDER) {
    const groupRows = links.filter((l) => l.group === group);
    if (groupRows.length === 0) continue;
    rows.push({
      kind: 'head',
      text: group === '改动' ? `改动 ${String(groupRows.length)}` : group,
    });
    for (const l of groupRows) {
      const sel = focused && i === ui.linkIdx;
      if (sel) selRow = rows.length;
      rows.push({ kind: 'link', i });
      if (sel)
        for (const line of wrap(ACTIONS[l.group], area.w - 4))
          rows.push({ kind: 'hint', text: line });
      i++;
    }
  }
  const top = Math.max(0, Math.min(selRow + 2 - area.h, rows.length - area.h));
  rows.slice(top, top + area.h).forEach((row, n) => {
    const y = area.y + n;
    if (row.kind === 'head') {
      g.text(area.x, y, row.text, S.title, area);
      return;
    }
    if (row.kind === 'hint') {
      g.text(area.x + 4, y, row.text, S.key, area);
      return;
    }
    const l = links[row.i];
    if (!l) return;
    const sel = focused && row.i === ui.linkIdx;
    const st = sel ? S.selected : S.text;
    if (sel) g.fill({ x: area.x, y, w: area.w, h: 1 }, st);
    g.hit({ x: area.x, y, w: area.w, h: 1 }, { kind: 'link', index: row.i });
    const status = l.status === '' ? '' : ` ${l.status}`;
    g.text(area.x, y, fit(`${sel ? '▸ ' : '  '}${l.label}`, area.w - textWidth(status)), st, area);
    if (status !== '')
      g.text(
        area.x + area.w - textWidth(status),
        y,
        status,
        { ...statusStyle(l.status), bg: st.bg },
        area,
      );
  });
}

// --- Task page -----------------------------------------------------------------------------------

export function drawTask(g: Grid, d: Data, ui: Ui, pane: TermPane | null): Frame {
  const W = g.cols;
  const H = g.rows - 1;
  const tree = currentTree(d, ui);
  const root = tree?.nodes[0] ?? null;
  drawTopBar(g, d, root, ui.taskTab);
  const top = 1;
  const sel = tree?.sel ?? null;
  if (ui.taskTab === 'plan') {
    drawPlanTab(g, d, ui, { x: 0, y: top, w: W, h: H - top }, root);
    drawStatus(g, d, ui);
    return { termArea: null };
  }

  if (ui.zoom) {
    const termR = { x: 0, y: top, w: W, h: H - top };
    const termArea = drawTermPanel(g, d, ui, termR, sel, pane);
    drawStatus(g, d, ui);
    return { termArea };
  }

  const L = Math.max(34, Math.min(56, Math.floor(W * 0.34)));
  const linksW = Math.min(32, Math.max(22, Math.floor(W * 0.2)));
  const treeH = Math.max(6, Math.floor((H - top) * 0.5));
  const treeCursor = drawTreePanel(
    g,
    d,
    ui,
    { x: 0, y: top, w: L, h: treeH },
    '树',
    ui.taskFocus === 'tree',
    true,
    { kind: 'task-focus', focus: 'tree' },
  );
  const detailCursor = drawDetail(
    g,
    d,
    ui,
    { x: 0, y: top + treeH, w: L, h: H - top - treeH },
    sel,
  );
  const termR = { x: L, y: top, w: W - L - linksW, h: H - top };
  const termArea = drawTermPanel(g, d, ui, termR, sel, pane);
  drawLinks(
    g,
    d,
    ui,
    { x: W - linksW, y: top, w: linksW, h: H - top },
    tree?.nodes ?? [],
    ui.taskFocus === 'links',
    { kind: 'task-focus', focus: 'links' },
  );
  drawStatus(g, d, ui);
  if (ui.taskFocus === 'tree') g.cursor = ui.inline ? treeCursor : ui.reply ? detailCursor : null;
  return { termArea };
}

function drawTopBar(g: Grid, d: Data, root: TaskNode | null, tab: Ui['taskTab']): void {
  g.fill({ x: 0, y: 0, w: g.cols, h: 1 }, S.dim);
  g.hit({ x: 0, y: 0, w: 5, h: 1 }, { kind: 'home' });
  let x = g.text(0, 0, 'home › ', S.dim);
  if (root) {
    const icon = treeItems(d, [root], false)[0]?.icon ?? '';
    x = g.text(x, 0, `${icon} ${truncate(root.title, 30)}`, S.bold);
    const p = progress(root);
    if (p !== null) {
      const [done, todo] = bar(p, 10);
      x = g.text(x, 0, ' · ', S.dim);
      x = g.text(x, 0, done, S.accent);
      x = g.text(x, 0, todo, S.faint);
      x = g.text(x, 0, ` ${root.badges.done}/${root.badges.total}`, S.dim);
    }
    if (root.badges.costUsd > 0)
      x = g.text(x, 0, ` · ${usd(root.badges.costUsd, root.badges.costIsEstimate)}`, S.dim);
  }
  x = g.text(x, 0, '  ', S.dim);
  const on = { ...S.accentBold, inverse: true };
  const start1 = x;
  x = g.text(x, 0, ' 1 任务 ', tab === 'task' ? on : S.dim);
  g.hit({ x: start1, y: 0, w: x - start1, h: 1 }, { kind: 'tab', tab: 'task' });
  const start2 = x;
  x = g.text(x, 0, ' 2 plan ', tab === 'plan' ? on : S.dim);
  g.hit({ x: start2, y: 0, w: x - start2, h: 1 }, { kind: 'tab', tab: 'plan' });
  const right = `🙋 ${d.asks.length} 等你 ^b a · ${captainLabel(d)} ^b C`;
  g.text(
    Math.max(x + 2, g.cols - textWidth(right) - 1),
    0,
    right,
    d.asks.length > 0 ? S.accent : S.dim,
  );
}

const MD_STYLE: Record<MdStyle, Style> = {
  h1: S.accentBold,
  h2: S.title,
  h3: S.bold,
  text: S.text,
  bold: S.bold,
  italic: { ...S.dim, italic: true },
  code: S.accent,
  fence: S.faint,
  link: { ...S.text, underline: true },
  quote: S.dim,
  bullet: S.accent,
  rule: S.faint,
  gutter: S.faint,
};

const COMMENT_STYLE: Record<'head' | 'body' | 'done' | 'orphan', Style> = {
  head: S.accent,
  body: S.text,
  done: S.faint,
  orphan: S.red,
};

/** PLAN.md rows for the plan tab, rendered or as written (`s`). */
export function planRows(doc: PlanDoc, width: number, source: boolean): MdRow[] {
  return source ? renderSource(doc.markdown, width) : renderMarkdown(doc.markdown, width);
}

/** The document as drawn: PLAN.md with the tree's comment threads under their lines (#164). */
export function planDocRows(
  d: Data,
  ui: Ui,
  doc: PlanDoc,
  rootId: string,
  width: number,
): PlanRow[] {
  return withComments(
    d,
    doc,
    planRows(doc, width, ui.planSource),
    d.comments.get(rootId) ?? [],
    width,
  );
}

/** The document's width on a screen this wide: the plan tab's left panel, inside its border. */
export function planDocWidth(cols: number): number {
  const treeW = Math.max(36, Math.min(70, Math.floor(cols * 0.42)));
  return Math.max(0, cols - treeW - 4);
}

/**
 * Task page tab 2 (TUI.md §3, #162): PLAN.md on the left, the plan tree on the right with plan-time
 * facts only. The tree takes the plan editing keys (#163); the document scrolls.
 */
function drawPlanTab(g: Grid, d: Data, ui: Ui, r: Rect, root: TaskNode | null): void {
  const treeW = r.w - 4 - planDocWidth(r.w);
  const mdR = { x: r.x, y: r.y, w: r.w - treeW, h: r.h };
  const doc = root ? d.plans.get(root.id) : undefined;
  const area = panel(
    g,
    mdR,
    'PLAN.md',
    ui.planFocus === 'md',
    ui.planSource ? 's 渲染' : 's 源码',
    { kind: 'plan-focus', focus: 'md' },
  );
  if (!doc || !root) g.text(area.x, area.y, '读取中…', S.dim, area);
  else {
    const rows = planDocRows(d, ui, doc, root.id, area.w);
    ui.planCursor = Math.max(0, Math.min(ui.planCursor, rows.length - 1));
    ui.planScroll = Math.max(0, Math.min(ui.planScroll, rows.length - area.h));
    if (ui.planCursor < ui.planScroll) ui.planScroll = ui.planCursor;
    if (ui.planCursor >= ui.planScroll + area.h) ui.planScroll = ui.planCursor - area.h + 1;
    const focused = ui.planFocus === 'md';
    const lo = Math.min(ui.planSel ?? ui.planCursor, ui.planCursor);
    const hi = Math.max(ui.planSel ?? ui.planCursor, ui.planCursor);
    rows.slice(ui.planScroll, ui.planScroll + area.h).forEach((row, i) => {
      const at = ui.planScroll + i;
      const y = area.y + i;
      g.hit({ x: area.x, y, w: area.w, h: 1 }, { kind: 'plan-row', index: at });
      const picked = focused && ui.planSel !== null && at >= lo && at <= hi;
      const cursor = focused && at === ui.planCursor;
      if (picked || cursor)
        g.fill(
          { x: area.x, y, w: area.w, h: 1 },
          picked ? S.selected : { ...S.text, bg: '#1C2027' },
        );
      const bg = picked ? S.selected.bg : cursor ? '#1C2027' : null;
      if (row.kind === 'comment') {
        g.text(area.x, y, row.text, { ...COMMENT_STYLE[row.tone], bg }, area);
        return;
      }
      // An open thread's lines carry a mark in the panel's padding column, like a margin note.
      if (row.commented) g.text(area.x - 1, y, '▌', S.accent);
      let x = area.x;
      for (const seg of row.segs) x = g.text(x, y, seg.text, { ...MD_STYLE[seg.style], bg }, area);
    });
    if (rows.length > area.h) {
      const end = Math.min(rows.length, ui.planScroll + area.h);
      const pos = ` ${String(end)}/${String(rows.length)} `;
      g.text(mdR.x + mdR.w - textWidth(pos) - 2, mdR.y + mdR.h - 1, pos, S.dim);
    }
  }

  const treeR = { x: r.x + r.w - treeW, y: r.y, w: treeW, h: r.h };
  const tArea = panel(
    g,
    treeR,
    '计划树',
    ui.planFocus === 'tree',
    ui.treeMode === 'boxes' ? 'v 列表' : 'v 方框',
    {
      kind: 'plan-focus',
      focus: 'tree',
    },
  );
  const tree = currentTree(d, ui);
  if (!tree) return;
  const sel = tree.sel?.id ?? null;
  const items = planItems(d, tree.nodes).map((it) =>
    ui.mark?.id === it.id ? { ...it, icon: '📌', lit: true } : it,
  );
  if (ui.treeMode === 'list') {
    const idx = listOrder(items).findIndex((x) => x.item.id === sel);
    drawList(g, tArea, items, TREE_STYLES, sel, Math.max(0, idx - tArea.h + 1));
    return;
  }
  const layout = layoutBoxes(items, { compact: false, maxBoxWidth: 36, fitWidth: tArea.w });
  ui.treeScroll = scrollTo(layout, sel, tArea, ui.treeScroll);
  drawBoxes(g, tArea, layout, TREE_STYLES, ui.planFocus === 'tree' ? sel : null, ui.treeScroll);
}

/** Where a node's money went: the subtree total, and its own runs when children spent too. */
export function costLine(n: TaskNode): string | null {
  const b = n.badges;
  if (b.costUsd === 0) return null;
  const total = usd(b.costUsd, b.costIsEstimate);
  if (b.ownCostUsd === b.costUsd) return `花费 ${total}`;
  if (b.ownCostUsd === 0) return `花费 ${total}（全在子任务）`;
  return `花费 ${total}（本节点 ${usd(b.ownCostUsd, b.costIsEstimate)}，其余是子任务）`;
}

function drawDetail(
  g: Grid,
  d: Data,
  ui: Ui,
  r: Rect,
  n: TaskNode | null,
): { x: number; y: number } | null {
  const area = panel(g, r, '节点', false);
  if (!n) return null;
  let y = area.y;
  const line = (text: string, st: Style): void => {
    if (y < area.y + area.h) g.text(area.x, y++, text, st, area);
  };
  const para = (text: string, st: Style, max: number): void => {
    const ls = wrap(text, area.w);
    ls.slice(0, max).forEach((l, i) => {
      line(i === max - 1 && ls.length > max ? truncate(`${l}…`, area.w) : l, st);
    });
  };
  const item = treeItems(d, [n], false)[0];
  // The trees cut long titles to fit their boxes; the selected node's is shown whole here (#184).
  para(`${item?.icon ?? ''} ${n.title}`, S.bold, 4);
  const meta = metaOf(d, n);
  if (meta !== '') line(meta, S.dim);
  const batch = batchOf(n);
  if (batch !== '') line(batch, n.onCriticalPath ? S.red : S.dim);
  // The compact tree has no room for dependencies; the node says both ways (#163 `b`).
  const titleOf = (id: string): string => d.nodes.find((x) => x.id === id)?.title ?? '?';
  const waits = d.deps.filter((x) => x.blockedId === n.id).map((x) => titleOf(x.blockerId));
  const holds = d.deps.filter((x) => x.blockerId === n.id).map((x) => titleOf(x.blockedId));
  if (waits.length > 0) line(`⇠ 等 ${waits.join('、')}`, S.dim);
  if (holds.length > 0) line(`⇢ ${holds.join('、')} 在等它`, S.dim);
  const verdict = verdictText(n);
  if (isVerifying(d, n)) line('🔍 验证中：reviewer 在验收这个节点', S.accent);
  else if (isPlanChecking(d, n)) line('🔍 计划检查中：检查意见会作为评论出现在各节点上', S.accent);
  else if (verdict !== null) {
    const bad = n.verdict?.result !== 'pass';
    if (y < area.y + area.h) {
      const end = g.text(area.x, y, `verdict ${verdict}`, bad ? S.red : S.green, area);
      g.text(end, y, '  t 重验', S.key, area);
      y++;
    }
  }
  const spent = costLine(n);
  if (spent !== null) line(spent, S.dim);
  y++;

  let cursor: { x: number; y: number } | null = null;
  const ask = cardAsk(d, n.id, ui);
  if (ask) {
    const pos = reviewPos(d, ask);
    const where =
      pos === null
        ? `${String(d.asks.indexOf(ask) + 1)}/${String(d.asks.length)}`
        : `这棵树 ${String(pos.inTree)}/${String(pos.ofTree)}${pos.trees > 1 ? ` · 树 ${String(pos.tree)}/${String(pos.trees)}` : ''}`;
    // Collapsed, the card keeps room for the brief; `e` gives it the panel so the whole command
    // or diff being approved can be read before deciding (#131).
    const body =
      ask.kind === 'plan_review'
        ? planLines(d, ask.taskId ?? n.id, ask.body, ask.author)
        : ask.kind === 'permission' && !decidableInCaptain(ask)
          ? terminalFirst(ask.body)
          : [ask.body];
    const bodyLines = body.flatMap((b) => wrap(b, Math.max(1, area.w - 4)));
    const room = area.y + area.h - y;
    const want = bodyLines.length + 3;
    const expanded = ui.askExpanded === ask.id;
    const card = {
      x: area.x,
      y,
      w: area.w,
      // Collapsed, it still takes what the panel can spare beyond a few lines for the brief: a
      // plan note or a short command then reads whole without `e` (#184).
      h: Math.min(room, expanded ? want : Math.min(want, Math.max(9, room - 8))),
    };
    if (card.h >= 4) {
      const more = bodyLines.length > card.h - 3;
      g.box(card, S.borderFocus, {
        // `]` / `}` are in the status bar: the card is too narrow for them next to the position.
        text: `needs you · ${where}${more ? ' · e 展开' : expanded ? ' · e 收起' : ''}`,
        style: S.accentBold,
      });
      const ci = inner(card, 1);
      let cy = ci.y;
      const shown = body.flatMap((b) => wrap(b, ci.w));
      const fits = Math.max(1, ci.h - 1);
      shown.slice(0, fits).forEach((l, i) => {
        const cut = i === fits - 1 && shown.length > fits;
        g.text(ci.x, cy++, cut ? truncate(`${l}…`, ci.w) : l, cardLineStyle(ask, l), ci);
      });
      const last = ci.y + ci.h - 1;
      if (ui.reply?.askId === ask.id) {
        const end = g.text(ci.x, last, `> ${ui.reply.text.replace(/\n/g, ' ⏎ ')}`, S.text, ci);
        // The hint sits in the empty input line as a placeholder: on the line above it covered the
        // question being answered (#177).
        if (ui.reply.text === '') {
          const hint =
            ui.reply.kind === 'sendback'
              ? '写打回的理由（发给 captain）· enter 发送 · esc 取消'
              : 'enter 发送 · esc 取消';
          g.text(end, last, hint, S.dim, ci);
        }
        cursor = { x: Math.min(end, ci.x + ci.w - 1), y: last };
      } else {
        const keys =
          ask.kind === 'permission' && !decidableInCaptain(ask)
            ? 'y 接管终端，在对话框里答'
            : ask.kind === 'permission'
              ? // Only a task under a live leader has someone to route to (#194).
                `y 允许  n 拒绝并说明${leaderFor(d, n) === null ? '' : '  r 转给 leader'}`
              : ask.kind === 'plan_review'
                ? ask.body.includes(PLAN_REVIEW_SEND_BACK)
                  ? 'y 批准  n 打回给 captain  x 不处理'
                  : 'y 批准  2 去 plan 页评论  x 不处理'
                : ask.kind === 'verify_fail'
                  ? 't 重验  a 回答  x 不处理'
                  : 'a 回答  x 不处理';
        g.text(ci.x, last, keys, S.key, ci);
      }
      y += card.h + 1;
    }
  }
  // #108: a plan with options to choose from says how to choose; an option lists what it would do.
  const kids = d.nodes.filter((x) => x.parentId === n.id && x.archivedAt === null);
  const options = kids.filter((x) => x.isOption);
  if (n.phase === 'draft' && options.length > 0) {
    line(`${String(options.length)} 个拆法待选`, S.title);
    para('选中一个 🔀 方案，按 p 两次用它，其余方案归档。', S.key, 2);
    y++;
  }
  if (n.isOption) {
    para(n.brief, S.text, 3);
    line(`子任务 (${String(kids.length)}) · p 两次选这个方案`, S.title);
    for (const k of kids) line(`· ${k.title}`, S.text);
    y++;
  } else if (n.brief.trim() !== '') {
    line('brief', S.title);
    para(n.brief, S.text, 4);
    y++;
  }
  if (n.acceptance.trim() !== '') {
    line('完成条件', S.title);
    para(n.acceptance, S.text, 4);
  }
  return cursor;
}

function noteAuthor(author: string): string {
  if (author === 'captain') return 'captain';
  if (author === 'user') return '你';
  return author.startsWith('run:') ? 'agent' : '备注';
}

/** A plan review's card: what is being approved, and what approve would refuse. */
function planLines(d: Data, rootId: string, body: string, author: string): string[] {
  // plan.submit's note follows a "---" line in the ask body (daemon plans/reviews.ts).
  const note = body.split('\n---\n')[1]?.trim() ?? '';
  const { drafts, missing, options } = planSummary(d, rootId);
  // Captain speaks of subtasks; counting the root too made the card disagree with it (Mac mini 12/17).
  const kids = drafts - (d.nodes.find((x) => x.id === rootId)?.phase === 'draft' ? 1 : 0);
  const out = [`📝 计划草稿 · ${kids > 0 ? `${String(kids)} 个子任务` : '1 个任务'}`];
  if (options > 0) out.push(`🔀 有 ${String(options)} 个拆分方案没选：在方案上按 p 两次选一个`);
  else if (missing.length > 0)
    out.push(`⚠ ${String(missing.length)} 个缺 brief 或完成条件：${missing.join('、')}`);
  else out.push('树在上面，j/k 看每个节点的 brief');
  const open = (d.comments.get(rootId) ?? []).filter((t) => t.state !== 'resolved').length;
  if (open > 0) out.push(`💬 ${String(open)} 条评论没解决（2 进 plan 页看）`);
  // Whoever ran plan.submit wrote the note: a person submitting by hand is not Captain (Mac mini 12/17).
  if (note !== '') out.push(`${noteAuthor(author)}：${note}`);
  return out;
}

function drawTermPanel(
  g: Grid,
  d: Data,
  ui: Ui,
  r: Rect,
  n: TaskNode | null,
  pane: TermPane | null,
): Rect | null {
  const run = n ? runOf(d, n) : null;
  const focused = ui.taskFocus === 'term';
  const title = run ? `${runLabel(run)} · ${run.model} · ${run.state}` : '终端';
  // A finished run has no live terminal to attach to; its output stays in the run log.
  const over = run !== null && run.endedAt !== null && pane?.runId !== run.id;
  const hint = over ? '' : focused ? '接管中，自动消息已暂停 · ^b o 交还' : 'enter 接管终端';
  panel(g, r, title, focused, hint, { kind: 'task-focus', focus: 'term' });
  // The pane is the box's inside, without padding: a real terminal uses every column.
  const area = { x: r.x + 1, y: r.y + 1, w: r.w - 2, h: r.h - 2 };
  if (run && over) {
    const exit = run.exitCode === null ? '' : ` · exit ${String(run.exitCode)}`;
    g.text(area.x + 1, area.y, `run 已结束（${run.state}${exit}）`, S.dim, area);
    g.text(area.x + 1, area.y + 1, `输出记录：capi run log ${run.id.slice(-8)}`, S.dim, area);
    return null;
  }
  if (!run || pane?.runId !== run.id) {
    g.text(area.x + 1, area.y, run ? '连接中…' : '这个节点还没有 run', S.dim, area);
    return run ? area : null;
  }
  const c = pane.draw(g, area);
  if (pane.back > 0) {
    const tag = ` ↑ ${String(pane.back)} 行 · 滚到底回到实时 `;
    g.text(area.x + area.w - textWidth(tag), area.y, tag, { ...S.key, inverse: true }, area);
  }
  if (pane.ended !== null || pane.error !== null) {
    const msg = pane.error ?? `run 已结束（${pane.ended ?? ''}）`;
    g.text(area.x, area.y + area.h - 1, fit(` ${msg}`, area.w), { ...S.dim, inverse: true }, area);
  }
  if (focused && c) g.cursor = c;
  return area;
}

// --- shared ----------------------------------------------------------------------------------

function drawStatus(g: Grid, d: Data, ui: Ui): void {
  const y = g.rows - 1;
  g.fill({ x: 0, y, w: g.cols, h: 1 }, S.dim);
  if (ui.prefix) {
    g.text(
      0,
      y,
      ' ^b … 0 Home · 1-9 任务 · a 等你 · C captain · o 树/终端 · z 放大 · c 新任务 · [ 回看 · : 命令 · ? 键位 · d 退出',
      S.key,
    );
    return;
  }
  if (ui.prompt) {
    const end = g.text(0, y, ` ${ui.prompt.label}：${ui.prompt.text}`, S.text);
    g.text(Math.max(end + 2, g.cols - 22), y, 'enter 确定 · esc 取消', S.faint);
    g.cursor = { x: Math.min(end, g.cols - 1), y };
    return;
  }
  if (ui.scrollMode) {
    g.text(0, y, ' 回看中 · k/j 一行 · u/d 半屏 · g/G 顶/底 · q 回到实时', S.key);
    return;
  }
  if (!d.connected && !d.loaded && d.error === null) {
    g.text(0, y, ' 连接 captaind…', S.dim);
    return;
  }
  if (!d.connected) {
    g.text(0, y, ` 没连上 captaind${d.error ? `：${d.error}` : ''}，重试中…`, S.red);
    return;
  }
  if (ui.flash) {
    g.text(0, y, ` ${ui.flash.text}`, ui.flash.error ? S.red : S.green);
    return;
  }
  const onLinks = ui.screen.kind === 'home' ? ui.homeFocus === 'links' : ui.taskFocus === 'links';
  const tree = currentTree(d, ui);
  const draft = ui.screen.kind === 'task' && tree?.nodes[0]?.phase === 'draft';
  const options = (tree?.nodes ?? []).some((x) => x.isOption && x.archivedAt === null);
  const planTab = ui.screen.kind === 'task' && ui.taskTab === 'plan';
  const hint = ui.mark
    ? ui.mark.kind === 'move'
      ? ' 📌 移动：选新的上级再按 M · 同一个节点再按 M 或 esc 取消'
      : ' 📌 依赖：选要等它的任务再按 b（已有就去掉）· esc 取消'
    : planTab
      ? ui.planFocus === 'md'
        ? ui.planSel !== null
          ? ' 选中中：j/k 扩大 · c 评论选中的行 · esc 取消'
          : ' j/k 移动 · v 选行 · c 评论 · r 回复 · x 解决/重开 · s 源码↔渲染 · K 检查拆分 · tab 计划树 · y×2 批准 · 1 任务页'
        : ' j/k/h/l 选 · c 评论节点 · K 检查拆分 · o 模型 · E effort · s 大小 · + 子任务 · d×2 删 · M 移动 · b 依赖 · tab 文档'
      : onLinks
        ? ' j/k 选 · o 打开 · PR: u 刷新 f 让 agent 修 r×2 标 ready · 证据: t 重验 · tab 换区'
        : ui.screen.kind === 'home' && ui.homeFocus === 'chat' && captainTerminal(d)
          ? ' 键都给 captain · ^b t 回聊天 · ^b o 离开终端 · ^b ? 键位'
          : ui.screen.kind === 'home'
            ? ' tab 换区 · j/k 选 · enter 进任务 · m 操作 · i 发消息 · c 聊天 · ] 下一件等你 · } 下一棵树 · ^b ? 键位'
            : ui.taskFocus === 'term'
              ? ' 键都给 agent · ^b o 交还并回到树 · ^b z 放大 · ^b 0 Home'
              : draft && !options
                ? ' 草稿 · y×2 批准 · + 子任务 · o 模型 · E effort · s 大小 · d×2 删 · M 移动 · b 依赖 · m 更多 · ^b ? 键位'
                : options
                  ? ' j/k/h/l 选节点 · p 两次选 🔀 方案 · m 操作 · i 发消息 · ] 下一件 · ^b 0 Home'
                  : ' j/k/h/l 选节点 · enter 接管终端 · m 操作 · i 发消息 · t 重验 · ] 下一件 · } 下一棵树 · tab Links · ^b 0 Home';
  g.text(0, y, hint, S.faint);
}

const HELP = [
  ['^b 0', 'Home'],
  ['^b 1–9', '第 N 个主任务'],
  ['^b n / p', '下 / 上一个主任务'],
  ['^b a  或 ]', '下一件等你的事（一棵树看完再到下一棵）'],
  ['} / {', '下 / 上一棵有事等你的树'],
  ['t', '重验选中的节点（verify 命令 + verifier）'],
  ['^b C', '回 Home 跟 captain 说话'],
  ['^b t', 'captain 聊天 ↔ 真终端（同一会话）'],
  ['^b r', 'captain 原始事件（工具调用、结果）'],
  ['^b o', '树 ↔ 终端'],
  ['^b z', '放大 / 还原终端'],
  ['^b c', '新建主任务（草稿，y 两次批准后才跑）'],
  ['^b ,', '主任务改名'],
  ['^b &', '归档主任务（按两次）'],
  ['^b [', '终端回看（q 退出）'],
  ['^b :', '跑一条 capi 命令'],
  ['^b h', '已归档的任务：看树、恢复、彻底删除'],
  ['enter / ⌥enter', '发送 / 换行（也可 ^j；支持的终端里 ⇧enter）'],
  ['^b B', '在浏览器打开这一页'],
  ['^b ^b', '把 Ctrl+b 发给 agent'],
  ['^b d', '退出（agent 继续跑）'],
  ['j k / ↑↓', '选'],
  ['h l / ←→', '父节点 / 子节点'],
  ['enter', '进任务 / 进终端 / 打开'],
  ['i', '给选中的节点发消息（有 agent 在跑就直接发给它，否则经 captain）'],
  ['m / 右键', '任务操作：起停 run、换模型重跑、完成/取消/卡住'],
  ['', '验收、加子任务、改名/brief/验收标准/模型'],
  ['', '归档、删除（都要按两次）'],
  ['1 / 2', '任务页的两个 tab：1 任务、2 plan（Links 里的 计划 行按 p 也进）'],
  [
    'plan 页',
    'tab 文档↔计划树 · j/k 空格 滚动 · s 源码↔渲染 · K 检查拆分 · y 两次批准草稿 · esc 回任务',
  ],
  ['v  c', '评论：v 选几行（不按 v 就是光标这一行）再按 c；树节点上按 c 评论整个节点'],
  ['r  x', '光标在评论上：r 回复、x 解决 / 重开；▌ = 这行有没解决的评论，节点 💬N'],
  ['o  E  s', '改计划：模型 / effort / 大小，每按一次换下一个（最后回到默认）'],
  ['+', '加子任务'],
  ['d d', '删掉子树：草稿直接删，已批准或跑过的归档（^b h 能恢复）'],
  ['M … M', '移动：M 标记，选新的上级再按 M'],
  ['b … b', '依赖：b 标记先做的，选要等它的再按 b（再来一次去掉）；esc 取消标记'],
  ['v', '方框树 ↔ 列表'],
  ['y n r', '允许 / 拒绝并说明 / 转给 leader'],
  ['e', '展开 / 收起等你卡片（看完整命令或改动）'],
  ['a  x', '回答 / 不处理'],
  ['p', '选中的 🔀 方案就用它（按两次）'],
  ['K', '请 reviewer 检查选中节点下的拆分（只给意见，不改树）'],
  ['o', '浏览器打开链接'],
  ['Links 改动', '选中节点改了哪些文件；enter 看 diff，⚠ = 多个子任务改过，⏳ = 未合并'],
  ['红框', '关键路径上的子任务；“批次 N” = 依赖批次'],
  ['tab', '换区'],
  ['鼠标', '点击选中 · 双击进入 · 右键菜单 · 滚轮'],
];

export function drawHelp(g: Grid): void {
  const w = Math.min(72, g.cols - 4);
  const h = Math.min(HELP.length + 4, g.rows - 2);
  const r = { x: Math.floor((g.cols - w) / 2), y: Math.floor((g.rows - h) / 2), w, h };
  g.fill(r, { ...S.text, bg: '#15181D' });
  const a = panel(g, r, '键位 · 任意键关闭', true);
  HELP.slice(0, a.h).forEach(([k, v], i) => {
    g.text(a.x, a.y + i, fit(k ?? '', 16), { ...S.key, bg: '#15181D' }, a);
    g.text(a.x + 16, a.y + i, v ?? '', { ...S.text, bg: '#15181D' }, a);
  });
}

/** Right-click menu on a tree node, drawn where the click was and kept on screen. */
export function drawMenu(g: Grid, ui: Ui): void {
  const m = ui.menu;
  if (!m) return;
  const w = Math.max(...m.items.map((i) => textWidth(i.label))) + 6;
  const h = m.items.length + 2;
  const x = Math.max(0, Math.min(m.x, g.cols - w));
  const y = Math.max(0, Math.min(m.y, g.rows - h));
  const bg = '#15181D';
  g.fill({ x, y, w, h }, { ...S.text, bg });
  g.box({ x, y, w, h }, S.borderFocus);
  m.items.forEach((it, i) => {
    const sel = i === m.index;
    const st = sel ? S.selected : { ...S.text, bg };
    g.fill({ x: x + 1, y: y + 1 + i, w: w - 2, h: 1 }, st);
    g.text(x + 2, y + 1 + i, `${sel ? '▸ ' : '  '}${it.label}`, st);
    g.hit({ x: x + 1, y: y + 1 + i, w: w - 2, h: 1 }, { kind: 'menu', index: i });
  });
}

/** `^b :` output, from the top; scrolls when it is longer than the screen. */
export interface Output {
  title: string;
  text: string;
  /** First line shown; clamped here, where the height is known. */
  top: number;
  /** Set by the last draw: more lines than fit, so keys scroll instead of closing. */
  long?: boolean;
  /** A unified diff: + green, - red, @@ accent. */
  diff?: boolean;
}

function diffLineStyle(l: string, bg: string): Style {
  if (l.startsWith('+++') || l.startsWith('---') || l.startsWith('diff ') || l.startsWith('index '))
    return { ...S.dim, bg };
  if (l.startsWith('+')) return { ...S.green, bg };
  if (l.startsWith('-')) return { ...S.red, bg };
  if (l.startsWith('@@')) return { ...S.accent, bg };
  return { ...S.text, bg };
}

export function drawOutput(g: Grid, out: Output): void {
  const w = Math.min(out.diff === true ? 140 : 100, g.cols - 4);
  const bg = '#15181D';
  // Style by the source line, so a wrapped `+` line stays green on its second row.
  const styled = out.text
    .replace(/\n$/, '')
    .split('\n')
    .flatMap((l) => {
      const st = out.diff === true ? diffLineStyle(l, bg) : { ...S.text, bg };
      return wrap(l.replaceAll('\t', '    '), w - 4).map((part) => ({ part, st }));
    });
  const lines = styled.map((x) => x.part);
  const h = Math.min(lines.length + 2, g.rows - 2);
  const r = { x: Math.floor((g.cols - w) / 2), y: Math.floor((g.rows - h) / 2), w, h };
  g.fill(r, { ...S.text, bg });
  const long = lines.length > h - 2;
  out.long = long;
  out.top = Math.max(0, Math.min(out.top, lines.length - (h - 2)));
  const where = long
    ? ` · ${String(out.top + 1)}–${String(out.top + h - 2)}/${String(lines.length)} · j/k/空格 滚动 · q 关闭`
    : ' · 任意键关闭';
  const a = panel(g, r, `${truncate(out.title, w - 6 - textWidth(where))}${where}`, true);
  styled.slice(out.top, out.top + a.h).forEach((l, i) => g.text(a.x, a.y + i, l.part, l.st, a));
}

/** `^b h`: archived tasks on the left, the selected one's subtree on the right. */
export function drawArchived(g: Grid, a: Archived): void {
  const w = Math.min(120, g.cols - 4);
  const h = Math.min(g.rows - 2, 30);
  const r = { x: Math.floor((g.cols - w) / 2), y: Math.floor((g.rows - h) / 2), w, h };
  const bg = '#15181D';
  g.fill(r, { ...S.text, bg });
  const body = panel(
    g,
    r,
    `已归档 (${String(a.items.length)}) · j/k 选 · r 恢复 · D 彻底删除（按两次）· q 关闭`,
    true,
  );
  const st = { ...S.text, bg };
  const dim = { ...S.dim, bg };
  if (a.loading) {
    g.text(body.x, body.y, '加载中…', dim, body);
    return;
  }
  if (a.items.length === 0) {
    g.text(body.x, body.y, '没有归档的任务', dim, body);
    return;
  }
  const footer = a.armed ? wrap(a.armed.summary, body.w) : [];
  const listH = body.h - (footer.length > 0 ? footer.length + 1 : 0);
  const leftW = Math.floor(body.w * 0.45);
  const top = Math.max(0, a.index - listH + 1);
  a.items.slice(top, top + listH).forEach((it, i) => {
    const sel = top + i === a.index;
    const day = (it.root.archivedAt ?? '').slice(0, 10);
    const line = `${sel ? '▸ ' : '  '}${it.root.title}`;
    const right = `${String(it.nodes.length)} 个 · ${day}`;
    const rowSt = sel ? { ...S.selected } : st;
    if (sel) g.fill({ x: body.x, y: body.y + i, w: leftW, h: 1 }, rowSt);
    g.text(body.x, body.y + i, fit(line, leftW - textWidth(right) - 1), rowSt, body);
    g.text(body.x + leftW - textWidth(right), body.y + i, right, sel ? rowSt : dim, body);
  });
  // The selected subtree, indented, as it was when archived.
  const cur = a.items[a.index];
  if (cur) {
    const depth = new Map<string, number>([[cur.root.id, 0]]);
    const tx = body.x + leftW + 2;
    const area = { x: tx, y: body.y, w: body.w - leftW - 2, h: listH };
    cur.nodes.slice(0, listH).forEach((n, i) => {
      const dd = n.parentId === null ? 0 : (depth.get(n.parentId) ?? 0) + 1;
      depth.set(n.id, dd);
      g.text(
        tx,
        body.y + i,
        `${'  '.repeat(dd)}${dd > 0 ? '└ ' : ''}${n.title}`,
        i === 0 ? st : dim,
        area,
      );
    });
  }
  footer.forEach((l, i) => g.text(body.x, body.y + listH + 1 + i, l, { ...S.red, bg }, body));
}

/**
 * A permission only the terminal can answer ends with why and where to answer; a collapsed card cut
 * exactly that off behind "…" (Mac mini 12/17), so it goes first.
 */
export function terminalFirst(body: string): string[] {
  const cut = body.lastIndexOf('\n\n');
  return cut < 0 ? [body] : [body.slice(cut + 2), body.slice(0, cut)];
}
