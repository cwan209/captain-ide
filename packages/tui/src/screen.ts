import type { Hit, HitTarget } from './hits.ts';
import { graphemes, graphemeWidth } from './width.ts';

/** A color is `#rrggbb`, an xterm palette index 0–255, or null for the terminal's default. */
export type Color = string | number | null;

export interface Style {
  fg: Color;
  bg: Color;
  bold: boolean;
  dim: boolean;
  italic: boolean;
  underline: boolean;
  inverse: boolean;
}

export const PLAIN: Style = {
  fg: null,
  bg: null,
  bold: false,
  dim: false,
  italic: false,
  underline: false,
  inverse: false,
};

export function style(s: Partial<Style>): Style {
  return { ...PLAIN, ...s };
}

/**
 * One cell. A wide grapheme sits in its first cell with width 2; the cell after it is a
 * continuation (width 0, empty text) that the renderer skips.
 */
export interface Cell {
  ch: string;
  width: 0 | 1 | 2;
  style: Style;
}

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

const BLANK: Cell = { ch: ' ', width: 1, style: PLAIN };

/** The whole screen as cells: views draw into it, `diff` turns two frames into the fewest bytes. */
export class Grid {
  readonly cols: number;
  readonly rows: number;
  readonly cells: Cell[];
  /** Where the terminal cursor should end up, and whether it shows (focused text input). */
  cursor: { x: number; y: number } | null = null;
  /** Clickable regions of this frame, in drawing order (hits.ts). */
  readonly hits: Hit[] = [];

  constructor(cols: number, rows: number) {
    this.cols = Math.max(1, cols);
    this.rows = Math.max(1, rows);
    this.cells = Array.from({ length: this.cols * this.rows }, () => BLANK);
  }

  hit(r: Rect, target: HitTarget): void {
    if (r.w > 0 && r.h > 0) this.hits.push({ ...r, target });
  }

  get(x: number, y: number): Cell {
    return this.cells[y * this.cols + x] ?? BLANK;
  }

  set(x: number, y: number, cell: Cell): void {
    if (x < 0 || y < 0 || x >= this.cols || y >= this.rows) return;
    // Overwriting half of a wide character blanks the other half, as terminals do.
    const old = this.get(x, y);
    if (old.width === 0 && x > 0)
      this.cells[y * this.cols + x - 1] = { ...BLANK, style: old.style };
    if (old.width === 2 && x + 1 < this.cols)
      this.cells[y * this.cols + x + 1] = { ...BLANK, style: old.style };
    this.cells[y * this.cols + x] = cell;
  }

  /**
   * Write text from (x, y), clipped to `clip` (default: the row from x to the screen edge).
   * Returns the column after the last cell written. A wide grapheme that would straddle the clip
   * edge is replaced by a space, so nothing spills into a neighbouring pane.
   */
  text(x: number, y: number, text: string, st: Style = PLAIN, clip?: Rect): number {
    const left = clip ? clip.x : 0;
    const right = clip ? Math.min(this.cols, clip.x + clip.w) : this.cols;
    if (clip && (y < clip.y || y >= clip.y + clip.h)) return x;
    let col = x;
    for (const g of graphemes(text)) {
      const w = graphemeWidth(g);
      if (w === 0) continue;
      if (col >= right) break;
      if (col + w > right) {
        if (col >= left) this.set(col, y, { ch: ' ', width: 1, style: st });
        col = right;
        break;
      }
      if (col >= left) {
        this.set(col, y, { ch: g, width: w === 2 ? 2 : 1, style: st });
        if (w === 2) this.set(col + 1, y, { ch: '', width: 0, style: st });
      }
      col += w;
    }
    return col;
  }

  fill(r: Rect, st: Style = PLAIN, ch = ' '): void {
    for (let y = r.y; y < r.y + r.h; y++)
      for (let x = r.x; x < r.x + r.w; x++) this.set(x, y, { ch, width: 1, style: st });
  }

  /** Rounded box border; the title sits on the top edge after the corner. */
  box(r: Rect, st: Style, title?: { text: string; style: Style }): void {
    if (r.w < 2 || r.h < 2) return;
    const right = r.x + r.w - 1;
    const bottom = r.y + r.h - 1;
    this.set(r.x, r.y, { ch: '╭', width: 1, style: st });
    this.set(right, r.y, { ch: '╮', width: 1, style: st });
    this.set(r.x, bottom, { ch: '╰', width: 1, style: st });
    this.set(right, bottom, { ch: '╯', width: 1, style: st });
    for (let x = r.x + 1; x < right; x++) {
      this.set(x, r.y, { ch: '─', width: 1, style: st });
      this.set(x, bottom, { ch: '─', width: 1, style: st });
    }
    for (let y = r.y + 1; y < bottom; y++) {
      this.set(r.x, y, { ch: '│', width: 1, style: st });
      this.set(right, y, { ch: '│', width: 1, style: st });
    }
    if (title && r.w > 4) {
      const clip = { x: r.x + 2, y: r.y, w: r.w - 4, h: 1 };
      this.text(r.x + 2, r.y, ` ${title.text} `, title.style, clip);
    }
  }
}

/** The inside of a box drawn at `r`. */
export function inner(r: Rect, pad = 0): Rect {
  return {
    x: r.x + 1 + pad,
    y: r.y + 1,
    w: Math.max(0, r.w - 2 - 2 * pad),
    h: Math.max(0, r.h - 2),
  };
}

function colorCode(c: Color, fg: boolean): string {
  if (c === null) return fg ? '39' : '49';
  if (typeof c === 'number') return `${fg ? 38 : 48};5;${c}`;
  const n = parseInt(c.slice(1), 16);
  return `${fg ? 38 : 48};2;${(n >> 16) & 255};${(n >> 8) & 255};${n & 255}`;
}

export function sgr(s: Style): string {
  const parts = ['0'];
  if (s.bold) parts.push('1');
  if (s.dim) parts.push('2');
  if (s.italic) parts.push('3');
  if (s.underline) parts.push('4');
  if (s.inverse) parts.push('7');
  if (s.fg !== null) parts.push(colorCode(s.fg, true));
  if (s.bg !== null) parts.push(colorCode(s.bg, false));
  return `\x1b[${parts.join(';')}m`;
}

function sameStyle(a: Style, b: Style): boolean {
  return (
    a.fg === b.fg &&
    a.bg === b.bg &&
    a.bold === b.bold &&
    a.dim === b.dim &&
    a.italic === b.italic &&
    a.underline === b.underline &&
    a.inverse === b.inverse
  );
}

function sameCell(a: Cell, b: Cell): boolean {
  return a.ch === b.ch && a.width === b.width && sameStyle(a.style, b.style);
}

/**
 * Bytes that turn the terminal showing `prev` into `next`. `prev` null (first frame, resize)
 * redraws everything. Unchanged runs are skipped with a cursor move, so a busy agent pane costs
 * only its changed cells; the frame is wrapped in synchronized-update marks (DEC 2026) so
 * terminals that support it never show a half-drawn frame.
 */
export function diff(prev: Grid | null, next: Grid): string {
  const old = prev?.cols === next.cols && prev.rows === next.rows ? prev : null;
  const full = old === null;
  let out = '\x1b[?2026h\x1b[?25l';
  if (full) out += '\x1b[0m\x1b[H\x1b[2J';
  let cur: Style | null = null;
  let cx = -1;
  let cy = -1;
  for (let y = 0; y < next.rows; y++) {
    for (let x = 0; x < next.cols; x++) {
      const c = next.get(x, y);
      if (c.width === 0) continue;
      if (old !== null && sameCell(old.get(x, y), c)) {
        // A wide char next to a changed continuation must still be redrawn whole.
        if (!(c.width === 2 && !sameCell(old.get(x + 1, y), next.get(x + 1, y)))) continue;
      }
      if (cx !== x || cy !== y) out += `\x1b[${y + 1};${x + 1}H`;
      if (cur === null || !sameStyle(cur, c.style)) {
        out += sgr(c.style);
        cur = c.style;
      }
      out += c.ch;
      // The outer terminal may disagree on how wide a non-ASCII character is (emoji, East Asian
      // ambiguous blocks like █); placing the next cell explicitly keeps one disagreement from
      // shifting the rest of the row and leaving stale cells behind.
      cx = c.ch.length === 1 && c.ch.charCodeAt(0) < 0x7f ? x + c.width : -1;
      cy = y;
    }
  }
  out += '\x1b[0m';
  if (next.cursor) out += `\x1b[${next.cursor.y + 1};${next.cursor.x + 1}H\x1b[?25h`;
  return `${out}\x1b[?2026l`;
}

/** Plain text of the grid, one line per row, trailing spaces trimmed. For tests and snapshots. */
export function gridText(g: Grid): string {
  const lines: string[] = [];
  for (let y = 0; y < g.rows; y++) {
    let line = '';
    for (let x = 0; x < g.cols; x++) {
      const c = g.get(x, y);
      if (c.width !== 0) line += c.ch;
    }
    lines.push(line.replace(/\s+$/, ''));
  }
  return lines.join('\n');
}
