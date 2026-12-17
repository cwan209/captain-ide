import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, test } from 'vitest';
import { BubbleText } from '../src/features/captain-dock/Bubble.tsx';

const html = (who: 'you' | 'captain', text: string) =>
  renderToStaticMarkup(createElement(BubbleText, { who, text, said: false }));

describe("the dock renders Captain's Markdown, never the person's", () => {
  test('Captain: bold, code, lists and fences become elements, not asterisks', () => {
    const out = html(
      'captain',
      'Done: side panel is **blocked** until `adapters` lands.\n\n- one\n- two\n\n```\ncapi task tree\n```',
    );
    expect(out).toContain('<strong>blocked</strong>');
    expect(out).toContain('<code>adapters</code>');
    expect(out).toContain('<ul><li>one</li><li>two</li></ul>');
    expect(out).toContain('<pre>capi task tree</pre>');
    expect(out).not.toContain('**');
    expect(out).not.toContain('`');
  });

  test('the person: their text is shown exactly as typed', () => {
    const out = html('you', 'make it **bold** and `x`');
    expect(out).toBe('<div class="dock-bubble you">make it **bold** and `x`</div>');
  });

  test('raw HTML and script links in Captain text stay inert text', () => {
    const out = html(
      'captain',
      '<img src=x onerror=alert(1)> **<b>hi</b>** [click](javascript:alert(1)) [ok](https://example.com)',
    );
    expect(out).not.toMatch(/<img|<b>|<script|href="javascript/);
    expect(out).toContain('&lt;img src=x onerror=alert(1)&gt;');
    expect(out).toContain('<strong>&lt;b&gt;hi&lt;/b&gt;</strong>');
    expect(out).toContain('href="https://example.com"');
  });
});
