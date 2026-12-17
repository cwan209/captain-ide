import type { RunId } from '@captain/protocol';
import { useEffect, useState } from 'react';
import { useTransport } from '../../transport/context.tsx';
import { isStreamJson, transcript, type TranscriptItem } from '../streamJson.ts';
import { fromBase64 } from './keyframeReplay.ts';

/** A headless log is text events, small next to a terminal's; past this only its end is read. */
const MAX_BYTES = 4 * 1024 * 1024;
const CHUNK = 512 * 1024;
const POLL_MS = 2000;

type Phase = 'loading' | 'ready' | 'error';

/**
 * A headless run's log as a transcript (what the agent said, the tools it called and what came
 * back). Polls while the run is live. When the log turns out not to be stream-json (a verifier
 * opened in a terminal), it hands back to the terminal view through `onNotStreamJson`.
 */
export function TranscriptView(props: {
  runId: RunId;
  live: boolean;
  onNotStreamJson: () => void;
}) {
  const { runId, live, onNotStreamJson } = props;
  const transport = useTransport();
  const [items, setItems] = useState<TranscriptItem[]>([]);
  const [phase, setPhase] = useState<Phase>('loading');
  const [errorText, setErrorText] = useState('');
  const [skipped, setSkipped] = useState(0);

  useEffect(() => {
    const life = { disposed: false };
    const gone = () => life.disposed;
    const decoder = new TextDecoder();
    let text = '';
    let offset = -1;
    let cut = false;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const read = async () => {
      if (offset < 0) {
        const head = await transport.call('run.log', { id: runId, offset: 0, limit: 1 });
        offset = Math.max(0, head.size - MAX_BYTES);
        cut = offset > 0;
        if (cut) setSkipped(offset);
      }
      for (;;) {
        const chunk = await transport.call('run.log', { id: runId, offset, limit: CHUNK });
        if (gone()) return;
        text += decoder.decode(fromBase64(chunk.data), { stream: true });
        if (chunk.eof || chunk.nextOffset === offset) break;
        offset = chunk.nextOffset;
      }
    };

    const tick = async () => {
      try {
        await read();
        if (gone()) return;
        // A log started mid-file (too big) has a cut first line: judge from the next one.
        const judged = cut ? text.slice(text.indexOf('\n') + 1) : text;
        if (isStreamJson(judged) === false) {
          onNotStreamJson();
          return;
        }
        setItems(transcript(judged));
        setPhase('ready');
      } catch (err) {
        if (gone()) return;
        setErrorText(err instanceof Error ? err.message : String(err));
        setPhase('error');
        return;
      }
      if (live) timer = setTimeout(() => void tick(), POLL_MS);
    };
    void tick();
    return () => {
      life.disposed = true;
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [transport, runId, live, onNotStreamJson]);

  return (
    <div className="transcript" data-testid="transcript" data-phase={phase}>
      {phase === 'loading' ? <p className="muted">loading log…</p> : null}
      {phase === 'error' ? <p className="error-line">Log unavailable: {errorText}</p> : null}
      {skipped > 0 ? (
        <p className="muted">(first {Math.round(skipped / 1048576)} MiB not shown)</p>
      ) : null}
      {phase === 'ready' && items.length === 0 ? (
        <p className="muted">{live ? 'No events yet.' : 'The run left no events.'}</p>
      ) : null}
      <ol className="transcript-items">
        {items.map((it, i) => (
          <TranscriptRow key={i} item={it} />
        ))}
      </ol>
    </div>
  );
}

function TranscriptRow(props: { item: TranscriptItem }) {
  const it = props.item;
  switch (it.kind) {
    case 'start':
      return <li className="t-note muted">{it.text}</li>;
    case 'text':
      return <li className="t-text prose">{it.text}</li>;
    case 'tool':
      return (
        <li className="t-tool mono">
          <span className="t-tool-name">{it.name}</span> {it.summary}
        </li>
      );
    case 'result':
      return (
        <li className={`t-result mono ${it.error ? 'tone-bad' : 'muted'}`}>
          {it.error ? `✗ ${it.tool} failed: ` : '⎿ '}
          {it.text === '' ? '(no output)' : it.text}
        </li>
      );
    case 'end':
      return <li className={`t-note ${it.error ? 'tone-bad' : 'tone-ok'}`}>{it.text}</li>;
    case 'other':
      return <li className="t-other mono muted">{it.text}</li>;
  }
}
