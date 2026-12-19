import type { Plugin } from 'vite';

/**
 * xterm's DOM renderer paints 24-bit colours (Claude Code's whole palette) by writing a `style`
 * attribute on each cell span. Under our CSP (no 'unsafe-inline') the browser refuses every such
 * write, logs a violation per span, and the colours are lost. Setting the same declarations through
 * CSSOM (`el.style.cssText`) is not inline markup, so the policy allows it. Rather than loosen the
 * CSP or vendor a 500 KB patch of the minified bundle, the build rewrites that one method.
 * The build fails if xterm changes it, so an upgrade cannot silently bring the violations back.
 */
const ADD_STYLE =
  /_addStyle\((\w+),(\w+)\)\{\1\.setAttribute\("style",`\$\{\1\.getAttribute\("style"\)\|\|""\}\$\{\2\};`\)\}/g;

export function rewriteXtermAddStyle(code: string): string {
  return code.replace(ADD_STYLE, (_m, el: string, style: string) => {
    return `_addStyle(${el},${style}){${el}.style.cssText+=\`\${${style}};\`}`;
  });
}

export function xtermStyleAttr(): Plugin {
  return {
    name: 'captain-xterm-style-attr',
    apply: 'build',
    transform(code, id) {
      if (!/[\\/]@xterm[\\/]xterm[\\/]lib[\\/]xterm\.m?js$/.test(id)) return null;
      const out = rewriteXtermAddStyle(code);
      if (out === code) {
        this.error(`xterm's DOM renderer no longer has the _addStyle this build rewrites (${id})`);
      }
      return { code: out, map: null };
    },
  };
}
