import { describe, expect, test } from 'vitest';
import { type InputEvent, KeyParser } from '../src/keys.ts';

const names = (evs: InputEvent[]): string[] =>
  evs.map((e) =>
    e.type === 'paste'
      ? `paste:${e.text}`
      : e.type === 'mouse'
        ? `mouse:${e.mouse.kind}:${e.mouse.button}@${String(e.mouse.x)},${String(e.mouse.y)}`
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

  test('SGR 1006 mouse: press, release, right, wheel, drag, modifiers', () => {
    const p = new KeyParser();
    expect(
      names(
        p.push('\x1b[<0;10;5M\x1b[<0;10;5m\x1b[<2;1;1M\x1b[<64;3;4M\x1b[<65;3;4M\x1b[<32;7;7M'),
      ),
    ).toEqual([
      'mouse:down:left@9,4',
      'mouse:up:left@9,4',
      'mouse:down:right@0,0',
      'mouse:wheel:up@2,3',
      'mouse:wheel:down@2,3',
      'mouse:drag:left@6,6',
    ]);
    const [ev] = p.push('\x1b[<20;1;1M');
    expect(ev?.type === 'mouse' && ev.mouse.shift && ev.mouse.ctrl && !ev.mouse.alt).toBe(true);
    // A mouse report split across reads still parses as one event, not keys.
    expect(names(p.push('\x1b[<0;1'))).toEqual([]);
    expect(names(p.push('2;3M'))).toEqual(['mouse:down:left@11,2']);
  });

  test('Enter vs newline keys: Ctrl+J, Alt+Enter, CSI u Shift+Enter', () => {
    const p = new KeyParser();
    expect(names(p.push('\r\n\x1b\r\x1b[13;2u\x1b[13u'))).toEqual([
      'enter',
      'C-j',
      'M-enter',
      'S-enter',
      'enter',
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
