import type { Page } from '@playwright/test';
import type { PtyProcess } from '../blackbox/pty.ts';

type Term = PtyProcess['term'];

// xterm's default 16 colours, as Terminal.app's dark profile draws them closely enough to judge.
const ANSI16 = [
  '#000000',
  '#cd3131',
  '#0dbc79',
  '#e5e510',
  '#2472c8',
  '#bc3fbc',
  '#11a8cd',
  '#e5e5e5',
  '#666666',
  '#f14c4c',
  '#23d18b',
  '#f5f543',
  '#3b8eea',
  '#d670d6',
  '#29b8db',
  '#ffffff',
];
const FG = '#d4d4d4';
const BG = '#15181d';

function palette(n: number): string {
  if (n < 16) return ANSI16[n] ?? FG;
  if (n >= 232) {
    const v = 8 + (n - 232) * 10;
    return `rgb(${v},${v},${v})`;
  }
  const i = n - 16;
  const c = (k: number) => (k === 0 ? 0 : 55 + k * 40);
  return `rgb(${c(Math.floor(i / 36))},${c(Math.floor(i / 6) % 6)},${c(i % 6)})`;
}

const rgb = (v: number) => `rgb(${(v >> 16) & 255},${(v >> 8) & 255},${v & 255})`;

const esc = (s: string) =>
  s.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');

/**
 * The visible screen as HTML with its colours, so a step's screenshot shows the TUI the way a
 * terminal draws it. The pty and the screen are real; only the pixels are drawn here, because an
 * unattended nightly run can't screenshot a Terminal.app window without a person's grant.
 */
export function screenHtml(term: Term): string {
  const buf = term.buffer.active;
  const cell = buf.getNullCell();
  const rows: string[] = [];
  for (let y = 0; y < term.rows; y++) {
    const line = buf.getLine(buf.viewportY + y);
    let html = '';
    for (let x = 0; x < term.cols && line; x++) {
      const c = line.getCell(x, cell);
      if (!c || c.getWidth() === 0) continue;
      let fg = c.isFgDefault() ? FG : c.isFgRGB() ? rgb(c.getFgColor()) : palette(c.getFgColor());
      let bg = c.isBgDefault() ? BG : c.isBgRGB() ? rgb(c.getBgColor()) : palette(c.getBgColor());
      if (c.isInverse()) [fg, bg] = [bg, fg];
      const style = [
        `color:${fg}`,
        bg === BG ? '' : `background:${bg}`,
        c.isBold() ? 'font-weight:700' : '',
        c.isDim() ? 'opacity:.6' : '',
        c.isUnderline() ? 'text-decoration:underline' : '',
        // A wide character takes two cells; pin it so the rest of the row stays on the grid.
        c.getWidth() === 2
          ? 'display:inline-block;width:2ch;overflow:hidden;vertical-align:top'
          : '',
      ]
        .filter(Boolean)
        .join(';');
      html += `<span style="${style}">${esc(c.getChars() || ' ')}</span>`;
    }
    rows.push(`<div class="r">${html}</div>`);
  }
  return `<!DOCTYPE html><meta charset="utf-8"><style>
body{margin:0;background:${BG};padding:12px}
.r{font:14px/1.45 Menlo,"SF Mono","DejaVu Sans Mono",monospace;white-space:pre;height:1.45em}
</style>${rows.join('')}`;
}

/** Draw the terminal into the page the recorder screenshots; call before every screenshot. */
export async function showTerminal(page: Page, term: Term): Promise<void> {
  // Let xterm finish parsing what already arrived, so the picture matches the screen text.
  await new Promise<void>((r) => {
    term.write('', r);
  });
  await page.setContent(screenHtml(term));
}
