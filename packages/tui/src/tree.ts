import { type Grid, type Rect, type Style } from './screen.ts';
import { fit, textWidth, truncate } from './width.ts';

/** What the tree views need of a task; built from TaskNode by the caller. */
export interface TreeItem {
  id: string;
  parentId: string | null;
  /** Status emoji, e.g. 🔄. */
  icon: string;
  title: string;
  /** Second line: role, model, `2/5`… Empty in compact mode. */
  meta: string;
  /** Names of tasks this one waits for, shown as `⇠ name`. */
  waitsFor: readonly string[];
  /** 0..1, drawn as a bar under the meta when not null. */
  progress: number | null;
  /** Needs the person (open ask, failed check): its box border is drawn in the lit style. */
  lit?: boolean;
  /** On the tree's critical path (§5.6): its box is drawn red. */
  critical?: boolean;
  /** Text being typed into this node (`i`): drawn in the box in place of the meta, compact or not. */
  input?: string;
}

export interface TreeStyles {
  box: Style;
  selectedBox: Style;
  /** Border of a lit node that is not selected. */
  litBox: Style;
  criticalBox: Style;
  title: Style;
  meta: Style;
  line: Style;
  dep: Style;
  barDone: Style;
  barTodo: Style;
}

export interface PlacedNode {
  item: TreeItem;
  depth: number;
  /** Box position in tree coordinates (before scrolling). */
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface TreeLayout {
  nodes: PlacedNode[];
  width: number;
  height: number;
  /** Visual order for j/k: depth-first, as drawn top to bottom. */
  order: string[];
}

/** Children of each id, in the order the items came (callers sort by `ord`). */
export function childrenOf(items: readonly TreeItem[]): Map<string | null, TreeItem[]> {
  const ids = new Set(items.map((i) => i.id));
  const by = new Map<string | null, TreeItem[]>();
  for (const it of items) {
    // A node whose parent is not in the list is a root of what we were given.
    const p = it.parentId !== null && ids.has(it.parentId) ? it.parentId : null;
    const list = by.get(p) ?? [];
    list.push(it);
    by.set(p, list);
  }
  return by;
}

const GAP_X = 4;
/** Narrowest a box gets when columns are squeezed to fit: icon and a few words of title. */
const MIN_BOX_WIDTH = 16;

/**
 * Horizontal box tree (the canvas's 方框树): depth goes right, siblings stack down, a parent lines up
 * with its first child. Box width is per depth so columns line up; `compact` keeps only icon+title.
 */
export function layoutBoxes(
  items: readonly TreeItem[],
  opts: { compact: boolean; maxBoxWidth: number; fitWidth?: number },
): TreeLayout {
  const kids = childrenOf(items);
  const depthOf = new Map<string, number>();
  const walk = (parent: string | null, d: number): void => {
    for (const c of kids.get(parent) ?? []) {
      depthOf.set(c.id, d);
      walk(c.id, d + 1);
    }
  };
  walk(null, 0);

  const colWidth: number[] = [];
  for (const it of items) {
    const d = depthOf.get(it.id) ?? 0;
    const content = Math.max(
      textWidth(`${it.icon} ${it.title}`),
      opts.compact ? 0 : textWidth(it.meta),
      opts.compact || it.waitsFor.length === 0 ? 0 : textWidth(`⇠ ${it.waitsFor.join(', ')}`),
      it.input === undefined ? 0 : textWidth(`> ${it.input}`) + 1,
    );
    colWidth[d] = Math.min(opts.maxBoxWidth, Math.max(colWidth[d] ?? 0, content + 4));
  }
  if (opts.fitWidth !== undefined && colWidth.length > 0) {
    // Narrower boxes (titles end in …) beat a scrolled view that cuts the root box mid-title (#194).
    const n = colWidth.length;
    const total = colWidth.reduce((a, b) => a + b, 0) + GAP_X * (n - 1);
    const cap = Math.floor((opts.fitWidth - GAP_X * (n - 1)) / n);
    // Too deep to fit even squeezed: keep the titles readable and scroll by columns instead.
    if (total > opts.fitWidth && cap >= MIN_BOX_WIDTH)
      for (let d = 0; d < n; d++) colWidth[d] = Math.min(colWidth[d] ?? 0, cap);
  }
  const colX: number[] = [];
  let x = 0;
  for (let d = 0; d < colWidth.length; d++) {
    colX[d] = x;
    x += (colWidth[d] ?? 0) + GAP_X;
  }

  const heightOf = (it: TreeItem): number => {
    if (opts.compact) return it.input === undefined ? 3 : 4;
    let lines = 2;
    if (it.waitsFor.length > 0) lines++;
    if (it.progress !== null) lines++;
    return lines + 2;
  };

  const nodes: PlacedNode[] = [];
  const order: string[] = [];
  let maxY = 0;
  // Returns the next free row after this subtree.
  const place = (it: TreeItem, d: number, y: number): number => {
    const h = heightOf(it);
    nodes.push({ item: it, depth: d, x: colX[d] ?? 0, y, w: colWidth[d] ?? 8, h });
    order.push(it.id);
    let next = y;
    const cs = kids.get(it.id) ?? [];
    for (const c of cs) next = place(c, d + 1, next);
    const end = Math.max(y + h, next);
    maxY = Math.max(maxY, end);
    return end + (cs.length === 0 ? 0 : 0) + (d === 0 ? 1 : 0);
  };
  let y = 0;
  for (const r of kids.get(null) ?? []) y = place(r, 0, y);
  return { nodes, width: Math.max(0, x - GAP_X), height: maxY, order };
}

/** The last `max` cells of a string. */
function tail(text: string, max: number): string {
  if (textWidth(text) <= max) return text;
  const chars = Array.from(text);
  let out = '';
  for (let i = chars.length - 1; i >= 0; i--) {
    const next = `${chars[i] ?? ''}${out}`;
    if (textWidth(next) > max - 1) break;
    out = next;
  }
  return `…${out}`;
}

function bar(width: number, progress: number): { done: string; todo: string } {
  const n = Math.round(Math.max(0, Math.min(1, progress)) * width);
  return { done: '█'.repeat(n), todo: '░'.repeat(width - n) };
}

/**
 * Scroll so the selected box is fully inside the viewport, keeping the old scroll if it already is.
 * Sideways it moves by whole columns, so a box is never shown cut through its title (#194).
 */
export function scrollTo(
  layout: TreeLayout,
  selected: string | null,
  view: { w: number; h: number },
  prev: { x: number; y: number },
): { x: number; y: number } {
  const n = layout.nodes.find((p) => p.item.id === selected);
  if (!n) return prev;
  let { x, y } = prev;
  if (layout.width <= view.w) x = 0;
  else {
    const cols = [...new Set(layout.nodes.map((p) => p.x))].sort((a, b) => a - b);
    x = cols.filter((c) => c <= x).at(-1) ?? 0;
    if (n.x < x) x = n.x;
    if (n.x + n.w > x + view.w) x = cols.find((c) => c <= n.x && n.x + n.w <= c + view.w) ?? n.x;
  }
  if (n.y < y) y = n.y;
  if (n.y + n.h > y + view.h) y = n.y + n.h - view.h;
  return { x: Math.max(0, x), y: Math.max(0, y) };
}

/**
 * Draw the box tree into `area`, scrolled by `scroll`. `inline` puts a text line inside the
 * selected box (the `i` message input) and returns where the cursor goes.
 */
export function drawBoxes(
  g: Grid,
  area: Rect,
  layout: TreeLayout,
  st: TreeStyles,
  sel: string | null,
  scroll: { x: number; y: number },
): { x: number; y: number } | null {
  const ox = area.x - scroll.x;
  const oy = area.y - scroll.y;
  const byId = new Map(layout.nodes.map((n) => [n.item.id, n]));
  const put = (x: number, y: number, ch: string, s: Style): void => {
    const sx = ox + x;
    const sy = oy + y;
    if (sx >= area.x && sx < area.x + area.w && sy >= area.y && sy < area.y + area.h)
      g.set(sx, sy, { ch, width: 1, style: s });
  };

  // Connectors first, boxes on top. Parent's mid-row → spine → each child's mid-row.
  for (const n of layout.nodes) {
    const kids = layout.nodes.filter((c) => c.item.parentId === n.item.id && byId.has(c.item.id));
    if (kids.length === 0) continue;
    const py = n.y + 1;
    const spineX = n.x + n.w + 1;
    put(n.x + n.w, py, '─', st.line);
    const last = kids[kids.length - 1];
    const lastY = last ? last.y + 1 : py;
    for (let y = py; y <= lastY; y++) put(spineX, y, '│', st.line);
    for (const c of kids) {
      const cy = c.y + 1;
      const isFirst = cy === py;
      const isLast = c === last;
      put(spineX, cy, isFirst ? (isLast ? '─' : '┬') : isLast ? '└' : '├', st.line);
      for (let x = spineX + 1; x < c.x; x++) put(x, cy, '─', st.line);
    }
  }

  let cursor: { x: number; y: number } | null = null;
  const clipOf = (n: PlacedNode): Rect => {
    // Intersect the box's inside with the area so text never escapes the pane.
    const x0 = Math.max(area.x, ox + n.x + 2);
    const x1 = Math.min(area.x + area.w, ox + n.x + n.w - 2);
    return { x: x0, y: area.y, w: Math.max(0, x1 - x0), h: area.h };
  };
  for (const n of layout.nodes) {
    const bx = ox + n.x;
    const by = oy + n.y;
    if (bx + n.w <= area.x || bx >= area.x + area.w || by + n.h <= area.y || by >= area.y + area.h)
      continue;
    const isSel = n.item.id === sel;
    const boxStyle = isSel
      ? st.selectedBox
      : n.item.lit === true
        ? st.litBox
        : n.item.critical === true
          ? st.criticalBox
          : st.box;
    {
      // Clickable: the part of the box inside the area.
      const x0 = Math.max(area.x, bx);
      const y0 = Math.max(area.y, by);
      const x1 = Math.min(area.x + area.w, bx + n.w);
      const y1 = Math.min(area.y + area.h, by + n.h);
      g.hit({ x: x0, y: y0, w: x1 - x0, h: y1 - y0 }, { kind: 'node', id: n.item.id });
    }
    // Box border clipped to the area.
    const edges: [number, number, string][] = [
      [0, 0, '╭'],
      [n.w - 1, 0, '╮'],
      [0, n.h - 1, '╰'],
      [n.w - 1, n.h - 1, '╯'],
    ];
    for (let x = 1; x < n.w - 1; x++) edges.push([x, 0, '─'], [x, n.h - 1, '─']);
    for (let y = 1; y < n.h - 1; y++) edges.push([0, y, '│'], [n.w - 1, y, '│']);
    for (let y = 1; y < n.h - 1; y++)
      for (let x = 1; x < n.w - 1; x++) put(n.x + x, n.y + y, ' ', { ...boxStyle, fg: null });
    for (const [x, y, ch] of edges) put(n.x + x, n.y + y, ch, boxStyle);

    const inner = n.w - 4;
    const clip = clipOf(n);
    const line = (row: number, text: string, s: Style): void => {
      const sy = by + row;
      if (sy < area.y || sy >= area.y + area.h) return;
      g.text(bx + 2, sy, fit(text, inner), s, { ...clip, y: sy, h: 1 });
    };
    let row = 1;
    const bg = isSel ? { bg: st.selectedBox.bg } : {};
    line(row++, truncate(`${n.item.icon} ${n.item.title}`, inner), { ...st.title, ...bg });
    if (n.h > 3) {
      if (n.item.input !== undefined) {
        // Show the end of what is being typed, so the cursor is always in view.
        const shown = tail(`> ${n.item.input}`, inner - 1);
        line(row, shown, { ...st.title, ...bg });
        const cx = bx + 2 + textWidth(shown);
        if (cx < area.x + area.w && by + row >= area.y && by + row < area.y + area.h)
          cursor = { x: cx, y: by + row };
        row++;
      } else {
        line(row++, n.item.meta, { ...st.meta, ...bg });
      }
      if (n.item.waitsFor.length > 0)
        line(row++, `⇠ ${n.item.waitsFor.join(', ')}`, { ...st.dep, ...bg });
      if (n.item.progress !== null) {
        const b = bar(inner, n.item.progress);
        const sy = by + row;
        if (sy >= area.y && sy < area.y + area.h) {
          const end = g.text(bx + 2, sy, b.done, st.barDone, { ...clip, y: sy, h: 1 });
          g.text(end, sy, b.todo, st.barTodo, { ...clip, y: sy, h: 1 });
        }
      }
    }
  }
  return cursor;
}

/** The vertical list mode (`v`): one line per task, tree drawn with ├─ └─ like `tree(1)`. */
export function listOrder(items: readonly TreeItem[]): { item: TreeItem; prefix: string }[] {
  const kids = childrenOf(items);
  const out: { item: TreeItem; prefix: string }[] = [];
  const walk = (parent: string | null, lead: string, root: boolean): void => {
    const cs = kids.get(parent) ?? [];
    cs.forEach((c, i) => {
      const last = i === cs.length - 1;
      out.push({ item: c, prefix: root ? '' : `${lead}${last ? '└─ ' : '├─ '}` });
      walk(c.id, root ? '' : `${lead}${last ? '   ' : '│  '}`, false);
    });
  };
  walk(null, '', true);
  return out;
}

export function drawList(
  g: Grid,
  area: Rect,
  items: readonly TreeItem[],
  st: TreeStyles,
  sel: string | null,
  scrollY: number,
): void {
  const rows = listOrder(items);
  rows.slice(scrollY, scrollY + area.h).forEach((r, i) => {
    const y = area.y + i;
    const isSel = r.item.id === sel;
    const bg = isSel ? { bg: st.selectedBox.bg } : {};
    if (isSel) g.fill({ x: area.x, y, w: area.w, h: 1 }, { ...st.title, ...bg });
    g.hit({ x: area.x, y, w: area.w, h: 1 }, { kind: 'node', id: r.item.id });
    let x = g.text(area.x, y, r.prefix, { ...st.line, ...bg }, area);
    const label = truncate(`${r.item.icon} ${r.item.title}`, area.x + area.w - x);
    const titleStyle = !isSel && r.item.lit === true ? st.litBox : st.title;
    x = g.text(x, y, label, { ...titleStyle, ...bg }, area);
    const extra = [
      r.item.meta,
      r.item.waitsFor.length > 0 ? `⇠ ${r.item.waitsFor.join(', ')}` : '',
    ].filter((s) => s !== '');
    if (extra.length > 0) g.text(x + 2, y, extra.join('  '), { ...st.meta, ...bg }, area);
  });
}
