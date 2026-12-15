import serializeAddon from '@xterm/addon-serialize';
import headless from '@xterm/headless';

const { Terminal } = headless;
const { SerializeAddon } = serializeAddon;

export const DEFAULT_SCROLLBACK = 5000;

export interface Snapshot {
  /** ANSI that redraws the screen and recent scrollback on a fresh terminal of the same size. */
  data: string;
  /** Output position (UTF-16 units of pty output) the snapshot includes; live output continues from here. */
  seq: number;
  cols: number;
  rows: number;
}

/**
 * The daemon's copy of a run's terminal (§7.4). A full-screen TUI redraws with cursor movement, so
 * replaying the log tail gives garbage; a client instead gets a serialized screen, then live output.
 *
 * write() parses asynchronously. `parsed` advances in the write callback, and output written but not
 * yet parsed is kept so attach() can send exactly what the snapshot lacks.
 */
export class Screen {
  private readonly term: InstanceType<typeof Terminal>;
  private readonly serializer: InstanceType<typeof SerializeAddon>;
  private received = 0;
  private parsed = 0;
  private readonly unparsed: { from: number; data: string }[] = [];
  private readonly scrollback: number;

  constructor(cols: number, rows: number, scrollback = DEFAULT_SCROLLBACK) {
    this.scrollback = scrollback;
    this.term = new Terminal({ cols, rows, scrollback, allowProposedApi: true });
    this.serializer = new SerializeAddon();
    this.term.loadAddon(this.serializer);
  }

  write(data: string): void {
    const from = this.received;
    this.received += data.length;
    this.unparsed.push({ from, data });
    this.term.write(data, () => {
      this.parsed = from + data.length;
      while (this.unparsed[0] !== undefined && this.unparsed[0].from < this.parsed)
        this.unparsed.shift();
    });
  }

  /** Snapshot plus the output it does not contain yet, taken in one synchronous step. */
  snapshot(): { snapshot: Snapshot; pending: string } {
    const data = this.serializer.serialize({ scrollback: this.scrollback });
    return {
      snapshot: { data, seq: this.parsed, cols: this.term.cols, rows: this.term.rows },
      pending: this.unparsed.map((u) => u.data).join(''),
    };
  }

  resize(cols: number, rows: number): void {
    this.term.resize(cols, rows);
  }

  get size(): { cols: number; rows: number } {
    return { cols: this.term.cols, rows: this.term.rows };
  }

  /** Visible rows as text, for adapters and `capi run screen`. Reflects parsed output only. */
  probe(): { lines: string[]; cursor: { row: number; col: number }; cols: number; rows: number } {
    const buf = this.term.buffer.active;
    const lines: string[] = [];
    for (let i = 0; i < this.term.rows; i++) {
      lines.push(buf.getLine(buf.viewportY + i)?.translateToString(true) ?? '');
    }
    return {
      lines,
      cursor: { row: buf.cursorY, col: buf.cursorX },
      cols: this.term.cols,
      rows: this.term.rows,
    };
  }

  /** Last `n` lines including scrollback, trailing blank lines trimmed. */
  text(n: number): string {
    const buf = this.term.buffer.active;
    const lines: string[] = [];
    for (let i = Math.max(0, buf.length - n); i < buf.length; i++) {
      lines.push(buf.getLine(i)?.translateToString(true) ?? '');
    }
    while (lines.length > 0 && lines.at(-1) === '') lines.pop();
    return lines.join('\n');
  }

  /** Resolves once everything written so far is parsed. */
  flush(): Promise<void> {
    return new Promise((resolve) => {
      this.term.write('', resolve);
    });
  }

  dispose(): void {
    this.term.dispose();
  }
}
