import type { Run } from '@captain/protocol';
import { useCallback, useState } from 'react';
import { useMutation } from '../../api/useMutation.ts';
import { isLive, runLabel, shortId } from '../../shared/format.ts';
import { maybeHeadless } from '../../shared/streamJson.ts';
import { ReplayView } from '../../shared/terminal/ReplayView.tsx';
import { TranscriptView } from '../../shared/terminal/TranscriptView.tsx';
import { XtermView } from '../../shared/terminal/XtermView.tsx';
import { ErrorLine } from '../../shared/ui/ErrorLine.tsx';

const OUTCOME_TEXT = {
  delivered: 'Delivered.',
  queued: 'Queued: the agent is mid-turn and gets it between tool calls.',
  asked_user:
    'Not sent: the screen was not at an empty prompt (a dialog may be open). An ask was raised instead.',
} as const;

/**
 * The selected run's terminal with the two modes from the design (DECISIONS §4): message the agent
 * (goes through the adapter, logged on the task) or take over (keystrokes go to the pty). Take over
 * lasts until handed back explicitly; closing the window does not end it (§6.2).
 */
export function TerminalPane(props: { run: Run }) {
  const { run } = props;
  const live = isLive(run);
  const [text, setText] = useState('');
  const [outcome, setOutcome] = useState<string | null>(null);
  const send = useMutation('run.send');
  const takeover = useMutation('run.takeover');
  // A headless run reads as a transcript; one whose log is a terminal after all goes back to xterm.
  const [terminalFor, setTerminalFor] = useState<string | null>(null);
  const transcript = maybeHeadless(run) && terminalFor !== run.id;
  const notStreamJson = useCallback(() => {
    setTerminalFor(run.id);
  }, [run.id]);

  const submit = async () => {
    const t = text.trim();
    if (t === '') return;
    const res = await send.mutate({ id: run.id, text: t });
    if (res !== undefined) {
      setText('');
      setOutcome(OUTCOME_TEXT[res.outcome]);
    }
  };

  return (
    <section className="terminal-pane" aria-label="Terminal">
      <header className="pane-head">
        <span className="mono">{shortId(run.id)}</span>
        {live ? <span className="badge live">LIVE</span> : <span className="badge">ended</span>}
        {transcript ? <span className="badge">transcript</span> : null}
        <span className="muted">
          {run.model}
          {run.effort === null ? '' : ` ${run.effort}`} · {runLabel(run)}
          {run.ctxPct === null ? '' : ` · ${Math.round(run.ctxPct)}% ctx`}
        </span>
      </header>

      {transcript ? (
        <TranscriptView key={run.id} runId={run.id} live={live} onNotStreamJson={notStreamJson} />
      ) : live ? (
        <XtermView key={run.id} runId={run.id} inputEnabled={run.takenOver} />
      ) : (
        <ReplayView key={run.id} runId={run.id} />
      )}

      {/* No pty behind a headless run: nothing to take over, and it takes no chat. */}
      {live && !transcript ? (
        <footer className="pane-foot">
          <div className="modes" role="tablist" aria-label="Terminal mode">
            <button
              role="tab"
              aria-selected={!run.takenOver}
              className={run.takenOver ? 'chip' : 'chip on'}
              disabled={takeover.pending}
              onClick={() => {
                if (run.takenOver) void takeover.mutate({ id: run.id, on: false });
              }}
            >
              Message agent
            </button>
            <button
              role="tab"
              aria-selected={run.takenOver}
              className={run.takenOver ? 'chip on warn' : 'chip'}
              disabled={takeover.pending}
              onClick={() => {
                if (!run.takenOver) void takeover.mutate({ id: run.id, on: true });
              }}
            >
              Take over terminal
            </button>
            <span className="muted push">
              {run.takenOver
                ? 'You are typing into the terminal. Automatic messages are paused until you hand it back.'
                : 'The agent keeps control. Messages are logged on the task.'}
            </span>
          </div>
          {run.takenOver ? (
            <div className="takeover-bar">
              <span>Click the terminal and type.</span>
              <button
                className="btn"
                disabled={takeover.pending}
                onClick={() => void takeover.mutate({ id: run.id, on: false })}
              >
                Hand back
              </button>
            </div>
          ) : (
            <form
              className="message-form"
              onSubmit={(e) => {
                e.preventDefault();
                void submit();
              }}
            >
              <input
                aria-label="Message to agent"
                placeholder="Message the agent…"
                value={text}
                onChange={(e) => {
                  setText(e.target.value);
                  setOutcome(null);
                }}
              />
              <button className="btn" disabled={send.pending || text.trim() === ''}>
                Send
              </button>
            </form>
          )}
          {outcome === null ? null : <p className="muted outcome">{outcome}</p>}
          <ErrorLine error={send.error ?? takeover.error} />
        </footer>
      ) : null}
    </section>
  );
}
