import xtermBundle from '@xterm/xterm/lib/xterm.mjs?raw';
import { describe, expect, test } from 'vitest';
import { rewriteXtermAddStyle } from '../dev/xtermStyleAttr.ts';

describe('xterm style attribute rewrite', () => {
  test('the installed xterm bundle has exactly the method the build rewrites, and loses its setAttribute', () => {
    const out = rewriteXtermAddStyle(xtermBundle);
    expect(out).not.toBe(xtermBundle);
    expect(out).not.toContain('.setAttribute("style"');
    expect(out).toMatch(/_addStyle\((\w+),(\w+)\)\{\1\.style\.cssText\+=`\$\{\2\};`\}/);
  });
});
