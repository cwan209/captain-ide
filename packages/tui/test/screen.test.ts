import { describe, expect, test } from 'vitest';
import headless from '@xterm/headless';
import { diff, Grid, gridText, inner, PLAIN, sgr, style } from '../src/screen.ts';
import { fit, textWidth, truncate, UNICODE_PROVIDER } from '../src/width.ts';

describe('width', () => {
  test('ASCII 1, CJK 2, emoji 2, combining marks 0, text-presentation symbols 1', () => {
    expect(textWidth('abc')).toBe(3);
    expect(textWidth('修登录重试')).toBe(10);
    expect(textWidth('🔄')).toBe(2);
    expect(textWidth('🙋')).toBe(2);
    expect(textWidth('✅')).toBe(2);
    expect(textWidth('👨‍👩‍👧')).toBe(2);
    expect(textWidth('🇦🇺')).toBe(2);
    expect(textWidth('é')).toBe(1);
    expect(textWidth('✔')).toBe(1);
    expect(textWidth('─│╭')).toBe(3);
    expect(textWidth('等你 (2)')).toBe(8);
  });

  test('truncate never splits a wide grapheme and marks the cut', () => {
    expect(truncate('修登录重试', 5)).toBe('修登…');
    expect(textWidth(truncate('修登录重试', 6))).toBeLessThanOrEqual(6);
    expect(truncate('short', 10)).toBe('short');
    expect(fit('ab', 4)).toBe('ab  ');
    expect(textWidth(fit('修登录重试', 7))).toBe(7);
  });
});

describe('grid', () => {
  test('wide characters take two cells and are clipped at the pane edge', () => {
    const g = new Grid(10, 2);
    g.text(0, 0, '修a登');
    expect(gridText(g).split('\n')[0]).toBe('修a登');
    expect(g.get(1, 0).width).toBe(0);
    g.text(0, 1, 'ab修', PLAIN, { x: 0, y: 1, w: 3, h: 1 });
    expect(gridText(g).split('\n')[1]).toBe('ab');
    expect(g.get(3, 1).ch).toBe(' ');
  });

  test('overwriting half a wide character blanks the other half', () => {
    const g = new Grid(4, 1);
    g.text(0, 0, '修');
    g.text(1, 0, 'x');
    expect(gridText(g)).toBe(' x');
  });

  test('box draws a rounded border with a title on the top edge', () => {
    const g = new Grid(12, 3);
    g.box({ x: 0, y: 0, w: 12, h: 3 }, PLAIN, { text: '主任务', style: PLAIN });
    expect(gridText(g)).toBe('╭─ 主任务 ─╮\n│          │\n╰──────────╯');
    expect(inner({ x: 0, y: 0, w: 12, h: 3 }, 1)).toEqual({ x: 2, y: 1, w: 8, h: 1 });
  });
});

describe('diff', () => {
  test('first frame clears and draws; next frame sends only changed cells', () => {
    const a = new Grid(6, 2);
    a.text(0, 0, 'hello');
    const first = diff(null, a);
    expect(first).toContain('\x1b[2J');
    expect(first).toContain('hello');

    const b = new Grid(6, 2);
    b.text(0, 0, 'help!');
    const next = diff(a, b);
    expect(next).not.toContain('\x1b[2J');
    expect(next).toContain('\x1b[1;4H\x1b[0mp!');
    expect(next).not.toContain('hel');
    expect(next.startsWith('\x1b[?2026h')).toBe(true);
  });

  test('styles become SGR, truecolor and palette', () => {
    expect(sgr(style({ fg: '#E8A33D', bold: true }))).toBe('\x1b[0;1;38;2;232;163;61m');
    expect(sgr(style({ bg: 236 }))).toBe('\x1b[0;48;5;236m');
  });

  test('cursor is placed and shown only when a view asks for it', () => {
    const g = new Grid(4, 2);
    expect(diff(null, g)).not.toContain('\x1b[?25h');
    g.cursor = { x: 2, y: 1 };
    expect(diff(null, g)).toContain('\x1b[2;3H\x1b[?25h');
  });
});

describe('diff against a real terminal emulator', () => {
  // Draw random frames one after another, apply only the diffs to a headless xterm with the same
  // width rules, and require the emulator's screen to equal the last grid: no stale cells left over.
  test('a sequence of random frames leaves no residue', async () => {
    const cols = 24;
    const rows = 4;
    const term = new headless.Terminal({ cols, rows, allowProposedApi: true });
    term.unicode.register(UNICODE_PROVIDER);
    term.unicode.activeVersion = UNICODE_PROVIDER.version;
    const pieces = ['0/0', '0/2', '修', '登录', '🔄', '🙋', '✅', '█', '░', 'ab', ' ', '─', 'x'];
    let seed = 7;
    const rand = (n: number): number => {
      seed = (seed * 1103515245 + 12345) % 2147483648;
      return seed % n;
    };
    let prev: Grid | null = null;
    for (let frame = 0; frame < 200; frame++) {
      const g = new Grid(cols, rows);
      for (let k = 0; k < 6; k++) {
        let s = '';
        for (let j = rand(6); j >= 0; j--) s += pieces[rand(pieces.length)] ?? '';
        g.text(rand(cols), rand(rows), s, rand(2) === 0 ? PLAIN : style({ bold: true }));
      }
      await new Promise<void>((resolve) => {
        term.write(diff(prev, g), resolve);
      });
      prev = g;
      const shown: string[] = [];
      for (let y = 0; y < rows; y++)
        shown.push(
          (term.buffer.active.getLine(y)?.translateToString(true) ?? '').replace(/\s+$/, ''),
        );
      expect(shown.join('\n'), `frame ${String(frame)}`).toBe(gridText(g));
    }
  });
});

test('after a non-ASCII cell the next cell is placed explicitly', () => {
  const g = new Grid(6, 1);
  g.text(0, 0, '█ab');
  expect(diff(null, g)).toContain('█\x1b[1;2Hab');
});
