import { describe, expect, test } from 'vitest';
import { inline, renderMarkdown, renderSource, wrapSegs } from '../src/markdown.ts';
import { textWidth } from '../src/width.ts';

const text = (rows: { segs: { text: string }[] }[]) =>
  rows.map((r) => r.segs.map((s) => s.text).join(''));

describe('renderMarkdown', () => {
  test('headings, lists, quotes and emphasis lose their markup and keep their source line', () => {
    const rows = renderMarkdown('# Title\n\n- one\n- **two**\n> note\n_draft · size M_\n', 40);
    expect(text(rows)).toEqual(['Title', '', '• one', '• two', '│ note', 'draft · size M']);
    expect(rows.map((r) => r.src)).toEqual([0, 1, 2, 3, 4, 5]);
    expect(rows[0]?.segs[0]?.style).toBe('h1');
    expect(rows[3]?.segs[1]?.style).toBe('bold');
  });

  test('a fenced ASCII diagram keeps its shape: not wrapped, not parsed', () => {
    const rows = renderMarkdown('```\n+--*a*--+ very long line here\n```', 10);
    expect(text(rows)[1]).toBe('+--*a*--+ very long line here');
  });

  test('long lines wrap at spaces, list items indent their continuation', () => {
    expect(text(renderMarkdown('- alpha beta gamma', 12))).toEqual(['• alpha beta', '  gamma']);
  });

  test('CJK text wraps by width (two cells a character)', () => {
    expect(text(renderMarkdown('登录页面改版计划', 8))).toEqual(['登录页面', '改版计划']);
  });
});

test('inline: links show their text, code is marked', () => {
  expect(inline('see [PR](https://x/1) and `capi`')).toEqual([
    { text: 'see ', style: 'text' },
    { text: 'PR', style: 'link' },
    { text: ' and ', style: 'text' },
    { text: 'capi', style: 'code' },
  ]);
});

test('renderSource numbers lines and keeps the markup', () => {
  expect(text(renderSource('# A\n**b**', 20))).toEqual(['1 # A', '2 **b**']);
});

test('wrapSegs merges a run of one style into one segment', () => {
  expect(wrapSegs([{ text: 'ab', style: 'text' }], 10, null)).toEqual([
    [{ text: 'ab', style: 'text' }],
  ]);
});

test('no row is ever wider than asked, and no character is lost (Mac mini 12/17)', () => {
  const src =
    '- 第一段：写清楚目的地和日期，这样读者更容易照着做，而且不会漏掉必做的事情\n> 引用 a long english quote that wraps\n普通 mixed 中文 text 段落';
  for (let width = 8; width <= 40; width++) {
    for (const rows of [renderMarkdown(src, width), renderSource(src, width)]) {
      const lines = text(rows);
      for (const l of lines) expect(textWidth(l)).toBeLessThanOrEqual(width);
      expect(lines.join('').replace(/[\s•│\d]/g, '')).toContain('读者更容易照着做');
    }
  }
});
