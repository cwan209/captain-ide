import type { TerminalClientOptions } from '@captain/cli';
import { describe, expect, test } from 'vitest';
import { Grid, gridText } from '../src/screen.ts';
import { TermPane } from '../src/termpane.ts';

const enc = new TextEncoder();
const flush = () => new Promise((r) => setTimeout(r, 20));

function fake() {
  let opts: TerminalClientOptions | null = null;
  const sent: string[] = [];
  const sizes: [number, number][] = [];
  let closed = false;
  return {
    open: (o: TerminalClientOptions) => {
      opts = o;
      return {
        input: (d: string | Uint8Array) =>
          sent.push(typeof d === 'string' ? d : new TextDecoder().decode(d)),
        resize: (c: number, r: number) => sizes.push([c, r]),
        close: () => (closed = true),
      };
    },
    get opts() {
      if (!opts) throw new Error('not opened');
      return opts;
    },
    sent,
    sizes,
    closed: () => closed,
  };
}

const base = { socketPath: '/x', buildHash: 'dev', clientVersion: 'dev' };

describe('terminal pane', () => {
  test('snapshot then output land in the pane; CJK and colors are kept cell for cell', async () => {
    const f = fake();
    let changes = 0;
    const pane = new TermPane('r_1', { cols: 20, rows: 4 }, base, f.open, () => changes++);
    expect(f.opts.cols).toBe(20);
    f.opts.onSnapshot('> 你好\r\n', { cols: 30, rows: 4 });
    await flush();
    f.opts.onOutput(enc.encode('\x1b[31mred\x1b[0m ok'));
    await flush();
    expect(pane.text().split('\n').slice(0, 2)).toEqual(['> 你好', 'red ok']);
    expect(changes).toBeGreaterThan(0);

    const g = new Grid(24, 6);
    const cursor = pane.draw(g, { x: 2, y: 1, w: 20, h: 4 });
    expect(gridText(g).split('\n').slice(1, 3)).toEqual(['  > 你好', '  red ok']);
    expect(g.get(4, 1).width).toBe(2);
    expect(g.get(2, 2).style.fg).toBe(1);
    expect(cursor).toEqual({ x: 2 + 6, y: 2 });
  });

  test('scrollback: scroll shows older lines, any key goes back to live', async () => {
    const f = fake();
    const pane = new TermPane('r_1', { cols: 20, rows: 4 }, base, f.open, () => undefined);
    f.opts.onOutput(
      enc.encode(Array.from({ length: 10 }, (_, i) => `line ${String(i)}`).join('\r\n')),
    );
    await flush();
    const view = (): string[] => {
      const g = new Grid(20, 4);
      pane.draw(g, { x: 0, y: 0, w: 20, h: 4 });
      return gridText(g).split('\n');
    };
    expect(view()[3]).toBe('line 9');
    expect(pane.back).toBe(0);
    pane.scroll(-3);
    expect(pane.back).toBe(3);
    expect(view()).toEqual(['line 3', 'line 4', 'line 5', 'line 6']);
    pane.scroll(-100);
    expect(view()[0]).toBe('line 0');
    pane.key('x');
    expect(pane.back).toBe(0);
    expect(f.sent).toEqual(['x']);
  });

  test('arrows follow application cursor mode; paste is bracketed only if the agent asked', async () => {
    const f = fake();
    const pane = new TermPane('r_1', { cols: 20, rows: 4 }, base, f.open, () => undefined);
    pane.key('\x1b[A');
    pane.paste('a\nb');
    f.opts.onOutput(enc.encode('\x1b[?1h\x1b[?2004h'));
    await flush();
    pane.key('\x1b[A');
    pane.key('x');
    pane.paste('c');
    expect(f.sent).toEqual(['\x1b[A', 'a\nb', '\x1bOA', 'x', '\x1b[200~c\x1b[201~']);
  });

  test('resize reaches the daemon once per change; end and error are kept for the view', () => {
    const f = fake();
    const pane = new TermPane('r_1', { cols: 20, rows: 4 }, base, f.open, () => undefined);
    pane.resize(20, 4);
    pane.resize(30, 10);
    expect(f.sizes).toEqual([[30, 10]]);
    f.opts.onEnded({ state: 'exited', exitCode: 0 });
    f.opts.onError('boom');
    expect(pane.ended).toBe('exited · exit 0');
    expect(pane.error).toBe('boom');
    pane.close();
    expect(f.closed()).toBe(true);
  });
});
