import '@xterm/xterm/css/xterm.css';
import type { RunId, TerminalChannel } from '@captain/protocol';
import { FitAddon } from '@xterm/addon-fit';
import { Terminal, type ITerminalOptions } from '@xterm/xterm';
import { useEffect, useRef, useState } from 'react';
import { useTransport } from '../../transport/context.tsx';

export interface XtermViewProps {
  runId: RunId;
  /** Keystrokes go to the pty only while the person has taken over the run. */
  inputEnabled: boolean;
  /** Called once the run has ended, with what the daemon reported. */
  onEnded?: (info: { state: string; exitCode: number | null }) => void;
}

/** Shared by the live terminal and the replay of a finished run, so both look the same. */
export const TERMINAL_OPTIONS = {
  fontFamily: 'ui-monospace, "SF Mono", Menlo, "JetBrains Mono", monospace',
  fontSize: 12.5,
  lineHeight: 1.2,
  scrollback: 5000,
  allowProposedApi: false,
  linkHandler: { activate: () => undefined },
  theme: {
    background: '#0b0d11',
    foreground: '#d7dbe0',
    cursor: '#6ca6f0',
    selectionBackground: '#2a3a55',
  },
} satisfies ITerminalOptions;

type Phase = 'attaching' | 'live' | 'ended' | 'error';

/**
 * A run's terminal. Bytes go straight from the Transport's channel into xterm, never through
 * React state or the event bus (§9.2). Hardening (§20.6): no clipboard addon, so OSC 52 can't write
 * the clipboard; OSC 8 links are not activated in v0 (opening them needs a confirm the shell owns).
 */
export function XtermView(props: XtermViewProps) {
  const transport = useTransport();
  const host = useRef<HTMLDivElement>(null);
  const channelRef = useRef<TerminalChannel | null>(null);
  const inputRef = useRef(props.inputEnabled);
  const termRef = useRef<Terminal | null>(null);
  const onEndedRef = useRef(props.onEnded);
  const [phase, setPhase] = useState<Phase>('attaching');
  const [errorText, setErrorText] = useState('');

  useEffect(() => {
    inputRef.current = props.inputEnabled;
    const term = termRef.current;
    if (term === null) return;
    term.options.cursorBlink = props.inputEnabled;
    if (props.inputEnabled) term.focus();
  }, [props.inputEnabled]);

  useEffect(() => {
    onEndedRef.current = props.onEnded;
  }, [props.onEnded]);

  useEffect(() => {
    const el = host.current;
    if (el === null) return;
    const term = new Terminal({ ...TERMINAL_OPTIONS, cursorBlink: inputRef.current });
    termRef.current = term;
    const fit = new FitAddon();
    term.loadAddon(fit);
    term.open(el);
    fit.fit();

    let disposed = false;
    const cleanups: (() => void)[] = [];
    setPhase('attaching');

    transport.openTerminal(props.runId, { cols: term.cols, rows: term.rows }).then(
      (channel) => {
        if (disposed) {
          channel.close();
          return;
        }
        channelRef.current = channel;
        cleanups.push(
          channel.onSnapshot((bytes) => {
            term.reset();
            term.write(bytes);
            setPhase((p) => (p === 'ended' ? p : 'live'));
          }),
          channel.onOutput((bytes) => {
            term.write(bytes);
          }),
          channel.onLagged(() => {
            setPhase('attaching');
          }),
          channel.onEnded((info) => {
            setPhase('ended');
            onEndedRef.current?.(info);
          }),
        );
        const data = term.onData((d) => {
          if (inputRef.current) channel.write(d);
        });
        const resize = term.onResize((size) => {
          channel.resize(size);
        });
        cleanups.push(
          () => {
            data.dispose();
          },
          () => {
            resize.dispose();
          },
        );
      },
      (err: unknown) => {
        if (disposed) return;
        setErrorText(err instanceof Error ? err.message : String(err));
        setPhase('error');
      },
    );

    const observer = new ResizeObserver(() => {
      try {
        fit.fit();
      } catch {
        // fit() throws while the element is detached or has no size; the next resize retries.
      }
    });
    observer.observe(el);

    return () => {
      disposed = true;
      observer.disconnect();
      for (const c of cleanups) c();
      channelRef.current?.close();
      channelRef.current = null;
      termRef.current = null;
      term.dispose();
    };
  }, [transport, props.runId]);

  return (
    <div className="xterm-wrap" data-phase={phase} data-testid="terminal">
      <div ref={host} className="xterm-host" />
      {phase === 'attaching' ? <div className="xterm-overlay">attaching…</div> : null}
      {phase === 'error' ? (
        <div className="xterm-overlay error-line">Terminal unavailable: {errorText}</div>
      ) : null}
    </div>
  );
}
