/**
 * Display width of text in a terminal cell grid. Grapheme clusters, not code points: a flag or a
 * family emoji is one cell pair, a combining accent adds nothing. The tables follow what iTerm2,
 * Terminal.app and xterm.js do for CJK and emoji presentation (East Asian Wide/Fullwidth = 2).
 */
const segmenter = new Intl.Segmenter(undefined, { granularity: 'grapheme' });

const EMOJI_PRESENTATION = /\p{Emoji_Presentation}/u;
const ZERO = /^[\p{Mn}\p{Me}\p{Cf}]+$/u;

/** East Asian Wide and Fullwidth ranges (Unicode 15), coarse but enough for CJK text and symbols. */
const WIDE: readonly (readonly [number, number])[] = [
  [0x1100, 0x115f],
  [0x2e80, 0x303e],
  [0x3041, 0x33ff],
  [0x3400, 0x4dbf],
  [0x4e00, 0x9fff],
  [0xa000, 0xa4cf],
  [0xa960, 0xa97f],
  [0xac00, 0xd7a3],
  [0xf900, 0xfaff],
  [0xfe10, 0xfe19],
  [0xfe30, 0xfe6f],
  [0xff00, 0xff60],
  [0xffe0, 0xffe6],
  [0x1f300, 0x1f64f],
  [0x1f900, 0x1f9ff],
  [0x20000, 0x2fffd],
  [0x30000, 0x3fffd],
];

function isWide(cp: number): boolean {
  for (const [lo, hi] of WIDE) {
    if (cp < lo) return false;
    if (cp <= hi) return true;
  }
  return false;
}

/** Width of one code point on its own, the way a modern terminal (Unicode 9+ widths) draws it. */
export function codepointWidth(cp: number): 0 | 1 | 2 {
  if (cp < 0x20 || (cp >= 0x7f && cp < 0xa0)) return 0;
  if (cp < 0x300) return 1;
  const ch = String.fromCodePoint(cp);
  if (ZERO.test(ch) || cp === 0x200d || (cp >= 0xfe00 && cp <= 0xfe0f)) return 0;
  if (isWide(cp) || EMOJI_PRESENTATION.test(ch)) return 2;
  return 1;
}

/**
 * A Unicode provider for @xterm/headless so a run's screen is measured exactly like our grid:
 * without it xterm uses Unicode 6 widths, where most emoji are one cell and the pane's right border
 * drifts in iTerm2. VS16 widens the character before it, as emoji presentation does.
 */
export const UNICODE_PROVIDER = {
  version: 'captain',
  wcwidth: codepointWidth,
  charProperties(cp: number, preceding: number): number {
    let width: number = codepointWidth(cp);
    let join = width === 0 && preceding !== 0;
    if (join) {
      const prev = (preceding >> 1) & 3;
      if (prev === 0) join = false;
      else width = cp === 0xfe0f || cp === 0x20e3 ? 2 : prev;
    }
    return ((width & 3) << 1) | (join ? 1 : 0);
  },
};

/** Width of one grapheme cluster: 0, 1 or 2. */
export function graphemeWidth(g: string): number {
  const cp = g.codePointAt(0) ?? 0;
  if (cp < 0x20 || (cp >= 0x7f && cp < 0xa0)) return 0;
  if (cp < 0x300) return 1;
  if (ZERO.test(g)) return 0;
  // Emoji presentation: an explicit VS16, a ZWJ sequence, a keycap or a pictograph that is wide by
  // default. Text-presentation pictographs (e.g. ✔ U+2714 without VS16) stay narrow.
  if (g.includes('\uFE0F') || g.includes('\u200D') || g.includes('\u20E3')) return 2;
  if (cp >= 0x1f1e6 && cp <= 0x1f1ff) return 2;
  if (isWide(cp)) return 2;
  if (EMOJI_PRESENTATION.test(g)) return 2;
  return 1;
}

export function graphemes(text: string): string[] {
  return Array.from(segmenter.segment(text), (s) => s.segment);
}

export function textWidth(text: string): number {
  let w = 0;
  for (const g of graphemes(text)) w += graphemeWidth(g);
  return w;
}

/** Cut to at most `max` cells; adds `…` when something was dropped and there is room for it. */
export function truncate(text: string, max: number): string {
  if (max <= 0) return '';
  if (textWidth(text) <= max) return text;
  let out = '';
  let w = 0;
  for (const g of graphemes(text)) {
    const gw = graphemeWidth(g);
    if (w + gw > max - 1) break;
    out += g;
    w += gw;
  }
  return `${out}…`;
}

/** Pad with spaces to exactly `width` cells (truncating first if needed). */
export function fit(text: string, width: number): string {
  const t = truncate(text, width);
  return t + ' '.repeat(Math.max(0, width - textWidth(t)));
}

/**
 * Wrap to lines of at most `width` cells. Breaks at spaces when it can and anywhere otherwise
 * (CJK text has no spaces). Existing newlines are kept.
 */
export function wrap(text: string, width: number): string[] {
  if (width <= 0) return [];
  const out: string[] = [];
  for (const para of text.split('\n')) {
    let line = '';
    let w = 0;
    let lastSpace = -1;
    for (const g of graphemes(para)) {
      const gw = graphemeWidth(g);
      if (w + gw > width) {
        if (lastSpace > 0) {
          out.push(line.slice(0, lastSpace).trimEnd());
          line = line.slice(lastSpace + 1);
          w = textWidth(line);
        } else {
          out.push(line);
          line = '';
          w = 0;
        }
        lastSpace = -1;
      }
      if (g === ' ') lastSpace = line.length;
      line += g;
      w += gw;
    }
    out.push(line);
  }
  return out;
}
