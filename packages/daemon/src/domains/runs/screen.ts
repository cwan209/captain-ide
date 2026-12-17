import serializeAddon from '@xterm/addon-serialize';
import headless from '@xterm/headless';

const { Terminal } = headless;
const { SerializeAddon } = serializeAddon;

export const DEFAULT_SCROLLBACK = 5000;

/** A serialized screen at an exact byte position of the run's log (§5.3), for replay seeking. */
export interface ScreenAtOffset {
  data: string;
  /** Log byte offset: the screen is the log's bytes up to here (from the screen's base) fed to a terminal. */
  offset: number;
  cols: number;
  rows: number;
}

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
  /**
   * The same positions in log bytes. `seq` counts UTF-16 units of the decoded output, the log holds
   * its UTF-8 encoding; parsing only ever completes whole write() chunks, so a byte count per chunk
   * keeps the two in step without mapping inside a chunk.
   */
  private receivedBytes: number;
  private parsedBytes: number;
  /** Whether the parser sits between escape sequences after all received / all parsed output. */
  private readonly vt = new VtTracker();
  private parsedGround = true;

  /** `baseBytes`: the log's size before this screen's first byte (a log appended to after a restart). */
  constructor(cols: number, rows: number, scrollback = DEFAULT_SCROLLBACK, baseBytes = 0) {
    this.scrollback = scrollback;
    this.receivedBytes = baseBytes;
    this.parsedBytes = baseBytes;
    this.term = new Terminal({ cols, rows, scrollback, allowProposedApi: true });
    this.serializer = new SerializeAddon();
    this.term.loadAddon(this.serializer);
  }

  write(data: string): void {
    const from = this.received;
    this.received += data.length;
    // What the log's write stream encodes for this string, lone surrogates (3 bytes each) included.
    const bytesTo = (this.receivedBytes += Buffer.byteLength(data, 'utf8'));
    const ground = this.vt.feed(data);
    this.unparsed.push({ from, data });
    this.term.write(data, () => {
      this.parsed = from + data.length;
      this.parsedBytes = bytesTo;
      this.parsedGround = ground;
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

  /**
   * The parsed screen and the log byte offset it stands for, or null while the parser is inside an
   * escape sequence: a serialized screen cannot carry a half-read sequence, so replay from there
   * would print the rest of it as text.
   */
  keyframe(): ScreenAtOffset | null {
    if (!this.parsedGround) return null;
    return {
      data: this.serializer.serialize({ scrollback: this.scrollback }),
      offset: this.parsedBytes,
      cols: this.term.cols,
      rows: this.term.rows,
    };
  }

  /** Log bytes the parser has consumed (base included). */
  get parsedOffset(): number {
    return this.parsedBytes;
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

type VtState = 'ground' | 'esc' | 'escInter' | 'csi' | 'str';

/**
 * Just enough of the VT500 parser's states (vt100.net/emu/dec_ansi_parser, as xterm.js implements
 * it) to know whether a chunk ended between sequences. Parameters and payloads are not kept.
 */
export class VtTracker {
  private state: VtState = 'ground';

  /** Feed decoded output; true when it ends in the ground state. */
  feed(data: string): boolean {
    let st = this.state;
    for (let i = 0; i < data.length; i++) {
      const c = data.charCodeAt(i);
      // Anywhere: CAN/SUB abort, ESC restarts, the 8-bit C1 introducers open their sequence.
      if (c === 0x18 || c === 0x1a || c === 0x9c) {
        st = 'ground';
        continue;
      }
      if (c === 0x1b) {
        st = 'esc';
        continue;
      }
      if (c === 0x9b) {
        st = 'csi';
        continue;
      }
      if (c === 0x90 || c === 0x98 || c === 0x9d || c === 0x9e || c === 0x9f) {
        st = 'str';
        continue;
      }
      switch (st) {
        case 'ground':
          break;
        case 'esc':
          if (c === 0x5b) st = 'csi';
          else if (c === 0x5d || c === 0x50 || c === 0x58 || c === 0x5e || c === 0x5f) st = 'str';
          else if (c >= 0x20 && c <= 0x2f) st = 'escInter';
          else if (c >= 0x30 && c <= 0x7e) st = 'ground';
          break;
        case 'escInter':
          if (c >= 0x30 && c <= 0x7e) st = 'ground';
          break;
        case 'csi':
          if (c >= 0x40 && c <= 0x7e) st = 'ground';
          break;
        case 'str':
          // OSC also ends on BEL; ESC \ (ST) goes through 'esc' above.
          if (c === 0x07) st = 'ground';
          break;
      }
    }
    this.state = st;
    return st === 'ground';
  }
}
