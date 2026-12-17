import '@xterm/xterm/css/xterm.css';
import type { RunId } from '@captain/protocol';
import { FitAddon } from '@xterm/addon-fit';
import { Terminal } from '@xterm/xterm';
import { useEffect, useRef, useState } from 'react';
import { useTransport } from '../../transport/context.tsx';
import { KeyframeReplay, fromBase64 } from './keyframeReplay.ts';
import { TERMINAL_OPTIONS } from './XtermView.tsx';

/** Without keyframes, bigger logs replay their last part only. */
const MAX_REPLAY_BYTES = 16 * 1024 * 1024;
const CHUNK = 512 * 1024;

type Phase = 'loading' | 'ready' | 'error';

/**
 * Read-only replay of a finished run (§5.3): its raw output log fed into an xterm with no input.
 * With keyframes (protocol 1.11.0) a seek draws the nearest saved screen at its own size and feeds
 * only the log after it, so any log scrubs whole. A run without them (older, or too short for one)
 * loads its log (the last 16 MiB at most) and a seek resets and re-writes from the start.
 */
export function ReplayView(props: { runId: RunId }) {
  const transport = useTransport();
  const host = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const bytesRef = useRef<Uint8Array>(new Uint8Array(0));
  const kfRef = useRef<KeyframeReplay | null>(null);
  /** Only the newest seek draws; slower earlier ones finish into nothing. */
  const seekGen = useRef(0);
  /**
   * The draw in progress. reset() does not drop writes xterm has queued but not parsed, so a draw
   * must wait for the previous one to finish parsing, or the two screens interleave.
   */
  const drawing = useRef<Promise<void>>(Promise.resolve());
  const [phase, setPhase] = useState<Phase>('loading');
  const [total, setTotal] = useState(0);
  const [skipped, setSkipped] = useState(0);
  const [pos, setPos] = useState(0);
  const [errorText, setErrorText] = useState('');

  useEffect(() => {
    const el = host.current;
    if (el === null) return;
    const term = new Terminal({ ...TERMINAL_OPTIONS, cursorBlink: false, disableStdin: true });
    termRef.current = term;
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(el);
    fit.fit();
    // An object, so the async loader sees the cleanup's write (a plain let is narrowed to false).
    const life = { disposed: false };
    // A call, so a check after an await is not narrowed by the one before it.
    const gone = () => life.disposed;

    void (async () => {
      try {
        const head = await transport.call('run.log', { id: props.runId, offset: 0, limit: 1 });
        const keyframes = await KeyframeReplay.list(transport, props.runId);
        if (gone()) return;
        if (keyframes.length > 0) {
          const replay = new KeyframeReplay(transport, props.runId, keyframes);
          kfRef.current = replay;
          drawing.current = draw(term, replay, head.size, gone);
          await drawing.current;
          if (gone()) return;
          setTotal(head.size);
          setPos(head.size);
          setPhase('ready');
          return;
        }
        const start = Math.max(0, head.size - MAX_REPLAY_BYTES);
        const parts: Uint8Array[] = [];
        let offset = start;
        for (;;) {
          const chunk = await transport.call('run.log', {
            id: props.runId,
            offset,
            limit: CHUNK,
          });
          if (life.disposed) return;
          parts.push(fromBase64(chunk.data));
          if (chunk.eof || chunk.nextOffset === offset) break;
          offset = chunk.nextOffset;
        }
        const all = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
        let at = 0;
        for (const p of parts) {
          all.set(p, at);
          at += p.length;
        }
        bytesRef.current = all;
        setSkipped(start);
        setTotal(all.length);
        setPos(all.length);
        term.write(all);
        setPhase('ready');
      } catch (err) {
        if (life.disposed) return;
        setErrorText(err instanceof Error ? err.message : String(err));
        setPhase('error');
      }
    })();

    const observer = new ResizeObserver(() => {
      // A keyframe replay keeps the run's own size: refitting would re-wrap its screen.
      if (kfRef.current !== null) return;
      try {
        fit.fit();
      } catch {
        // Detached or zero-size; the next resize retries.
      }
    });
    observer.observe(el);
    return () => {
      life.disposed = true;
      observer.disconnect();
      termRef.current = null;
      kfRef.current = null;
      term.dispose();
    };
  }, [transport, props.runId]);

  const seek = (to: number) => {
    const term = termRef.current;
    if (term === null) return;
    setPos(to);
    const replay = kfRef.current;
    if (replay !== null) {
      const gen = ++seekGen.current;
      const stale = () => gen !== seekGen.current;
      const next = drawing.current.then(() =>
        stale() ? undefined : draw(term, replay, to, stale),
      );
      drawing.current = next.catch(() => undefined);
      next.catch((err: unknown) => {
        if (stale()) return;
        setErrorText(err instanceof Error ? err.message : String(err));
        setPhase('error');
      });
      return;
    }
    term.reset();
    term.write(bytesRef.current.subarray(0, to));
  };

  const step = Math.max(1, Math.floor(total / 400));
  return (
    <div className="replay" data-testid="replay" data-phase={phase}>
      <div className="xterm-wrap">
        <div ref={host} className="xterm-host" />
        {phase === 'loading' ? <div className="xterm-overlay">loading log…</div> : null}
        {phase === 'error' ? (
          <div className="xterm-overlay error-line">Log unavailable: {errorText}</div>
        ) : null}
      </div>
      <div className="replay-bar">
        <span className="badge">replay</span>
        <input
          type="range"
          aria-label="Replay position"
          min={0}
          max={total}
          step={step}
          value={pos}
          disabled={phase !== 'ready' || total === 0}
          onChange={(e) => {
            // The last step rarely lands on `total`; the end of the run must stay reachable.
            const to = Number(e.target.value);
            seek(total - to < step ? total : to);
          }}
        />
        <span className="mono muted">
          {total === 0 && phase === 'ready'
            ? 'empty log'
            : `${Math.round(pos / 1024)} / ${Math.round(total / 1024)} KiB`}
          {skipped > 0 ? ` (first ${Math.round(skipped / 1048576)} MiB not shown)` : ''}
        </span>
      </div>
    </div>
  );
}

async function draw(
  term: Terminal,
  replay: KeyframeReplay,
  to: number,
  stale: () => boolean = () => false,
): Promise<void> {
  const f = await replay.frame(to);
  if (stale()) return;
  term.reset();
  term.resize(f.cols, f.rows);
  term.write(f.screen);
  // Resolves once xterm has parsed it all, so the next draw starts on a settled terminal.
  await new Promise<void>((done) => {
    term.write(f.tail, done);
  });
}
