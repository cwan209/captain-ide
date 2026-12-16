import headless from '@xterm/headless';
import type { TerminalClient, TerminalClientOptions } from '@captain/cli';
import { type Color, type Grid, type Rect, type Style } from './screen.ts';
import { UNICODE_PROVIDER } from './width.ts';

const { Terminal } = headless;
type XTerm = InstanceType<typeof Terminal>;

export type OpenTerminal = (opts: TerminalClientOptions) => TerminalClient;

/**
 * A run's real terminal inside a pane: the daemon's pty bytes go into a headless xterm sized to the
 * pane, and the pane draws that xterm's screen cell by cell. Keys go back unchanged, except arrows
 * and paste, which follow the modes the agent turned on (application cursor keys, bracketed paste),
 * because the outer terminal's modes belong to the TUI, not to the agent.
 */
export class TermPane {
  readonly runId: string;
  private readonly term: XTerm;
  private readonly client: TerminalClient;
  private cols: number;
  private rows: number;
  ended: string | null = null;
  error: string | null = null;
  private readonly onChange: () => void;

  constructor(
    runId: string,
    size: { cols: number; rows: number },
    base: Omit<
      TerminalClientOptions,
      'runId' | 'cols' | 'rows' | 'onSnapshot' | 'onOutput' | 'onEnded' | 'onError'
    >,
    open: OpenTerminal,
    onChange: () => void,
  ) {
    this.runId = runId;
    this.cols = Math.max(2, size.cols);
    this.rows = Math.max(2, size.rows);
    this.onChange = onChange;
    this.term = new Terminal({
      cols: this.cols,
      rows: this.rows,
      scrollback: 1000,
      allowProposedApi: true,
    });
    this.term.unicode.register(UNICODE_PROVIDER);
    this.term.unicode.activeVersion = UNICODE_PROVIDER.version;
    this.client = open({
      ...base,
      runId,
      cols: this.cols,
      rows: this.rows,
      onSnapshot: (ansi, snap) => {
        // The snapshot is drawn at the daemon's size; our attach size then applies to the pty.
        this.term.reset();
        this.term.resize(Math.max(2, snap.cols), Math.max(2, snap.rows));
        this.term.write(ansi, () => {
          this.term.resize(this.cols, this.rows);
          this.onChange();
        });
      },
      onOutput: (bytes) => {
        this.term.write(bytes, () => {
          this.onChange();
        });
      },
      onEnded: ({ state, exitCode }) => {
        this.ended = `${state}${exitCode === null ? '' : ` · exit ${exitCode}`}`;
        this.onChange();
      },
      onError: (message) => {
        this.error = message;
        this.onChange();
      },
    });
  }

  resize(cols: number, rows: number): void {
    cols = Math.max(2, cols);
    rows = Math.max(2, rows);
    if (cols === this.cols && rows === this.rows) return;
    this.cols = cols;
    this.rows = rows;
    this.term.resize(cols, rows);
    this.client.resize(cols, rows);
  }

  /** Look back through the scrollback (wheel, ^b [); negative is up. Output keeps arriving. */
  scroll(lines: number): void {
    this.term.scrollLines(lines);
    this.onChange();
  }

  /** How many lines above the live screen the view is; 0 = following the output. */
  get back(): number {
    const b = this.term.buffer.active;
    return b.baseY - b.viewportY;
  }

  toBottom(): void {
    if (this.back === 0) return;
    this.term.scrollToBottom();
    this.onChange();
  }

  /** A key as typed in the outer terminal; arrows re-encoded for the agent's cursor-key mode. */
  key(raw: string): void {
    // Typing means you are back at the prompt: show it.
    this.toBottom();
    const app = this.term.modes.applicationCursorKeysMode;
    // eslint-disable-next-line no-control-regex -- an arrow key is ESC [ A..D
    const m = /^\x1b\[([ABCDHF])$/.exec(raw);
    if (app && m) {
      this.client.input(`\x1bO${m[1] ?? ''}`);
      return;
    }
    this.client.input(raw);
  }

  paste(text: string): void {
    this.client.input(this.term.modes.bracketedPasteMode ? `\x1b[200~${text}\x1b[201~` : text);
  }

  close(): void {
    this.client.close();
    this.term.dispose();
  }

  /** Draw the visible screen into `area` (top-left aligned) and return where its cursor is. */
  draw(g: Grid, area: Rect): { x: number; y: number } | null {
    const buf = this.term.buffer.active;
    const cell = buf.getNullCell();
    const h = Math.min(area.h, this.rows);
    const w = Math.min(area.w, this.cols);
    for (let y = 0; y < h; y++) {
      const line = buf.getLine(buf.viewportY + y);
      for (let x = 0; x < w; x++) {
        const c = line?.getCell(x, cell);
        if (!c) {
          g.set(area.x + x, area.y + y, { ch: ' ', width: 1, style: DEFAULT_STYLE });
          continue;
        }
        const width = c.getWidth();
        if (width === 0) continue;
        if (width === 2 && x + 1 >= w) {
          g.set(area.x + x, area.y + y, { ch: ' ', width: 1, style: styleOf(c) });
          continue;
        }
        const chars = c.getChars();
        const st = styleOf(c);
        g.set(area.x + x, area.y + y, {
          ch: chars === '' ? ' ' : chars,
          width: width === 2 ? 2 : 1,
          style: st,
        });
        if (width === 2) g.set(area.x + x + 1, area.y + y, { ch: '', width: 0, style: st });
      }
    }
    const cx = buf.cursorX;
    const cy = buf.cursorY;
    if (this.back === 0 && cx < w && cy < h) return { x: area.x + cx, y: area.y + cy };
    return null;
  }

  /** Plain text of the visible screen, for tests. */
  text(): string {
    const buf = this.term.buffer.active;
    const out: string[] = [];
    for (let y = 0; y < this.rows; y++)
      out.push(buf.getLine(buf.viewportY + y)?.translateToString(true) ?? '');
    return out.join('\n');
  }
}

const DEFAULT_STYLE: Style = {
  fg: null,
  bg: null,
  bold: false,
  dim: false,
  italic: false,
  underline: false,
  inverse: false,
};

interface XCell {
  isFgRGB(): boolean;
  isFgPalette(): boolean;
  isBgRGB(): boolean;
  isBgPalette(): boolean;
  getFgColor(): number;
  getBgColor(): number;
  isBold(): number;
  isDim(): number;
  isItalic(): number;
  isUnderline(): number;
  isInverse(): number;
}

function rgb(n: number): string {
  return `#${n.toString(16).padStart(6, '0')}`;
}

function styleOf(c: XCell): Style {
  const fg: Color = c.isFgRGB() ? rgb(c.getFgColor()) : c.isFgPalette() ? c.getFgColor() : null;
  const bg: Color = c.isBgRGB() ? rgb(c.getBgColor()) : c.isBgPalette() ? c.getBgColor() : null;
  return {
    fg,
    bg,
    bold: c.isBold() !== 0,
    dim: c.isDim() !== 0,
    italic: c.isItalic() !== 0,
    underline: c.isUnderline() !== 0,
    inverse: c.isInverse() !== 0,
  };
}
