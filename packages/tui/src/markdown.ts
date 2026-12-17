import { graphemes, graphemeWidth } from './width.ts';

/**
 * PLAN.md for the terminal (TUI.md §3 plan tab): a small glow-like renderer, enough for what
 * plan.get generates and what Captain writes as prose (headings, lists, quotes, code fences, rules,
 * bold, inline code, links). ASCII diagrams in fences are kept as they are: never wrapped.
 */
export type MdStyle =
  | 'h1'
  | 'h2'
  | 'h3'
  | 'text'
  | 'bold'
  | 'italic'
  | 'code'
  | 'fence'
  | 'link'
  | 'quote'
  | 'bullet'
  | 'rule'
  | 'gutter';

export interface MdSeg {
  text: string;
  style: MdStyle;
}

/** One screen row, and the source line (0-based) it came from. */
export interface MdRow {
  src: number;
  segs: MdSeg[];
}

/** `**bold**`, `` `code` ``, `[text](url)`, `_italic_` / `*italic*` inside one line. */
export function inline(text: string, base: MdStyle = 'text'): MdSeg[] {
  const out: MdSeg[] = [];
  const re =
    /\*\*(.+?)\*\*|`([^`]+)`|\[([^\]]+)\]\(([^)\s]+)\)|(?<![\w*])[_*]([^_*]+?)[_*](?![\w*])/g;
  let at = 0;
  for (const m of text.matchAll(re)) {
    if (m.index > at) out.push({ text: text.slice(at, m.index), style: base });
    if (m[1] !== undefined) out.push({ text: m[1], style: 'bold' });
    else if (m[2] !== undefined) out.push({ text: m[2], style: 'code' });
    else if (m[3] !== undefined) out.push({ text: m[3], style: 'link' });
    else if (m[5] !== undefined) out.push({ text: m[5], style: 'italic' });
    at = m.index + m[0].length;
  }
  if (at < text.length) out.push({ text: text.slice(at), style: base });
  return out;
}

/** Wrap styled text to `width` cells, at a space when there is one; `indent` starts later rows. */
export function wrapSegs(segs: readonly MdSeg[], width: number, indent: MdSeg | null): MdSeg[][] {
  const rows: MdSeg[][] = [];
  interface G {
    g: string;
    style: MdStyle;
    w: number;
  }
  let line: G[] = [];
  let w = 0;
  let lastSpace = -1;
  const push = (gs: G[]): void => {
    const row: MdSeg[] = [];
    for (const x of gs) {
      const prev = row.at(-1);
      if (prev?.style === x.style) prev.text += x.g;
      else row.push({ text: x.g, style: x.style });
    }
    rows.push(row);
  };
  const indentW =
    indent === null ? 0 : [...graphemes(indent.text)].reduce((a, g) => a + graphemeWidth(g), 0);
  const startRow = (): void => {
    line =
      indent === null || rows.length === 0
        ? []
        : [...graphemes(indent.text)].map((g) => ({ g, style: indent.style, w: graphemeWidth(g) }));
    w = rows.length === 0 ? 0 : indentW;
    lastSpace = -1;
  };
  startRow();
  for (const seg of segs) {
    for (const g of graphemes(seg.text)) {
      const gw = graphemeWidth(g);
      if (g === ' ' && w + gw > width) {
        // The space at the edge is the break itself.
        push(line);
        startRow();
        continue;
      }
      if (w + gw > width && line.length > 0) {
        const cut = lastSpace > 0 ? lastSpace : line.length;
        const rest = line.slice(lastSpace > 0 ? cut + 1 : cut);
        push(line.slice(0, cut));
        startRow();
        for (const x of rest) {
          line.push(x);
          w += x.w;
        }
      }
      if (g === ' ') lastSpace = line.length;
      line.push({ g, style: seg.style, w: gw });
      w += gw;
    }
  }
  push(line);
  return rows;
}

/** The rendered view. */
export function renderMarkdown(src: string, width: number): MdRow[] {
  const rows: MdRow[] = [];
  const lines = src.replace(/\n$/, '').split('\n');
  let fenced = false;
  const add = (i: number, segs: MdSeg[], indent: MdSeg | null = null): void => {
    for (const r of wrapSegs(segs, Math.max(4, width), indent)) rows.push({ src: i, segs: r });
  };
  lines.forEach((line, i) => {
    if (/^\s*```/.test(line)) {
      fenced = !fenced;
      rows.push({ src: i, segs: [{ text: '─'.repeat(Math.min(width, 20)), style: 'fence' }] });
      return;
    }
    if (fenced) {
      // Diagrams keep their shape: cut, never wrapped.
      rows.push({ src: i, segs: [{ text: line, style: 'code' }] });
      return;
    }
    const h = /^(#{1,6})\s+(.*)$/.exec(line);
    if (h) {
      const level = h[1]?.length ?? 1;
      const st: MdStyle = level === 1 ? 'h1' : level === 2 ? 'h2' : 'h3';
      add(i, inline(h[2] ?? '', st));
      return;
    }
    if (/^\s*([-*_])(\s*\1){2,}\s*$/.test(line)) {
      rows.push({ src: i, segs: [{ text: '─'.repeat(width), style: 'rule' }] });
      return;
    }
    const q = /^>\s?(.*)$/.exec(line);
    if (q) {
      add(i, [{ text: '│ ', style: 'quote' }, ...inline(q[1] ?? '', 'quote')], {
        text: '│ ',
        style: 'quote',
      });
      return;
    }
    const li = /^(\s*)([-*+]|\d+[.)])\s+(.*)$/.exec(line);
    if (li) {
      const pad = li[1] ?? '';
      const mark = /\d/.test(li[2] ?? '') ? `${li[2] ?? ''} ` : '• ';
      add(i, [{ text: pad + mark, style: 'bullet' }, ...inline(li[3] ?? '')], {
        text: ' '.repeat(pad.length + mark.length),
        style: 'text',
      });
      return;
    }
    add(i, inline(line));
  });
  return rows;
}

/** The source view: every line as written, behind a line-number gutter, wrapped. */
export function renderSource(src: string, width: number): MdRow[] {
  const lines = src.replace(/\n$/, '').split('\n');
  const gw = String(lines.length).length + 1;
  const rows: MdRow[] = [];
  lines.forEach((line, i) => {
    const wrapped = wrapSegs([{ text: line, style: 'text' }], Math.max(4, width - gw), null);
    wrapped.forEach((segs, j) => {
      const gutter = j === 0 ? String(i + 1).padStart(gw - 1) + ' ' : ' '.repeat(gw);
      rows.push({ src: i, segs: [{ text: gutter, style: 'gutter' }, ...segs] });
    });
  });
  return rows;
}
