import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { tuiEntry } from '../src/local/tui.ts';

const dirs: string[] = [];
afterEach(() => {
  for (const d of dirs.splice(0)) rmSync(d, { recursive: true, force: true });
});

function workspace(): string {
  const root = mkdtempSync(join(tmpdir(), 'capi-tui-'));
  dirs.push(root);
  mkdirSync(join(root, 'packages', 'tui', 'dist'), { recursive: true });
  writeFileSync(join(root, 'packages', 'tui', 'dist', 'capi-tui.mjs'), '');
  return root;
}

describe('tuiEntry', () => {
  test('finds the workspace bundle from the cli bundle and from the cli source', () => {
    const root = workspace();
    const bundle = join(root, 'packages', 'tui', 'dist', 'capi-tui.mjs');
    expect(tuiEntry({}, join(root, 'packages', 'cli', 'dist'))).toBe(bundle);
    expect(tuiEntry({}, join(root, 'packages', 'cli', 'src', 'local'))).toBe(bundle);
  });

  test('next to capi.mjs wins; the override wins over all; nothing found is null', () => {
    const root = workspace();
    writeFileSync(join(root, 'capi-tui.mjs'), '');
    expect(tuiEntry({}, root)).toBe(join(root, 'capi-tui.mjs'));
    expect(tuiEntry({ CAPTAIN_TUI_ENTRY: '/x.mjs' }, root)).toBe('/x.mjs');
    expect(tuiEntry({}, join(root, 'nowhere', 'a', 'b'))).toBeNull();
  });
});
