/**
 * Terminal input → key events. Keeps the raw bytes of each key, because in a terminal pane every
 * key but the prefix goes to the agent unchanged (Esc, arrows, pasted text, slash commands).
 */
export interface Key {
  /** `a`, `修`, `enter`, `escape`, `up`, `tab`, `backspace`, `pageup`… For text, the text. */
  name: string;
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
  /** The bytes as typed. */
  raw: string;
}

/** A mouse report (SGR 1006), 0-based cell coordinates. */
export interface Mouse {
  kind: 'down' | 'up' | 'drag' | 'wheel';
  /** left / middle / right; for wheel, up or down. */
  button: 'left' | 'middle' | 'right' | 'up' | 'down';
  x: number;
  y: number;
  shift: boolean;
  alt: boolean;
  ctrl: boolean;
}

export type InputEvent =
  | { type: 'key'; key: Key }
  | { type: 'paste'; text: string; raw: string }
  | { type: 'mouse'; mouse: Mouse; raw: string };

/** `CSI < b ; x ; y M|m` (xterm SGR mouse). */
function sgrMouse(params: string, final: string, raw: string): InputEvent | null {
  const [b, x, y] = params.slice(1).split(';').map(Number);
  if (b === undefined || x === undefined || y === undefined) return null;
  if (![b, x, y].every(Number.isInteger)) return null;
  const base = b & 0b11;
  const wheel = (b & 64) !== 0;
  const drag = (b & 32) !== 0;
  const buttons = ['left', 'middle', 'right'] as const;
  const mouse: Mouse = {
    kind: wheel ? 'wheel' : final === 'm' ? 'up' : drag ? 'drag' : 'down',
    button: wheel ? (base === 0 ? 'up' : 'down') : (buttons[base] ?? 'left'),
    x: x - 1,
    y: y - 1,
    shift: (b & 4) !== 0,
    alt: (b & 8) !== 0,
    ctrl: (b & 16) !== 0,
  };
  return { type: 'mouse', mouse, raw };
}

const CSI_FINAL: Record<string, string> = {
  A: 'up',
  B: 'down',
  C: 'right',
  D: 'left',
  H: 'home',
  F: 'end',
  Z: 'tab',
};

const TILDE: Record<string, string> = {
  '1': 'home',
  '2': 'insert',
  '3': 'delete',
  '4': 'end',
  '5': 'pageup',
  '6': 'pagedown',
  '7': 'home',
  '8': 'end',
};

function key(
  name: string,
  raw: string,
  mods: Partial<Pick<Key, 'ctrl' | 'alt' | 'shift'>> = {},
): InputEvent {
  return { type: 'key', key: { name, raw, ctrl: false, alt: false, shift: false, ...mods } };
}

/** xterm modifier parameter: 1 + (shift 1 | alt 2 | ctrl 4). */
function mods(param: string | undefined): Partial<Pick<Key, 'ctrl' | 'alt' | 'shift'>> {
  const m = Number(param ?? '1') - 1;
  return { shift: (m & 1) !== 0, alt: (m & 2) !== 0, ctrl: (m & 4) !== 0 };
}

const PASTE_START = '\x1b[200~';
const PASTE_END = '\x1b[201~';

/**
 * Stateful parser: a chunk may end mid-sequence. A lone ESC is ambiguous (Escape key or the start
 * of a sequence); `flush()` after a short quiet period turns a pending ESC into the Escape key.
 */
export class KeyParser {
  private buf = '';

  push(chunk: string): InputEvent[] {
    this.buf += chunk;
    const out: InputEvent[] = [];
    while (this.buf.length > 0) {
      const ev = this.next();
      if (ev === null) break;
      out.push(ev);
    }
    return out;
  }

  /** True when bytes are held back waiting for the rest of a sequence. */
  get pending(): boolean {
    return this.buf.length > 0;
  }

  flush(): InputEvent[] {
    if (this.buf === '\x1b') {
      this.buf = '';
      return [key('escape', '\x1b')];
    }
    if (this.buf.length === 0) return [];
    // An unfinished sequence that never completed: hand it on as text rather than lose it.
    const raw = this.buf;
    this.buf = '';
    return [key(raw, raw)];
  }

  private take(n: number): string {
    const s = this.buf.slice(0, n);
    this.buf = this.buf.slice(n);
    return s;
  }

  private next(): InputEvent | null {
    const b = this.buf;
    if (b.startsWith(PASTE_START)) {
      const end = b.indexOf(PASTE_END);
      if (end === -1) return null;
      const raw = this.take(end + PASTE_END.length);
      return { type: 'paste', text: raw.slice(PASTE_START.length, -PASTE_END.length), raw };
    }
    const c = b.charCodeAt(0);
    if (c === 0x1b) {
      if (b.length === 1) return null;
      if (b[1] === '[') return this.csi();
      if (b[1] === 'O') {
        if (b.length < 3) return null;
        const raw = this.take(3);
        const name = CSI_FINAL[raw[2] ?? ''] ?? (raw[2] === 'P' ? 'f1' : raw);
        return key(name, raw);
      }
      if (b[1] === '\x1b') return key('escape', this.take(1));
      // Alt+key: ESC then the key.
      const rest = this.single(1);
      if (rest === null) return null;
      const raw = this.take(1 + rest.length);
      const inner = parseSingle(rest);
      return { type: 'key', key: { ...inner, alt: true, raw } };
    }
    const one = this.single(0);
    if (one === null) return null;
    this.take(one.length);
    return { type: 'key', key: parseSingle(one) };
  }

  /** One code point (surrogate pairs kept together) starting at `at`. */
  private single(at: number): string | null {
    const cp = this.buf.codePointAt(at);
    if (cp === undefined) return null;
    return String.fromCodePoint(cp);
  }

  private csi(): InputEvent | null {
    // ESC [ params final; final byte is 0x40–0x7e.
    // eslint-disable-next-line no-control-regex -- matching ESC is the point of a key parser
    const m = /^\x1b\[([0-9;<]*)([\x40-\x7e])/.exec(this.buf);
    if (m === null) {
      // Incomplete, unless it is clearly garbage (too long): then pass it through as text.
      if (this.buf.length > 32) return key(this.take(this.buf.length), this.buf);
      return null;
    }
    const raw = this.take(m[0].length);
    const final = m[2] ?? '';
    if ((m[1] ?? '').startsWith('<') && (final === 'M' || final === 'm'))
      return sgrMouse(m[1] ?? '', final, raw) ?? key(raw, raw);
    const params = (m[1] ?? '').split(';');
    if (final === '~') return key(TILDE[params[0] ?? ''] ?? raw, raw, mods(params[1]));
    if (final === 'Z') return key('tab', raw, { shift: true });
    // CSI u (kitty / fixterms): only Enter matters here, so Shift+Enter can mean newline.
    if (final === 'u' && params[0] === '13') return key('enter', raw, mods(params[1]));
    const name = CSI_FINAL[final];
    if (name !== undefined) return key(name, raw, mods(params[1]));
    return key(raw, raw);
  }
}

function parseSingle(ch: string): Key {
  const c = ch.charCodeAt(0);
  const k = (name: string, extra: Partial<Key> = {}): Key => ({
    name,
    raw: ch,
    ctrl: false,
    alt: false,
    shift: false,
    ...extra,
  });
  if (ch === '\r') return k('enter');
  // Ctrl+J: a newline in text boxes; Enter sends (raw mode keeps \r and \n apart).
  if (ch === '\n') return k('j', { ctrl: true });
  if (ch === '\t') return k('tab');
  if (c === 0x7f || c === 0x08) return k('backspace');
  if (c === 0x00) return k('space', { ctrl: true });
  if (c < 0x20) {
    // Ctrl+letter is 1–26; Ctrl+] is 0x1d, Ctrl+\ 0x1c, Ctrl+_ 0x1f.
    const letter = String.fromCharCode(c + 0x60);
    return k(letter, { ctrl: true });
  }
  if (ch === ' ') return k('space');
  if (ch.length === 1 && ch >= 'A' && ch <= 'Z') return k(ch, { shift: true });
  return k(ch);
}
