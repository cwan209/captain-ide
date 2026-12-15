import '@xterm/xterm/css/xterm.css';
import type { RunId } from '@captain/protocol';
import { FitAddon } from '@xterm/addon-fit';
import { Terminal } from '@xterm/xterm';
import { useEffect, useRef, useState } from 'react';
import { useTransport } from '../../transport/context.tsx';
import { TERMINAL_OPTIONS } from './XtermView.tsx';

/** Bigger logs replay their last part only; a full scrub needs keyframes (§5.3, not built yet). */
const MAX_REPLAY_BYTES = 16 * 1024 * 1024;
const CHUNK = 512 * 1024;

function fromBase64(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

type Phase = 'loading' | 'ready' | 'error';

/**
 * Read-only replay of a finished run (§5.3): its raw output log fed into an xterm with no input.
 * The scrubber rebuilds the screen up to a byte position by resetting and re-writing, which is fine
 * for ordinary logs; keyframes would make it instant on very long ones.
 */
export function ReplayView(props: { runId: RunId }) {
  const transport = useTransport();
  const host = useRef<HTMLDivElement>(null);
  const termRef = useRef<Terminal | null>(null);
  const bytesRef = useRef<Uint8Array>(new Uint8Array(0));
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

    void (async () => {
      try {
        const head = await transport.call('run.log', { id: props.runId, offset: 0, limit: 1 });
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
      term.dispose();
    };
  }, [transport, props.runId]);

  const seek = (to: number) => {
    const term = termRef.current;
    if (term === null) return;
    setPos(to);
    term.reset();
    term.write(bytesRef.current.subarray(0, to));
  };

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
          step={Math.max(1, Math.floor(total / 400))}
          value={pos}
          disabled={phase !== 'ready' || total === 0}
          onChange={(e) => {
            seek(Number(e.target.value));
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
