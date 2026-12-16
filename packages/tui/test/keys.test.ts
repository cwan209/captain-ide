import { describe, expect, test } from 'vitest';
import { type InputEvent, KeyParser } from '../src/keys.ts';

const names = (evs: InputEvent[]): string[] =>
  evs.map((e) =>
    e.type === 'paste'
      ? `paste:${e.text}`
      : `${e.key.ctrl ? 'C-' : ''}${e.key.alt ? 'M-' : ''}${e.key.shift ? 'S-' : ''}${e.key.name}`,
  );

describe('key parser', () => {
  test('letters, CJK, emoji, ctrl, enter, backspace', () => {
    const p = new KeyParser();
    expect(names(p.push('aJ修🔄\x02\r\x7f\t'))).toEqual([
      'a',
      'S-J',
      '修',
      '🔄',
      'C-b',
      'enter',
      'backspace',
      'tab',
    ]);
  });

  test('arrows, modified arrows, page keys, shift-tab, SS3', () => {
    const p = new KeyParser();
    expect(names(p.push('\x1b[A\x1b[1;5C\x1b[5~\x1b[Z\x1bOB'))).toEqual([
      'up',
      'C-right',
      'pageup',
      'S-tab',
      'down',
    ]);
  });

  test('a sequence split across chunks waits for the rest', () => {
    const p = new KeyParser();
    expect(p.push('\x1b[')).toEqual([]);
    expect(p.pending).toBe(true);
    expect(names(p.push('D'))).toEqual(['left']);
  });

  test('a lone ESC becomes Escape only on flush; alt+key is ESC then key', () => {
    const p = new KeyParser();
    expect(p.push('\x1b')).toEqual([]);
    expect(names(p.flush())).toEqual(['escape']);
    expect(names(p.push('\x1bx'))).toEqual(['M-x']);
  });

  test('bracketed paste arrives whole and keeps its raw bytes', () => {
    const p = new KeyParser();
    expect(p.push('\x1b[200~line 1\nline')).toEqual([]);
    const evs = p.push(' 2\x1b[201~');
    expect(names(evs)).toEqual(['paste:line 1\nline 2']);
    expect(evs[0]?.type === 'paste' && evs[0].raw.startsWith('\x1b[200~')).toBe(true);
  });

  test('raw bytes are kept for passthrough', () => {
    const p = new KeyParser();
    const evs = p.push('\x1b[1;5C');
    expect(evs[0]?.type === 'key' && evs[0].key.raw).toBe('\x1b[1;5C');
  });
});
