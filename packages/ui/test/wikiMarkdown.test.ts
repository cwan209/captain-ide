import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, test } from 'vitest';
import { withoutTitle } from '../src/features/wiki/WikiPage.tsx';
import { Markdown } from '../src/shared/ui/Markdown.tsx';

const html = (source: string) => renderToStaticMarkup(createElement(Markdown, { source }));

describe('wiki pages as Markdown', () => {
  test('a GFM pipe table becomes a table', () => {
    const out = html('| 查询 | 字数 |\n|---|---:|\n| 中文 | 2 |\n| **分词** | 2 |\n\nafter');
    expect(out).toContain('<thead><tr><th>查询</th><th>字数</th></tr></thead>');
    expect(out).toContain('<tr><td><strong>分词</strong></td><td>2</td></tr>');
    expect(out).toContain('<p>after</p>');
    expect(out).not.toContain('|');
  });

  test('a lone pipe line without a separator stays text', () => {
    expect(html('| not a table |')).toBe('<div class="markdown"><p>| not a table |</p></div>');
  });

  test('a body that repeats the title as its first heading drops it', () => {
    expect(withoutTitle('# 调研\n\n正文', '调研')).toBe('\n正文');
    expect(withoutTitle('# 别的\n正文', '调研')).toBe('# 别的\n正文');
    expect(withoutTitle('# 调研', '调研')).toBe('');
  });
});
